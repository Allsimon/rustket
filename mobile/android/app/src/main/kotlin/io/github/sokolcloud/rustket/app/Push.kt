package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.PushNote
import io.github.sokolcloud.rustket.ffi.PushNoteKind
import io.github.sokolcloud.rustket.ffi.PushState
import io.github.sokolcloud.rustket.ffi.PushStatus
import io.github.sokolcloud.rustket.ffi.PushTokenKind
import io.github.sokolcloud.rustket.ffi.Rustket
import kotlin.coroutines.cancellation.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.TimeoutCancellationException
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeout

// Push notifications (docs/mobile.md, Push notifications). Nothing of a push (title, text, name,
// id) and nothing of the device token reaches a log line, a saved state or a toString(): the
// classes that carry them say only their kind.

/**
 * The four Firebase values a build was given (`RUSTKET_FCM_*`, BuildConfig). With all four the
 * app sets Firebase up itself when notifications are wanted; with any missing it never touches
 * Firebase.
 */
class PushConfig(val appId: String, val apiKey: String, val projectId: String, val senderId: String) {
    val configured: Boolean = listOf(appId, apiKey, projectId, senderId).all { it.isNotBlank() }

    override fun toString(): String = "PushConfig(configured=$configured)"
}

/** Firebase Messaging's token calls ([io.github.sokolcloud.rustket.push.FirebasePush]; tests fake it). */
interface PushMessaging {
    /** The device token (Firebase sets itself up first). */
    suspend fun token(): String

    /** Deletes the device token at Firebase, so that a cleared registration sticks. */
    suspend fun deleteToken()
}

/** The facade's push calls (tests answer them). */
interface PushCalls {
    suspend fun setToken(token: String)

    suspend fun clearToken()

    /** `Rustket.push_note`: the push read for display and the account it is for; null: not shown. */
    fun note(data: Map<String, String>): PushNote?

    companion object {
        /** [appName]: the app's package name, which Rustket's gateway routes by. */
        fun of(rustket: Rustket, appName: String): PushCalls = object : PushCalls {
            override suspend fun setToken(token: String) = rustket.setPushToken(PushTokenKind.FCM, token, appName)

            override suspend fun clearToken() = rustket.clearPushToken()

            override fun note(data: Map<String, String>): PushNote? = rustket.pushNote(data)
        }
    }
}

/** The app's notifications as the system holds them: one per tag, id 0. */
interface NotificationShelf {
    fun activeTags(): List<String>

    fun cancel(tag: String)
}

/**
 * What the app keeps on the device about push: whether it asked for the permission once, and
 * whether a clear of the token still waits for Firebase's delete. Never the token.
 */
interface PushPrefs {
    fun permissionAsked(): Boolean

    fun markPermissionAsked()

    /** A clear (the switch off, notifications blocked) was begun and Firebase's delete has not yet succeeded. */
    fun clearPending(): Boolean

    fun setClearPending(pending: Boolean)
}

/** The platform's side of push (Android's notifications and Firebase); tests fake it. */
interface PushPlatform {
    /** The build has the four Firebase values ([PushConfig.configured]). */
    val configured: Boolean

    /** Whether the system lets the app show notifications now (permission, app not blocked). */
    fun allowed(): Boolean

    /** Whether asking for the permission makes sense now: Android 13 or later, not granted. */
    fun mayAsk(): Boolean

    /** Firebase's token calls; asked only when configured and notifications are wanted. */
    fun messaging(): PushMessaging

    val shelf: NotificationShelf

    val prefs: PushPrefs

    /** Shows [shown] (the line added to its room's notification). */
    fun show(shown: PushShown)

    companion object {
        /** No Firebase and no notifications (tests, or a platform without them). */
        val NONE: PushPlatform = object : PushPlatform {
            override val configured = false

            override fun allowed() = false

            override fun mayAsk() = false

            override fun messaging(): PushMessaging = throw IllegalStateException("no push in this build")

            override val shelf = object : NotificationShelf {
                override fun activeTags() = emptyList<String>()

                override fun cancel(tag: String) = Unit
            }

            override val prefs = object : PushPrefs {
                override fun permissionAsked() = true

                override fun markPermissionAsked() = Unit

                override fun clearPending() = false

                override fun setClearPending(pending: Boolean) = Unit
            }

            override fun show(shown: PushShown) = Unit
        }
    }
}

/**
 * The device token's way into the facade (decision 3 of the push brief). The token is asked for
 * (and given with `set_push_token`) when the core has started, the build is [configured], the
 * switch is on and the system allows notifications ([allowed], read at each check): at the start,
 * at each return to the foreground ([check]) and whenever Firebase reports a new one
 * ([newToken]). Whenever a token stops being wanted (the switch from on to off, the system's
 * permission lost), and at the first check of a process with the switch on and notifications
 * blocked, the token is cleared in the facade and deleted at Firebase, whatever this process
 * believes it gave (an earlier process may have registered the same token). A clear is marked on
 * the device ([PushPrefs.clearPending]) before it begins (at the [switch] call itself for a switch
 * from on to off, so that a process ending before the event is handled leaves the mark) and
 * unmarked only once Firebase's delete of a clear succeeded or a token was given again (never
 * when one is merely wanted): while marked and no token is wanted, the start and
 * each check clear again (one try each), in this process or the next; while marked and a token is
 * wanted, the delete is made again before the token is asked. Firebase runs each delete on a
 * thread of its own, so a timed-out delete may still land after the next token was given: the
 * worst case is a dead token, so pushes are lost until the next return to the foreground
 * registers one again; never pushes to a device that says off. Otherwise nothing
 * touches Firebase while the switch is off or the build has no project. Each Firebase call is
 * bounded by [firebaseTimeoutMs] (run out: a failure; its late answer is dropped); a failed or
 * cancelled call ends only its event. Events are handled one at a time, in order, on [scope]. The
 * token is never logged or kept here.
 */
class PushTokens(
    scope: CoroutineScope,
    private val configured: Boolean,
    private val allowed: () -> Boolean,
    private val messaging: () -> PushMessaging,
    private val calls: PushCalls,
    private val prefs: PushPrefs,
    private val firebaseTimeoutMs: Long = FIREBASE_TIMEOUT_MS,
    /** Each event as it is handled (tests read what the flow carries). */
    private val trace: (Any) -> Unit = {},
    private val log: (String) -> Unit = {},
) {
    private sealed interface Event {
        data object Started : Event

        data class Switch(val on: Boolean) : Event

        data object Check : Event

        class NewToken(val token: String) : Event {
            override fun toString(): String = "NewToken"
        }
    }

    private val events = Channel<Event>(Channel.UNLIMITED)
    private var started = false
    private var switchOn: Boolean? = null

    /** A token was wanted at the last event handled after the start (or was given). */
    private var lastWanted = false

    /** The last [switch] call's value, for the mark of a switch from on to off. */
    @Volatile private var lastSwitchCall: Boolean? = null

    /** The clear of a process that found notifications blocked was made. */
    private var blockedCleared = false

    init {
        scope.launch {
            for (e in events) {
                trace(e)
                try {
                    handle(e)
                } catch (e: CancellationException) {
                    // The scope's end stops the flow; a call that was cancelled ends only its event.
                    if (!isActive) throw e
                    log("push token: ${e.javaClass.simpleName}")
                } catch (e: Exception) {
                    log("push token: ${e.javaClass.simpleName}")
                }
            }
        }
    }

    override fun toString(): String = "PushTokens(started=$started, switch=$switchOn, wanted=$lastWanted)"

    fun started() {
        events.trySend(Event.Started)
    }

    fun switch(on: Boolean) {
        // From on to off: marked now, before the event waits its turn (the process may end first).
        if (configured && lastSwitchCall == true && !on) prefs.setClearPending(true)
        lastSwitchCall = on
        events.trySend(Event.Switch(on))
    }

    /** The app came to the foreground, or the permission was answered: the conditions are read again. */
    fun check() {
        events.trySend(Event.Check)
    }

    /** Firebase's `onNewToken`. */
    fun newToken(token: String) {
        events.trySend(Event.NewToken(token))
    }

    private fun wanted(): Boolean = started && configured && switchOn == true && allowed()

    private suspend fun handle(e: Event) {
        when (e) {
            Event.Started -> started = true
            is Event.Switch -> switchOn = e.on
            Event.Check -> Unit
            is Event.NewToken -> {
                if (wanted()) give(e.token)
                return
            }
        }
        if (!started || !configured) return
        val now = wanted()
        val was = lastWanted
        lastWanted = now
        if (now) {
            // A clear not confirmed is made again first. A timed-out delete still running at
            // Firebase may land after the token is given (its deletes are not ordered): pushes are
            // then lost until the next check gives a token again, never sent to a device that is off.
            if (prefs.clearPending()) firebase { messaging().deleteToken() }
            give(firebase { messaging().token() })
        } else if (switchOn != null && (was || prefs.clearPending() || switchOn == true && !blockedCleared)) {
            clear()
        }
    }

    /** A Firebase call, bounded: one that does not answer in time fails. */
    private suspend fun <T> firebase(call: suspend () -> T): T = try {
        withTimeout(firebaseTimeoutMs) { call() }
    } catch (e: TimeoutCancellationException) {
        throw FirebaseTimeout()
    }

    /** A Firebase call ran out of time. */
    class FirebaseTimeout : Exception("Firebase did not answer in time")

    private suspend fun give(token: String) {
        calls.setToken(token)
        // Only now is a clear still marked moot: the facade holds the token given anew.
        if (prefs.clearPending()) prefs.setClearPending(false)
        lastWanted = true
        blockedCleared = false
        log("push token given")
    }

    private suspend fun clear() {
        blockedCleared = true
        prefs.setClearPending(true)
        try {
            calls.clearToken()
        } finally {
            // Also when the facade's clear failed: the delete at Firebase is what makes it stick.
            firebase { messaging().deleteToken() }
            prefs.setClearPending(false)
            log("push token cleared")
        }
    }

    companion object {
        /** How long one Firebase call may take before it counts as failed. */
        const val FIREBASE_TIMEOUT_MS = 30_000L
    }
}

/** A notification's tap: the account, and the room and thread when known. Untrusted until [PushTap.target] checked it. */
data class PushTarget(val accountId: String, val roomId: String?, val threadId: String?) {
    override fun toString(): String = "PushTarget(room=${roomId != null}, thread=${threadId != null})"
}

/**
 * The tap's intent. `MainActivity` is exported (launcher, `rocketchat://`), so its extras are
 * untrusted whoever sent them: each is length-checked, the account must be one of the app's, a
 * thread needs a room; anything else is dropped. The result is used only to navigate.
 */
object PushTap {
    const val ACTION = "io.github.sokolcloud.rustket.action.OPEN_PUSH"
    const val EXTRA_ACCOUNT = "io.github.sokolcloud.rustket.extra.PUSH_ACCOUNT"
    const val EXTRA_ROOM = "io.github.sokolcloud.rustket.extra.PUSH_ROOM"
    const val EXTRA_THREAD = "io.github.sokolcloud.rustket.extra.PUSH_THREAD"

    /** The facade's longest id (`MAX_ID_LEN`, bytes of UTF-8). */
    const val MAX_ID_BYTES = 255

    /** The scheme of a tap's data address ([dataFor]); never a `rocketchat://` link. */
    const val DATA_SCHEME = "rustket-push"

    /**
     * The tap intent's data address for notification [tag]: the SHA-256 of the tag in hex, so that
     * two rooms' intents are never `filterEquals` (never share a pending intent) while the address,
     * which Android's activity-start log prints, names neither the account nor the room. Not read
     * back: the extras say what to open.
     */
    fun dataFor(tag: String): String =
        "$DATA_SCHEME:" + java.security.MessageDigest.getInstance("SHA-256").digest(tag.toByteArray(Charsets.UTF_8))
            .joinToString("") { "%02x".format(it) }

    /**
     * Whether an intent with [action] and [flags] opens what its extras say: not a restored
     * activity's old intent ([restored]) and not one replayed from Recents
     * ([LinkGate.FLAG_FROM_HISTORY]), as for a link ([LinkGate.linkToHandle]).
     */
    fun toOpen(action: String?, flags: Int, restored: Boolean): Boolean =
        action == ACTION && !restored && flags and LinkGate.FLAG_FROM_HISTORY == 0

    /** [value] as an id: not empty, at most [MAX_ID_BYTES] bytes, no control characters. */
    fun id(value: String?): String? {
        if (value.isNullOrEmpty() || value.length > MAX_ID_BYTES) return null
        if (value.toByteArray(Charsets.UTF_8).size > MAX_ID_BYTES) return null
        return value.takeIf { v -> v.none { it.isISOControl() } }
    }

    /** What the tap opens, or null when [action] is not the app's or the account is not one of [accounts]. */
    fun target(action: String?, account: String?, room: String?, thread: String?, accounts: Collection<String>): PushTarget? {
        if (action != ACTION) return null
        val a = id(account)?.takeIf { it in accounts } ?: return null
        val r = id(room)
        return PushTarget(a, r, r?.let { id(thread) })
    }
}

/** A notification's text: the push's own (shown as plain text) or one of the app's. */
sealed interface PushText {
    class Plain(val text: String) : PushText {
        override fun toString(): String = "Plain"
    }

    class Localized(val text: LocalizedText) : PushText {
        override fun toString(): String = "Localized(${text.key})"
    }
}

enum class PushChannel(val id: String, val nameKey: String) {
    /** Room messages: high importance. */
    MESSAGES("messages", "mobile.push.channel_messages"),

    /** Plain notes (the server's test push): default importance. */
    OTHER("other", "mobile.push.channel_other"),
}

/** One notification to show or extend (one per room: [tag], id 0). */
class PushShown(
    val kind: PushNoteKind,
    val channel: PushChannel,
    val tag: String,
    val title: PushText?,
    val line: PushText,
    /** What a tap opens; null: the app as it is. */
    val target: PushTarget?,
    /** The account's name, for the conversation's "user" (null for a plain note). */
    val accountName: String?,
) {
    override fun toString(): String = "PushShown($kind)"
}

/** Which pushes become notifications, and how (decision 5 of the push brief). */
object PushRules {
    /** Lines kept in a room's notification. */
    const val MAX_LINES = 8

    const val PLAIN_TAG = "plain"

    fun tag(accountId: String, roomId: String?): String = "$accountId|${roomId.orEmpty()}"

    /**
     * [note] as a notification, or null: no note, notifications [on] off, or a room message
     * ([PushNoteKind.MESSAGE], [PushNoteKind.ID_ONLY]) while the app is in the [foreground] (it
     * shows unread itself). [accountName] names an account; an id-only note of an account it
     * does not know is not shown.
     */
    fun decide(note: PushNote?, foreground: Boolean, on: Boolean, accountName: (String) -> String?): PushShown? {
        if (note == null || !on) return null
        val plain = { s: String? -> s?.takeIf { it.isNotBlank() }?.let { PushText.Plain(it) } }
        if (note.kind == PushNoteKind.PLAIN) {
            val title = plain(note.title)
            val body = plain(note.text)
            val line = body ?: title ?: return null
            return PushShown(note.kind, PushChannel.OTHER, PLAIN_TAG, if (body == null) null else title, line, null, null)
        }
        if (foreground) return null
        val account = note.accountId ?: return null
        val name = accountName(account)
        val target = PushTarget(account, note.roomId, note.roomId?.let { note.threadId })
        val tag = tag(account, note.roomId)
        return when (note.kind) {
            PushNoteKind.ID_ONLY -> {
                val n = name ?: return null
                PushShown(note.kind, PushChannel.MESSAGES, tag, PushText.Plain(n), PushText.Localized(text("desktop.hidden_body")), target, n)
            }
            else -> {
                val title = plain(note.title) ?: plain(note.roomName) ?: plain(note.senderName) ?: name?.let { PushText.Plain(it) }
                val line = plain(note.text)
                    ?: PushText.Localized(text(if (note.encrypted) "desktop.encrypted_body" else "desktop.hidden_body"))
                PushShown(note.kind, PushChannel.MESSAGES, tag, title, line, target, name)
            }
        }
    }

    /** The lines of a room's notification: those it showed, then [new]; the last [MAX_LINES]. */
    fun <T> lines(previous: List<T>, new: T): List<T> = (previous + new).takeLast(MAX_LINES)
}

/**
 * Which notifications go (decision 5): the room on screen in the foreground cancels its own, an
 * account's sign-out (or removal) cancels the account's, switching notifications off cancels all.
 */
class PushCancels(private val shelf: NotificationShelf) {
    fun room(accountId: String, roomId: String) = shelf.cancel(PushRules.tag(accountId, roomId))

    fun account(accountId: String) {
        val prefix = PushRules.tag(accountId, null)
        shelf.activeTags().filter { it.startsWith(prefix) }.forEach(shelf::cancel)
    }

    fun all() = shelf.activeTags().forEach(shelf::cancel)
}

/** An account's line in the settings' "Notifications": its name and what its push state means. */
class PushAccountLine(val serverId: String, val name: String, val state: LocalizedText, val gatewayNote: LocalizedText?) {
    override fun toString(): String = "PushAccountLine(${state.key}, gateway=${gatewayNote != null})"
}

/** The settings' "Notifications" section (decision 8). */
class PushSection(
    /** The switch can be used (the build can receive notifications). */
    val switchEnabled: Boolean,
    val on: Boolean,
    /** "This build cannot receive notifications." */
    val notInBuild: LocalizedText?,
    /** "Notifications are blocked…", with the button to the system's settings of the app. */
    val blocked: LocalizedText?,
    val accounts: List<PushAccountLine>,
)

/** One signed-in account as the section needs it. */
class PushAccount(val serverId: String, val name: String, val push: PushState)

object PushSettingsRules {
    fun stateText(status: PushStatus): LocalizedText = text(
        when (status) {
            PushStatus.REGISTERED -> "mobile.push.state_registered"
            PushStatus.WAITING -> "mobile.push.state_waiting"
            PushStatus.FAILED -> "mobile.push.state_failed"
            PushStatus.SERVER_OFF -> "mobile.push.state_server_off"
            PushStatus.NO_TOKEN -> "mobile.push.state_no_token"
        },
    )

    fun section(configured: Boolean, on: Boolean, allowed: Boolean, accounts: List<PushAccount>): PushSection = PushSection(
        switchEnabled = configured,
        on = on,
        notInBuild = if (configured) null else text("mobile.push.not_in_build"),
        blocked = if (configured && on && !allowed) text("mobile.push.blocked") else null,
        accounts = if (!configured) {
            emptyList()
        } else {
            accounts.map { a ->
                PushAccountLine(
                    a.serverId,
                    a.name,
                    stateText(a.push.status),
                    if (a.push.officialGateway == true) text("mobile.push.official_gateway") else null,
                )
            }
        },
    )
}

/** When the app asks for the notification permission (decision 4). */
object PermissionRules {
    /** The person turned the switch on. */
    fun askOnSwitchOn(on: Boolean, mayAsk: Boolean): Boolean = on && mayAsk

    /** An account signed in while the switch is on and the app never asked. */
    fun askAfterSignIn(on: Boolean, mayAsk: Boolean, asked: Boolean): Boolean = on && mayAsk && !asked
}

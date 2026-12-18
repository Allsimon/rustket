package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.PushNote
import io.github.sokolcloud.rustket.ffi.PushNoteKind
import java.util.Collections
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.atomic.AtomicInteger

/** A device token and a push text that must never reach a log line or a toString(). */
const val MARKER_TOKEN = "TOKEN-c0ffee-SECRET"
const val MARKER_TEXT = "TEXT-of-the-push-SECRET"

/** What the next token call does instead of answering. */
enum class Misstep { FAIL, CANCEL, HANG, LATE }

/**
 * Firebase's token calls: counted; [failNext] makes the next token call throw, [next] makes it
 * fail, be cancelled or never answer; [failNextDelete] makes the next delete throw. [deletes]
 * counts the deletes that succeeded, [deleteTries] every one.
 */
class FakeMessaging(var token: String = MARKER_TOKEN) : PushMessaging {
    val tokens = AtomicInteger()
    val deletes = AtomicInteger()
    val deleteTries = AtomicInteger()

    /** The calls in order: "token", "delete". */
    val order: MutableList<String> = CopyOnWriteArrayList()

    /** A [Misstep.LATE] call's answer, given later by the test (ignored when the call was given up). */
    @Volatile var late: (() -> Unit)? = null

    @Volatile var failNext = false

    @Volatile var next: Misstep? = null

    @Volatile var failNextDelete = false

    /** The next delete never answers (a process that dies before it). */
    @Volatile var hangNextDelete = false

    override suspend fun token(): String {
        tokens.incrementAndGet()
        order += "token"
        if (failNext) {
            failNext = false
            throw java.io.IOException("SERVICE_NOT_AVAILABLE $token")
        }
        when (next.also { next = null }) {
            Misstep.FAIL -> throw java.io.IOException("SERVICE_NOT_AVAILABLE $token")
            Misstep.CANCEL -> throw kotlinx.coroutines.CancellationException("the task was cancelled")
            Misstep.HANG -> kotlinx.coroutines.awaitCancellation()
            // As Firebase's task: it answers later, also after the caller gave up (then ignored).
            Misstep.LATE -> return kotlinx.coroutines.suspendCancellableCoroutine { cont ->
                late = { cont.resumeWith(Result.success(token)) }
            }
            null -> Unit
        }
        return token
    }

    override suspend fun deleteToken() {
        deleteTries.incrementAndGet()
        order += "delete"
        if (failNextDelete) {
            failNextDelete = false
            throw java.io.IOException("SERVICE_NOT_AVAILABLE")
        }
        if (hangNextDelete) {
            hangNextDelete = false
            kotlinx.coroutines.awaitCancellation()
        }
        deletes.incrementAndGet()
    }
}

/** The device's push values in memory; one instance stands for the device across "processes". */
class MemoryPrefs : PushPrefs {
    @Volatile var asked = false

    @Volatile var pending = false

    override fun permissionAsked() = asked

    override fun markPermissionAsked() {
        asked = true
    }

    override fun clearPending() = pending

    /** Called with each write of the mark, before it is stored. */
    @Volatile var onSetPending: (Boolean) -> Unit = {}

    override fun setClearPending(pending: Boolean) {
        onSetPending(pending)
        this.pending = pending
    }
}

/** The facade's push calls: what was given and cleared, and [notes] answered by `note`. */
class FakePushCalls : PushCalls {
    val given: MutableList<String> = CopyOnWriteArrayList()
    val clears = AtomicInteger()

    /** The next `clearToken` throws (after being counted). */
    @Volatile var failNextClear = false

    @Volatile var answer: (Map<String, String>) -> PushNote? = { null }

    override suspend fun setToken(token: String) {
        given += token
    }

    override suspend fun clearToken() {
        clears.incrementAndGet()
        if (failNextClear) {
            failNextClear = false
            throw java.io.IOException("the facade's clear failed")
        }
    }

    override fun note(data: Map<String, String>): PushNote? = answer(data)
}

class FakeShelf : NotificationShelf {
    val tags: MutableSet<String> = Collections.synchronizedSet(LinkedHashSet())
    val cancelled: MutableList<String> = CopyOnWriteArrayList()

    override fun activeTags(): List<String> = synchronized(tags) { tags.toList() }

    override fun cancel(tag: String) {
        cancelled += tag
        tags -= tag
    }
}

class FakePush(override val configured: Boolean = true) : PushPlatform {
    @Volatile var allowedNow = true

    @Volatile var mayAskNow = false

    val fakeMessaging = FakeMessaging()
    val shown: MutableList<PushShown> = CopyOnWriteArrayList()
    override val shelf = FakeShelf()

    override val prefs = MemoryPrefs()

    val asked: Boolean get() = prefs.asked

    override fun allowed() = allowedNow

    override fun mayAsk() = mayAskNow

    override fun messaging(): PushMessaging = fakeMessaging

    override fun show(shown: PushShown) {
        this.shown += shown
        this.shelf.tags += shown.tag
    }
}

/** A push note as the facade makes one. */
fun note(
    kind: PushNoteKind = PushNoteKind.MESSAGE,
    account: String? = "acc",
    room: String? = "r1",
    thread: String? = null,
    title: String? = "Bob",
    text: String? = MARKER_TEXT,
    roomName: String? = null,
    sender: String? = null,
    encrypted: Boolean = false,
) = PushNote(
    accountId = account,
    kind = kind,
    roomId = room,
    roomKind = null,
    roomName = roomName,
    threadId = thread,
    messageId = "m1",
    senderName = sender,
    senderUsername = null,
    encrypted = encrypted,
    title = title,
    text = text,
    group = 0,
)

/**
 * Every log line of push is one of its fixed forms: a counter, the note's kind, an exception's
 * class; nothing taken from a push or a token (not a part of it, not its length or hash).
 */
private val PUSH_LOG = Regex(
    "push (token (given|cleared)|token: [A-Za-z]+|\\d+ (dropped: the core has not started|(not )?shown \\((MESSAGE|ID_ONLY|PLAIN|null)\\)|: [A-Za-z]+))",
)

fun assertPushLogsPlain(logs: List<String>) {
    for (line in logs) {
        if (line.startsWith("push")) org.junit.Assert.assertTrue(line, PUSH_LOG.matches(line))
    }
}

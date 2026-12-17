package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.PushNote
import io.github.sokolcloud.rustket.ffi.PushNoteKind
import java.util.Collections
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.atomic.AtomicInteger

/** A device token and a push text that must never reach a log line or a toString(). */
const val MARKER_TOKEN = "TOKEN-c0ffee-SECRET"
const val MARKER_TEXT = "TEXT-of-the-push-SECRET"

/** Firebase's token calls: counted; [failNext] makes the next call throw. */
class FakeMessaging(var token: String = MARKER_TOKEN) : PushMessaging {
    val tokens = AtomicInteger()
    val deletes = AtomicInteger()

    @Volatile var failNext = false

    override suspend fun token(): String {
        tokens.incrementAndGet()
        if (failNext) {
            failNext = false
            throw java.io.IOException("SERVICE_NOT_AVAILABLE $token")
        }
        return token
    }

    override suspend fun deleteToken() {
        deletes.incrementAndGet()
    }
}

/** The facade's push calls: what was given and cleared, and [notes] answered by `note`. */
class FakePushCalls : PushCalls {
    val given: MutableList<String> = CopyOnWriteArrayList()
    val clears = AtomicInteger()

    @Volatile var answer: (Map<String, String>) -> PushNote? = { null }

    override suspend fun setToken(token: String) {
        given += token
    }

    override suspend fun clearToken() {
        clears.incrementAndGet()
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

    @Volatile var asked = false

    override val prefs = object : PushPrefs {
        override fun permissionAsked() = asked

        override fun markPermissionAsked() {
            asked = true
        }
    }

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

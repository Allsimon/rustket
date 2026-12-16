package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.InviteLink
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.waitUntil
import java.util.concurrent.CopyOnWriteArrayList
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Test

/** The invite link's sheet: asked once, its failures and Retry, its caption, never written out. */
class InviteLinkTest {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val asked = CopyOnWriteArrayList<String>()
    private val logged = CopyOnWriteArrayList<String>()
    @Volatile private var answer: () -> InviteLink = { InviteLink(SECRET, null, null) }

    @After
    fun stop() = scope.cancel()

    private fun sheet() = InviteLinkModel(OpenRoom("srv", "R"), CoroutineScope(scope.coroutineContext + SupervisorJob()), {
        asked += "link"
        answer()
    }, { logged += it })

    @Test
    fun theLinkIsAskedOnceAndRetryOnlyAfterAFailure() = runBlocking<Unit> {
        val m = sheet()
        val s = m.state.await("the link") { it.link != null }
        assertEquals(SECRET, s.link!!.url)
        m.retry()
        assertEquals(listOf("link"), asked.toList())
        answer = { throw FfiException.Refused(Refusal.NOT_ALLOWED) }
        val failed = sheet()
        failed.state.await("refused") { it.failure != null }
        assertEquals(text("admin.not_allowed"), failed.state.value.failure)
        answer = { InviteLink(SECRET, null, 3u) }
        failed.retry()
        failed.state.await("the link") { it.link != null }
        assertEquals(3, asked.size)
        // Closed: the link is dropped.
        failed.close()
        assertNull(failed.state.value.link)
    }

    @Test
    fun eachFailureHasItsSentence() {
        val cases = listOf(
            FfiException.Refused(Refusal.NOT_ALLOWED) to text("admin.not_allowed"),
            FfiException.NotConnected() to text("mobile.invite.not_connected"),
            FfiException.UnknownRoom() to text("mobile.room.closed_gone"),
            FfiException.RateLimited(3_000u) to ErrorText.rateLimited(3_000u),
            FfiException.Network("x") to text("errors.network"),
            FfiException.Server("x") to text("mobile.error.server_generic"),
        )
        for ((e, sentence) in cases) {
            assertEquals("$e", sentence, InviteLinkRules.failure(e))
            assertResolvable(sentence)
        }
    }

    @Test
    fun theCaptionSaysTheExpiryAndTheUsesLeft() {
        val time: (Long) -> String = { "T$it" }
        val both = InviteLinkRules.caption(ShownLink(SECRET, 5L, 2u), time)
        assertEquals(text("room_panel.link_expires_or_uses", "time" to "T5", "count" to 2L), both)
        assertEquals(text("room_panel.link_expires", "time" to "T5"), InviteLinkRules.caption(ShownLink(SECRET, 5L, null), time))
        assertEquals(text("room_panel.link_uses_left", "count" to 2L), InviteLinkRules.caption(ShownLink(SECRET, null, 2u), time))
        assertEquals(text("room_panel.link_never_expires"), InviteLinkRules.caption(ShownLink(SECRET, null, null), time))
        for (t in listOf(both, InviteLinkRules.caption(ShownLink(SECRET, null, 2u), time), InviteLinkRules.caption(ShownLink(SECRET, null, null), time))) assertResolvable(t)
    }

    @Test
    fun theLinkIsNeverWrittenOutNorLogged() = runBlocking<Unit> {
        val m = sheet()
        val s = m.state.await("the link") { it.link != null }
        answer = { throw FfiException.Network(SECRET) }
        val f = sheet()
        f.state.await("failed") { it.failure != null }
        waitUntil("logged") { logged.isNotEmpty() }
        for (written in listOf(s.toString(), s.link.toString(), m.toString(), f.toString()) + logged) {
            assertFalse("the link in: $written", written.contains("SeCrEt"))
        }
    }

    private companion object {
        const val SECRET = "https://chat.example.com/invite/SeCrEt99"
    }
}

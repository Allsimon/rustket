package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.ffi.ErrorInfo
import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.JoinOffer
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.ffi.SendAvailability
import io.github.sokolcloud.rustket.ffi.TimelineSnapshot
import io.github.sokolcloud.rustket.waitUntil
import java.time.ZoneId
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** A preview's bar in place of the composer, and joining from it. */
class JoinTest {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val room = FakeRoom()

    @After
    fun stop() = scope.cancel()

    private fun preview(join: JoinOffer?, loaded: Boolean = true, loading: Boolean = false, error: ErrorInfo? = null): TimelineSnapshot =
        timeline(loading = loading, loaded = loaded, error = error).let {
            it.copy(header = header(send = SendAvailability.NOT_JOINED, join = join, canReact = false))
        }

    @Test
    fun theBarShowsOnlyWhileTheHeaderSaysNotJoined() {
        assertNull(JoinRules.bar(null, busy = false, error = null))
        assertNull(JoinRules.bar(header(send = SendAvailability.ALLOWED), busy = true, error = null))
        assertNull(JoinRules.bar(header(send = SendAvailability.READ_ONLY), busy = false, error = null))
        // No offer: the sentence alone.
        assertEquals(JoinBarModel(false, false, false, null), JoinRules.bar(header(send = SendAvailability.NOT_JOINED), true, text("x")))
        // An offer, then one with a code.
        assertEquals(
            JoinBarModel(true, false, false, null),
            JoinRules.bar(header(send = SendAvailability.NOT_JOINED, join = JoinOffer(false)), false, null),
        )
        val withCode = JoinRules.bar(header(send = SendAvailability.NOT_JOINED, join = JoinOffer(true)), busy = false, error = null)!!
        assertTrue(withCode.codeRequired)
        assertFalse(JoinRules.canJoin(withCode, " "))
        assertTrue(JoinRules.canJoin(withCode, "secret"))
        // Busy: no second tap.
        val busy = JoinRules.bar(header(send = SendAvailability.NOT_JOINED, join = JoinOffer(false)), busy = true, error = null)!!
        assertTrue(busy.busy)
        assertFalse(JoinRules.canJoin(busy, ""))
    }

    @Test
    fun aPreviewTheServerLetsNoNonMemberReadAsksToJoinOrSaysSo() {
        // Nothing loaded, nothing loading, no error: the facade asked for no page.
        assertEquals("mobile.join.to_read", JoinRules.unreadable(preview(JoinOffer(false), loaded = false))?.key)
        assertEquals("mobile.join.cannot_read", JoinRules.unreadable(preview(null, loaded = false))?.key)
        assertNull(JoinRules.unreadable(preview(JoinOffer(false), loaded = true)))
        assertNull(JoinRules.unreadable(preview(JoinOffer(false), loaded = false, loading = true)))
        assertNull(JoinRules.unreadable(preview(JoinOffer(false), loaded = false, error = ErrorInfo(ErrorKind.Network, null))))
        assertNull(JoinRules.unreadable(timeline(loaded = false)))
        assertNull(JoinRules.unreadable(null))
    }

    private fun opened(): RoomSession = RoomSession(
        OpenRoom("S", "R"),
        CoroutineScope(scope.coroutineContext + SupervisorJob()),
        scope,
        { observer ->
            room.observer = observer
            room
        },
        { ZoneId.of("UTC") },
        {},
        {},
    ).also { s ->
        s.start { true }
        runBlocking { s.phase.await("open") { it == RoomPhase.Open } }
    }

    @Test
    fun aJoinIsBusyUntilItAnswersAndTheComposerWaitsForTheHeader() = runBlocking<Unit> {
        val s = opened()
        room.publish(preview(JoinOffer(true)))
        val gate = CompletableDeferred<Unit>()
        room.joinAnswer = { gate.await() }
        s.joining.join("secret")
        waitUntil("join asked") { room.calls.contains("join:code") }
        assertTrue(s.joining.busy.value)
        // A second tap while it runs asks nothing.
        s.joining.join("secret")
        gate.complete(Unit)
        s.joining.busy.await("done") { !it }
        assertEquals(1, room.calls.count { it.startsWith("join:") })
        assertNull(s.joining.error.value)
        // Answered, but the header still says not joined: still the bar (the app decides nothing).
        assertTrue(JoinRules.bar(s.timeline.value?.header, s.joining.busy.value, s.joining.error.value) != null)
        room.publish(timeline(send = SendAvailability.ALLOWED))
        val joined = s.timeline.await("joined") { it?.header?.send == SendAvailability.ALLOWED }
        assertNull(JoinRules.bar(joined?.header, false, null))
    }

    @Test
    fun aWrongCodeAndOtherFailuresStayInTheBarUntilTheNextTry() = runBlocking<Unit> {
        val s = opened()
        room.publish(preview(JoinOffer(true)))
        room.joinAnswer = { throw FfiException.Refused(Refusal.WRONG_JOIN_CODE) }
        s.joining.join("wrong")
        assertEquals("mobile.refusal.wrong_join_code", s.joining.error.await("refused") { it != null }!!.key)
        // Busy ends after the error is set: wait for it rather than read it at once.
        s.joining.busy.await("not busy") { !it }
        val bar = JoinRules.bar(s.timeline.value?.header, s.joining.busy.value, s.joining.error.value)!!
        assertEquals("mobile.refusal.wrong_join_code", bar.error?.key)
        // The next try clears it; a network failure says so (a retry is harmless).
        val gate = CompletableDeferred<Unit>()
        room.joinAnswer = {
            gate.await()
            throw FfiException.Network("down")
        }
        s.joining.join("right")
        waitUntil("asked again") { room.calls.count { it.startsWith("join:") } == 2 }
        assertNull(s.joining.error.value)
        gate.complete(Unit)
        assertEquals("errors.network", s.joining.error.await("network") { it != null }!!.key)
        assertEquals(listOf("join:code", "join:code"), room.calls.filter { it.startsWith("join:") })
    }

    @Test
    fun aJoinWithoutACodeSendsNone() = runBlocking<Unit> {
        val s = opened()
        room.publish(preview(JoinOffer(false)))
        s.joining.join(null)
        s.joining.busy.await("done") { !it }
        assertEquals(listOf("join:-"), room.calls.filter { it.startsWith("join:") })
    }
}

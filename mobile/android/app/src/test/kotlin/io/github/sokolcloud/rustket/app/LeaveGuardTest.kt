package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.waitUntil
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.cancel
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * The ask before a sign-out or a server's removal: a generated passphrase waiting (true), none
 * (false), a failed or a slow ask (as true), one ask at a time, a cancelled ask's late answer
 * dropped, and what each warning's buttons lead to.
 */
class LeaveGuardTest {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val logouts = CopyOnWriteArrayList<String>()
    private val asks = AtomicInteger()
    private val answered = AtomicInteger()
    @Volatile private var gate: CompletableDeferred<Unit>? = null
    @Volatile private var answer: () -> Boolean = { false }

    @After
    fun stop() = scope.cancel()

    private fun guard(askMs: Long = 10_000) = LeaveGuard(
        scope,
        pending = { _ ->
            asks.incrementAndGet()
            try {
                gate?.await()
                answer()
            } finally {
                answered.incrementAndGet()
            }
        },
        logout = { logouts += it },
        log = {},
        askMs = askMs,
    )

    @Test
    fun noPassphraseSignsOutAtOnce() = runBlocking<Unit> {
        val g = guard()
        g.ask("s1", Leave.LOGOUT)
        waitUntil("signed out") { logouts.isNotEmpty() }
        assertEquals(listOf("s1"), logouts.toList())
        assertNull(g.state.value)
    }

    @Test
    fun noPassphraseShowsTheRemovalsOwnConfirmation() = runBlocking<Unit> {
        val g = guard()
        g.ask("s1", Leave.REMOVE)
        g.state.await("confirm") { it?.step == LeaveStep.CONFIRM }
        assertEquals("s1", g.confirmed())
        assertNull(g.state.value)
        assertNull(g.confirmed())
        assertTrue(logouts.isEmpty())
    }

    @Test
    fun aWaitingPassphraseWarnsFirst() = runBlocking<Unit> {
        answer = { true }
        val g = guard()
        g.ask("s1", Leave.LOGOUT)
        val warn = g.state.await("warning") { it?.step == LeaveStep.WARNING }!!
        assertEquals(Leave.LOGOUT, warn.leave)
        assertTrue(logouts.isEmpty())
        // Nothing confirmed from the warning.
        assertNull(g.confirmed())
        g.goOn()
        assertEquals(listOf("s1"), logouts.toList())
        assertNull(g.state.value)
        // The removal: the warning, then its own confirmation.
        g.ask("s1", Leave.REMOVE)
        g.state.await("warning") { it?.step == LeaveStep.WARNING }
        g.goOn()
        assertEquals(LeaveStep.CONFIRM, g.state.value?.step)
        assertEquals("s1", g.confirmed())
        assertEquals(1, logouts.size)
    }

    @Test
    fun aFailedAskCountsAsAWaitingPassphrase() = runBlocking<Unit> {
        answer = { throw FfiException.Internal("x") }
        val g = guard()
        g.ask("s1", Leave.LOGOUT)
        g.state.await("warning") { it?.step == LeaveStep.WARNING }
        assertTrue(logouts.isEmpty())
    }

    @Test
    fun aSlowAskCountsAsAWaitingPassphrase() = runBlocking<Unit> {
        val g = LeaveGuard(scope, pending = { _ -> awaitCancellation() }, logout = { logouts += it }, log = {}, askMs = 50)
        g.ask("s1", Leave.LOGOUT)
        g.state.await("warning") { it?.step == LeaveStep.WARNING }
        assertTrue(logouts.isEmpty())
    }

    @Test
    fun aSecondTapWhileAskingDoesNothing() = runBlocking<Unit> {
        val held = CompletableDeferred<Unit>().also { gate = it }
        val g = guard()
        g.ask("s1", Leave.LOGOUT)
        waitUntil("asked") { asks.get() == 1 }
        g.ask("s1", Leave.LOGOUT)
        g.ask("s2", Leave.REMOVE)
        assertEquals(LeaveAsk("s1", Leave.LOGOUT, LeaveStep.ASKING, 1), g.state.value)
        held.complete(Unit)
        waitUntil("signed out") { logouts.isNotEmpty() }
        assertEquals(1, asks.get())
        assertEquals(listOf("s1"), logouts.toList())
    }

    @Test
    fun aCancelledAsksAnswerIsDropped() = runBlocking<Unit> {
        val held = CompletableDeferred<Unit>().also { gate = it }
        val g = guard()
        g.ask("s1", Leave.LOGOUT)
        waitUntil("asked") { asks.get() == 1 }
        g.cancel()
        assertNull(g.state.value)
        held.complete(Unit)
        waitUntil("answered") { answered.get() == 1 }
        // A new ask after it is its own.
        gate = null
        answer = { true }
        g.ask("s2", Leave.REMOVE)
        val s = g.state.await("warning") { it?.step == LeaveStep.WARNING }!!
        assertEquals("s2", s.serverId)
        assertTrue(logouts.isEmpty())
        g.cancel()
        assertNull(g.state.value)
    }
}

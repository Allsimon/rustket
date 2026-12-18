package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.waitUntil
import java.util.concurrent.CopyOnWriteArrayList
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * The device token's way into the facade ([PushTokens]): asked and given only when the core has
 * started, the build has a project, the switch is on and the system allows notifications; again
 * at each check and with each new token; cleared and deleted at Firebase when the switch goes off
 * or the system blocks notifications. Nothing asked while a condition is missing. The token never
 * reaches the log.
 */
class PushTokensTest {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val messaging = FakeMessaging()
    private val calls = FakePushCalls()
    private val prefs = MemoryPrefs()
    private val logs = CopyOnWriteArrayList<String>()

    /** The text of each event the flow handled. */
    private val traced = CopyOnWriteArrayList<String>()

    @Volatile private var allowed = true

    /** Each event after the start reads whether notifications are allowed once (unless the switch is off). */
    private val reads = java.util.concurrent.atomic.AtomicInteger()

    @After
    fun stop() {
        scope.cancel()
        for (l in logs) assertFalse(l, l.contains(MARKER_TOKEN))
        assertPushLogsPlain(logs)
    }

    private fun tokens(configured: Boolean = true, on: CoroutineScope = scope, timeoutMs: Long = PushTokens.FIREBASE_TIMEOUT_MS) =
        PushTokens(
            on,
            configured,
            {
                reads.incrementAndGet()
                allowed
            },
            { messaging },
            calls,
            prefs,
            firebaseTimeoutMs = timeoutMs,
            trace = { traced += it.toString() },
        ) { logs += it }

    @Test
    fun aTokenIsGivenOnceEverythingHolds() {
        val t = tokens()
        t.switch(true)
        t.started()
        waitUntil("the token given") { calls.given.size == 1 }
        assertEquals(listOf(MARKER_TOKEN), calls.given.toList())
        assertEquals(1, messaging.tokens.get())
        // Each return to the foreground asks again.
        t.check()
        waitUntil("given again") { calls.given.size == 2 }
        assertEquals(0, calls.clears.get())
        assertEquals(0, messaging.deletes.get())
    }

    @Test
    fun nothingIsAskedBeforeTheStart() {
        val t = tokens()
        t.switch(true)
        t.check()
        t.newToken("other")
        // The start, the one condition missing so far: only then is the token asked.
        t.started()
        waitUntil("the token given") { calls.given.size == 1 }
        assertEquals(1, messaging.tokens.get())
        assertEquals(listOf(MARKER_TOKEN), calls.given.toList())
    }

    @Test
    fun nothingIsAskedWhileTheSwitchIsOff() {
        val t = tokens()
        t.switch(false)
        t.started()
        t.check()
        t.newToken("other")
        // Nothing touches Firebase while off, not even a clear.
        t.switch(true)
        waitUntil("the token given") { calls.given.size == 1 }
        assertEquals(1, messaging.tokens.get())
        assertEquals(0, messaging.deletes.get())
        assertEquals(0, calls.clears.get())
    }

    @Test
    fun nothingTouchesFirebaseWithoutAProject() {
        val t = tokens(configured = false)
        t.switch(true)
        t.started()
        t.check()
        t.newToken("other")
        t.switch(false)
        // A window in which nothing may happen.
        Thread.sleep(300)
        assertEquals(0, messaging.tokens.get())
        assertEquals(0, messaging.deletes.get())
        assertTrue(calls.given.isEmpty())
        assertEquals(0, calls.clears.get())
    }

    @Test
    fun blockedAtTheStartClearsOnceAndAsksNothing() {
        allowed = false
        val t = tokens()
        t.switch(true)
        t.started()
        waitUntil("cleared and deleted") { messaging.deletes.get() == 1 }
        assertEquals(1, calls.clears.get())
        t.check()
        t.newToken("other")
        waitUntil("both handled") { reads.get() == 3 }
        assertEquals(0, messaging.tokens.get())
        assertTrue(calls.given.isEmpty())
        // Allowed again (the person said yes): asked and given.
        allowed = true
        t.check()
        waitUntil("the token given") { calls.given.size == 1 }
        assertEquals(1, messaging.tokens.get())
        assertEquals(1, messaging.deletes.get())
        assertEquals(listOf(MARKER_TOKEN), calls.given.toList())
    }

    @Test
    fun switchingOffClearsAndDeletesAtFirebase() {
        val t = tokens()
        t.switch(true)
        t.started()
        waitUntil("the token given") { calls.given.size == 1 }
        t.switch(false)
        waitUntil("deleted at Firebase") { messaging.deletes.get() == 1 }
        assertEquals(1, calls.clears.get())
        // Again on: a token again.
        t.switch(true)
        waitUntil("given again") { calls.given.size == 2 }
        assertEquals(1, calls.clears.get())
    }

    @Test
    fun aBlockBySystemAfterATokenClearsIt() {
        val t = tokens()
        t.switch(true)
        t.started()
        waitUntil("the token given") { calls.given.size == 1 }
        allowed = false
        t.check()
        waitUntil("deleted at Firebase") { messaging.deletes.get() == 1 }
        assertEquals(1, calls.clears.get())
        // A further check while blocked clears nothing more; a new token is not given.
        t.check()
        t.newToken("other")
        waitUntil("both handled") { reads.get() == 4 }
        assertEquals(1, calls.clears.get())
        // The switch from on to off always clears (marked at the switch), even when blocked.
        t.switch(false)
        t.switch(true)
        waitUntil("all handled") { reads.get() == 5 }
        assertEquals(1, calls.given.size)
        assertEquals(2, calls.clears.get())
        allowed = true
        t.check()
        waitUntil("given again") { calls.given.size == 2 }
        assertEquals(2, calls.clears.get())
        assertEquals(2, messaging.deletes.get())
    }

    @Test
    fun aNewTokenIsGivenWhileWanted() {
        val t = tokens()
        t.switch(true)
        t.started()
        waitUntil("the token given") { calls.given.size == 1 }
        t.newToken("$MARKER_TOKEN-2")
        waitUntil("the new one given") { calls.given.size == 2 }
        assertEquals("$MARKER_TOKEN-2", calls.given[1])
        assertEquals(1, messaging.tokens.get())
    }

    @Test
    fun aFirebaseFailureIsLoggedWithoutTheTokenAndTriedAtTheNextCheck() {
        messaging.failNext = true
        val t = tokens()
        t.switch(true)
        t.started()
        waitUntil("the failure logged") { logs.any { it.contains("IOException") } }
        assertTrue(calls.given.isEmpty())
        t.check()
        waitUntil("given at the next check") { calls.given.size == 1 }
    }

    @Test
    fun aFailedDeleteIsTriedAgainAtTheNextCheck() {
        val t = tokens()
        t.switch(true)
        t.started()
        waitUntil("the token given") { calls.given.size == 1 }
        messaging.failNextDelete = true
        t.switch(false)
        waitUntil("the failure logged") { logs.any { it.contains("IOException") } }
        assertEquals(1, messaging.deleteTries.get())
        assertTrue("the clear is still pending", prefs.pending)
        // The next check clears again (one try), and this delete succeeds.
        t.check()
        waitUntil("cleared") { logs.contains("push token cleared") }
        assertEquals(2, messaging.deleteTries.get())
        assertEquals(1, messaging.deletes.get())
        assertFalse(prefs.pending)
        // Done: a further check while off touches nothing (a window in which nothing may happen).
        t.check()
        Thread.sleep(300)
        assertEquals(2, messaging.deleteTries.get())
    }

    @Test
    fun aClearCutShortByTheProcessEndIsMadeByTheNextProcess() {
        val first = CoroutineScope(SupervisorJob() + Dispatchers.Default)
        val t1 = tokens(on = first)
        t1.switch(true)
        t1.started()
        waitUntil("the token given") { calls.given.size == 1 }
        // Switched off; the process ends before Firebase's delete answers.
        messaging.hangNextDelete = true
        t1.switch(false)
        waitUntil("the delete under way") { messaging.deleteTries.get() == 1 }
        first.cancel()
        assertTrue(prefs.pending)
        // The next process (the same device's values) starts with the switch off: it clears again.
        val t2 = tokens()
        t2.switch(false)
        t2.started()
        waitUntil("deleted at Firebase") { messaging.deletes.get() == 1 }
        waitUntil("no longer pending") { !prefs.pending }
        assertEquals(2, calls.clears.get())
        assertEquals(1, messaging.tokens.get())
    }

    @Test
    fun aPendingClearGoesWhenATokenIsGivenAgain() {
        prefs.pending = true
        val t = tokens()
        t.switch(true)
        t.started()
        waitUntil("the token given") { calls.given.size == 1 }
        assertFalse(prefs.pending)
        // The delete made again first, then the token.
        assertEquals(listOf("delete", "token"), messaging.order.toList())
        assertEquals(0, calls.clears.get())
    }

    @Test
    fun aFailedTokenThenOffStillClears() {
        messaging.failNext = true
        val t = tokens()
        t.switch(true)
        t.started()
        waitUntil("the failure logged") { logs.any { it.contains("IOException") } }
        assertTrue(calls.given.isEmpty())
        // An earlier process may have registered the token: the switch from on to off clears.
        t.switch(false)
        waitUntil("deleted at Firebase") { messaging.deletes.get() == 1 }
        assertEquals(1, calls.clears.get())
        waitUntil("no longer pending") { !prefs.pending }
    }

    @Test
    fun aTimedOutTokenThenOffClearsAndItsLateAnswerIsDropped() {
        messaging.next = Misstep.LATE
        val t = tokens(timeoutMs = 200)
        t.switch(true)
        t.started()
        waitUntil("the timeout logged") { logs.any { it.contains("FirebaseTimeout") } }
        t.switch(false)
        waitUntil("deleted at Firebase") { messaging.deletes.get() == 1 }
        // Firebase answers the given-up call now: nothing reaches the facade (a window).
        checkNotNull(messaging.late).invoke()
        Thread.sleep(300)
        assertTrue(calls.given.isEmpty())
        assertEquals(1, calls.clears.get())
    }

    @Test
    fun aPendingClearStaysUntilATokenIsGiven() {
        val t = tokens()
        t.switch(true)
        t.started()
        waitUntil("the token given") { calls.given.size == 1 }
        messaging.failNextDelete = true
        t.switch(false)
        waitUntil("the delete failed") { logs.any { it.contains("IOException") } }
        assertTrue(prefs.pending)
        // On again: the delete made again, but the token call fails; still pending.
        messaging.failNext = true
        t.switch(true)
        waitUntil("the token asked") { messaging.tokens.get() == 2 }
        waitUntil("the token's failure logged") { logs.count { it.contains("IOException") } == 2 }
        assertTrue("dropped without a token given", prefs.pending)
        assertEquals(1, calls.given.size)
        // Off again: cleared.
        t.switch(false)
        waitUntil("cleared") { logs.contains("push token cleared") }
        assertEquals(listOf("token", "delete", "delete", "token", "delete"), messaging.order.toList())
        assertFalse(prefs.pending)
    }

    @Test
    fun aPermissionLostAfterAFailedTokenClears() {
        // Blocked at the start: the process's one clear for a block is made.
        allowed = false
        val t = tokens()
        t.switch(true)
        t.started()
        waitUntil("cleared") { messaging.deletes.get() == 1 }
        // Allowed, but the token call fails; then blocked again: cleared again (an earlier
        // process may have registered the token), though this one gave nothing.
        allowed = true
        messaging.failNext = true
        t.check()
        waitUntil("the failure logged") { logs.any { it.contains("IOException") } }
        allowed = false
        t.check()
        waitUntil("deleted at Firebase again") { messaging.deletes.get() == 2 }
        assertEquals(2, calls.clears.get())
        assertTrue(calls.given.isEmpty())
    }

    @Test
    fun aTimedOutDeleteIsMadeAgainBeforeTheNextToken() {
        val t = tokens(timeoutMs = 200)
        t.switch(true)
        t.started()
        waitUntil("the token given") { calls.given.size == 1 }
        messaging.hangNextDelete = true
        t.switch(false)
        // The delete's own bound: it fails in time and stays pending.
        waitUntil("the delete's timeout logged") { logs.any { it.contains("FirebaseTimeout") } }
        assertTrue(prefs.pending)
        // On again: Firebase may still run the late delete, so it is made again before the token.
        t.switch(true)
        waitUntil("given again") { calls.given.size == 2 }
        assertEquals(listOf("token", "delete", "delete", "token"), messaging.order.toList())
        assertFalse(prefs.pending)
    }

    @Test
    fun aDeleteThatDoesNotAnswerFailsInTimeAndIsTriedAgain() {
        val t = tokens(timeoutMs = 200)
        t.switch(true)
        t.started()
        waitUntil("the token given") { calls.given.size == 1 }
        messaging.hangNextDelete = true
        t.switch(false)
        waitUntil("the delete's timeout logged") { logs.any { it.contains("FirebaseTimeout") } }
        assertTrue(prefs.pending)
        t.check()
        waitUntil("deleted") { messaging.deletes.get() == 1 }
        waitUntil("no longer pending") { !prefs.pending }
    }

    @Test
    fun aSwitchOffIsMarkedBeforeItsEventIsHandled() {
        // A process whose flow never gets to its events (it ends first).
        val gone = CoroutineScope(SupervisorJob() + Dispatchers.Default).apply { cancel() }
        val t1 = tokens(on = gone)
        t1.switch(true)
        assertFalse(prefs.pending)
        t1.switch(false)
        assertTrue(prefs.pending)
        // The next process starts with the switch off: it clears.
        val t2 = tokens()
        t2.switch(false)
        t2.started()
        waitUntil("deleted at Firebase") { messaging.deletes.get() == 1 }
        waitUntil("no longer pending") { !prefs.pending }
        assertEquals(1, calls.clears.get())
        assertEquals(0, messaging.tokens.get())
    }

    @Test
    fun aPendingClearWaitsUntilTheSwitchIsKnown() {
        prefs.pending = true
        val t = tokens()
        // Started before the switch's first value: the switch may be on, so nothing is cleared yet.
        t.started()
        t.check()
        waitUntil("the check handled") { traced.size == 2 }
        t.newToken("other")
        waitUntil("the check done") { traced.size == 3 }
        assertEquals(0, messaging.deleteTries.get())
        assertEquals(0, calls.clears.get())
        t.switch(false)
        waitUntil("deleted at Firebase") { messaging.deletes.get() == 1 }
    }

    @Test
    fun aFailedFacadeClearStillDeletesAtFirebase() {
        val t = tokens()
        t.switch(true)
        t.started()
        waitUntil("the token given") { calls.given.size == 1 }
        calls.failNextClear = true
        t.switch(false)
        waitUntil("deleted at Firebase") { messaging.deletes.get() == 1 }
        waitUntil("the facade's failure logged") { logs.any { it.contains("IOException") } }
        assertEquals(1, calls.clears.get())
        assertFalse(prefs.pending)
    }

    @Test
    fun aCancelledFirebaseCallEndsOnlyItsEvent() {
        messaging.next = Misstep.CANCEL
        val t = tokens()
        t.switch(true)
        t.started()
        waitUntil("the cancellation logged") { logs.any { it.contains("CancellationException") } }
        assertTrue(calls.given.isEmpty())
        // The flow goes on: the next check asks again.
        t.check()
        waitUntil("given at the next check") { calls.given.size == 1 }
        t.switch(false)
        waitUntil("cleared") { messaging.deletes.get() == 1 }
    }

    @Test
    fun aFirebaseCallThatDoesNotAnswerFailsInTime() {
        messaging.next = Misstep.HANG
        val t = tokens(timeoutMs = 200)
        t.switch(true)
        t.started()
        waitUntil("the timeout logged") { logs.any { it.contains("FirebaseTimeout") } }
        assertTrue(calls.given.isEmpty())
        t.check()
        waitUntil("given at the next check") { calls.given.size == 1 }
    }

    @Test
    fun theTokenIsNeverInWhatTheFlowCarriesLogsOrHolds() {
        val t = tokens()
        t.switch(true)
        t.started()
        t.newToken(MARKER_TOKEN)
        waitUntil("given twice") { calls.given.size == 2 }
        messaging.failNext = true
        t.check()
        waitUntil("the failure logged") { logs.any { it.contains("IOException") } }
        t.switch(false)
        waitUntil("cleared") { messaging.deletes.get() == 1 }
        assertTrue("every event traced", traced.size >= 5 && traced.any { it.contains("NewToken") })
        for (text in traced + logs + t.toString()) assertFalse(text, text.contains(MARKER_TOKEN))
        // Nothing it keeps holds the token.
        for (field in PushTokens::class.java.declaredFields) {
            field.isAccessible = true
            val value = field.get(t)
            assertFalse(field.name, value is String && value.contains(MARKER_TOKEN))
            assertFalse(field.name, value.toString().contains(MARKER_TOKEN))
        }
    }
}

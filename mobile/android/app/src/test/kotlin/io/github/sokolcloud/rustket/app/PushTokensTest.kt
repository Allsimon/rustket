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
    private val logs = CopyOnWriteArrayList<String>()

    @Volatile private var allowed = true

    /** Each event after the start reads whether notifications are allowed once (unless the switch is off). */
    private val reads = java.util.concurrent.atomic.AtomicInteger()

    @After
    fun stop() {
        scope.cancel()
        for (l in logs) assertFalse(l, l.contains(MARKER_TOKEN))
    }

    private fun tokens(configured: Boolean = true) =
        PushTokens(scope, configured, {
            reads.incrementAndGet()
            allowed
        }, { messaging }, calls) { logs += it }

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
        t.switch(false)
        t.switch(true)
        waitUntil("all handled") { reads.get() == 5 }
        assertEquals(1, calls.given.size)
        allowed = true
        t.check()
        waitUntil("given again") { calls.given.size == 2 }
        assertEquals(1, calls.clears.get())
        assertEquals(1, messaging.deletes.get())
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
    fun noEventCarriesTheTokenInItsText() {
        val t = tokens()
        t.switch(true)
        t.started()
        t.newToken(MARKER_TOKEN)
        waitUntil("given") { calls.given.size == 2 }
        assertFalse(t.toString().contains(MARKER_TOKEN))
    }
}

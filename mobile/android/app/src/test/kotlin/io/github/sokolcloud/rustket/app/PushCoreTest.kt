package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.HostLibrary
import io.github.sokolcloud.rustket.RestStub
import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.ffi.AccountPhase
import io.github.sokolcloud.rustket.ffi.PushNoteKind
import io.github.sokolcloud.rustket.ffi.PushState
import io.github.sokolcloud.rustket.ffi.PushStatus
import io.github.sokolcloud.rustket.ffi.Rustket
import io.github.sokolcloud.rustket.waitUntil
import java.util.concurrent.CopyOnWriteArrayList
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.async
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

/**
 * [AppCore]'s wiring of push over a real `Rustket` (the facade's push and lifecycle calls
 * recorded, Android's side faked): the core starts suspended and only an activity's start
 * resumes it; a push waits for the start (bounded) and is shown by the rules; the token follows
 * the start, the switch and the foreground; a tap only navigates; the cancels; the settings'
 * section. Nothing of a push or of the token reaches the log.
 */
class PushCoreTest {
    private val stubs = CopyOnWriteArrayList<RestStub>()
    private val rustkets = CopyOnWriteArrayList<Rustket>()
    private val logs = CopyOnWriteArrayList<String>()
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val platform = FakePush()
    private val calls = FakePushCalls()

    /** The facade's lifecycle calls in order; `start` waits for [startGate]. */
    private val life = CopyOnWriteArrayList<String>()
    @Volatile private var gate = CompletableDeferred<Unit>().apply { complete(Unit) }

    @Before
    fun assume() {
        HostLibrary.assume()
        HostLibrary.assumeNoProxyFor127()
    }

    @After
    fun stop() {
        try {
            scope.cancel()
            rustkets.forEach { it.close() }
        } finally {
            stubs.forEach { it.close() }
        }
        for (l in logs) {
            assertFalse(l, l.contains(MARKER_TEXT) || l.contains(MARKER_TOKEN) || l.contains("r1") || l.contains("Bob"))
        }
    }

    private fun core(waitMs: Long = AppCore.PUSH_START_WAIT_MS): AppCore {
        val r = Rustket.withMemorySecrets(HostLibrary.tempDirs()).also { rustkets += it }
        val real = LifeCalls.of(r)
        val recorded = object : LifeCalls {
            override fun beginSuspended() {
                life += "beginSuspended"
                real.beginSuspended()
            }

            override suspend fun start() {
                life += "start"
                gate.await()
                real.start()
            }

            override suspend fun suspend() {
                life += "suspend"
                real.suspend()
            }

            override fun resume() {
                life += "resume"
                real.resume()
            }

            override suspend fun secretsStatus() {
                life += "secrets"
                real.secretsStatus()
            }
        }
        return AppCore(
            r,
            debug = false,
            clock = { System.nanoTime() / 1_000_000 },
            log = { logs += it },
            push = platform,
            pushCalls = calls,
            lifeCalls = recorded,
            pushStartWaitMs = waitMs,
        )
    }

    /** A started core with one (never signed-in) account; its id. */
    private suspend fun withAccount(core: AppCore): String {
        val s = RestStub().also { stubs += it }
        core.launch()
        core.lifecycle.state.await("started") { it == StartState.Started }
        core.probe(s.url).use { core.addServer(it) }
        return core.accounts.value.single().serverId
    }

    @Test
    fun theCoreStartsSuspendedAndAnActivityResumesIt() = runBlocking<Unit> {
        val core = core()
        core.launch()
        core.lifecycle.state.await("started") { it == StartState.Started }
        waitUntil("the start's secrets") { life.contains("secrets") }
        assertEquals(listOf("beginSuspended", "start", "secrets"), life.toList())
        // Nothing resumes until an activity starts (a push may come meanwhile).
        core.pushArrived(mapOf("title" to "x"))
        assertFalse(life.contains("resume"))
        core.toForeground()
        waitUntil("resumed") { life.size == 5 }
        assertEquals(listOf("beginSuspended", "start", "secrets", "resume", "secrets"), life.toList())
        core.toBackground()
        waitUntil("suspended") { life.size == 6 }
        assertEquals("suspend", life.last())
    }

    @Test
    fun aPushIsShownByTheRules() = runBlocking<Unit> {
        val core = core()
        val sid = withAccount(core)
        calls.answer = { data -> if (data["kind"] == "plain") note(kind = PushNoteKind.PLAIN, account = null, room = null) else note(account = sid) }
        // In the background: one notification for the room.
        core.pushArrived(mapOf("kind" to "message"))
        assertEquals(1, platform.shown.size)
        assertEquals("$sid|r1", platform.shown.single().tag)
        assertEquals(PushTarget(sid, "r1", null), platform.shown.single().target)
        // In the foreground: room messages are not shown, a plain note is.
        core.toForeground()
        core.pushArrived(mapOf("kind" to "message"))
        assertEquals(1, platform.shown.size)
        core.pushArrived(mapOf("kind" to "plain"))
        assertEquals(2, platform.shown.size)
        // Notifications off: nothing.
        core.toBackground()
        core.setNotifications(false)
        core.appSettings.await("off") { !it.notifications }
        core.pushArrived(mapOf("kind" to "plain"))
        core.pushArrived(mapOf("kind" to "message"))
        assertEquals(2, platform.shown.size)
        // Not read by the facade: nothing.
        core.setNotifications(true)
        calls.answer = { null }
        core.pushArrived(mapOf("kind" to "message"))
        assertEquals(2, platform.shown.size)
        assertTrue(logs.any { it.startsWith("push 1 shown (MESSAGE)") })
    }

    @Test
    fun aPushBeforeTheStartWaitsForIt() = runBlocking<Unit> {
        gate = CompletableDeferred()
        val core = core()
        calls.answer = { note(kind = PushNoteKind.PLAIN, account = null, room = null) }
        core.launch()
        val arriving = scope.async { core.pushArrived(emptyMap()) }
        waitUntil("the start under way") { life.contains("start") }
        assertTrue(platform.shown.isEmpty())
        gate.complete(Unit)
        withTimeout(10_000) { arriving.await() }
        assertEquals(1, platform.shown.size)
    }

    @Test
    fun aPushIsDroppedWhenTheStartTakesTooLong() = runBlocking<Unit> {
        gate = CompletableDeferred()
        val core = core(waitMs = 200)
        calls.answer = { note(kind = PushNoteKind.PLAIN, account = null, room = null) }
        core.launch()
        core.pushArrived(emptyMap())
        assertTrue(platform.shown.isEmpty())
        assertTrue(logs.any { it == "push 1 dropped: the core has not started" })
        gate.complete(Unit)
    }

    @Test
    fun theTokenFollowsTheStartTheSwitchAndTheForeground() = runBlocking<Unit> {
        val core = core()
        core.launch()
        waitUntil("the token given at the start") { calls.given.size == 1 }
        assertEquals(MARKER_TOKEN, calls.given.single())
        core.toForeground()
        waitUntil("given again in the foreground") { calls.given.size == 2 }
        core.setNotifications(false)
        waitUntil("deleted at Firebase") { platform.fakeMessaging.deletes.get() == 1 }
        assertEquals(1, calls.clears.get())
        core.setNotifications(true)
        waitUntil("given again") { calls.given.size == 3 }
        core.pushTokenRenewed("$MARKER_TOKEN-new")
        waitUntil("the new one given") { calls.given.size == 4 }
        assertEquals("$MARKER_TOKEN-new", calls.given.last())
        // The system blocks notifications: the next check clears.
        platform.allowedNow = false
        core.refreshPush()
        waitUntil("cleared") { calls.clears.get() == 2 }
        assertFalse(core.pushSection.first().blocked == null)
    }

    @Test
    fun turningTheSwitchOnAsksForThePermission() = runBlocking<Unit> {
        platform.mayAskNow = true
        val core = core()
        core.launch()
        val asked = scope.async { core.permissionAsks.first() }
        core.setNotifications(false)
        core.setNotifications(true)
        withTimeout(10_000) { asked.await() }
        assertTrue(platform.asked)
    }

    @Test
    fun aTapIsCheckedAndOnlyNavigates() = runBlocking<Unit> {
        val core = core()
        val sid = withAccount(core)
        val nav = core.nav.value
        // Hostile or foreign extras: nothing.
        core.openPush("android.intent.action.VIEW", sid, "r1", null)
        core.openPush(PushTap.ACTION, "not-an-account", "r1", null)
        core.openPush(PushTap.ACTION, sid + "x", "r1", null)
        // A valid tap: the room asked of the account's list (never of the server).
        core.openPush(PushTap.ACTION, sid, "r1", "t1")
        val request = core.roomRequest.await("the room asked") { it != null }!!
        assertEquals(RoomRequest(sid, "r1", null, "t1", listOnly = true), request)
        assertEquals(nav.room, core.nav.value.room)
        // Without a room (or with a hostile one): the account's list.
        core.openPush(PushTap.ACTION, sid, "\u0000", "t1")
        core.nav.await("the account's list") { it.selected == sid && it.room == null }
        core.roomRequest.await("no room asked") { it == null }
    }

    @Test
    fun notificationsGoWithTheirRoomTheirAccountAndTheSwitch() = runBlocking<Unit> {
        val core = core()
        // The room on screen (restored), in the foreground: its notification goes.
        core.restoreNav(SavedNav(selected = "x", room = OpenRoom("x", "r9"), accountScreen = null))
        platform.shelf.tags += listOf("x|r9", "x|r8")
        val sid = withAccount(core)
        platform.shelf.tags += listOf("$sid|r1", "$sid|", "plain")
        assertFalse(platform.shelf.cancelled.contains("x|r9"))
        core.toForeground()
        waitUntil("the room's notification cancelled") { platform.shelf.cancelled.contains("x|r9") }
        // The account removed: its notifications go.
        core.removeServer(sid)
        waitUntil("the account's cancelled") { "$sid|r1" in platform.shelf.cancelled && "$sid|" in platform.shelf.cancelled }
        assertTrue("plain" in platform.shelf.tags)
        // The switch off: all go.
        core.setNotifications(false)
        waitUntil("all cancelled") { platform.shelf.tags.isEmpty() }
    }

    @Test
    fun theSectionListsSignedInAccounts() = runBlocking<Unit> {
        val core = core()
        val sid = withAccount(core)
        val entry = core.accounts.value.single()
        assertTrue(core.pushSection.first().accounts.isEmpty())
        val t = entry.timedFlow.value
        entry.timedFlow.value = TimedSnapshot(t.snapshot.copy(phase = AccountPhase.SignedIn, push = PushState(PushStatus.REGISTERED, true)), t.receivedAtMs)
        val line = withTimeout(10_000) { core.pushSection.first { it.accounts.isNotEmpty() } }.accounts.single()
        assertEquals(sid, line.serverId)
        assertEquals("mobile.push.state_registered", line.state.key)
        assertEquals("mobile.push.official_gateway", line.gatewayNote?.key)
    }
}

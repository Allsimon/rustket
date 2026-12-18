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
import kotlinx.coroutines.launch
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
        assertPushLogsPlain(logs)
    }

    private fun core(waitMs: Long = AppCore.PUSH_START_WAIT_MS, roomWaitMs: Long = 300): AppCore {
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
            pushRoomWaitMs = roomWaitMs,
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
    fun aSwitchOffIsMarkedBeforeTheSettingIsSaved() = runBlocking<Unit> {
        val core = core()
        core.launch()
        core.lifecycle.state.await("started") { it == StartState.Started }
        core.appSettings.await("on") { it.notifications }
        // The switch's value at each write of the mark.
        val marks = CopyOnWriteArrayList<Boolean>()
        platform.prefs.onSetPending = { on -> if (on) marks += core.appSettings.value.notifications }
        core.setNotifications(false)
        // Marked while the setting still said on (the token flow's own mark comes after it). Not
        // the stored mark itself: the flow's clear may already have removed it.
        assertEquals(true, marks.firstOrNull())
        // Already off: no new mark from the switch (a window in which nothing may happen).
        waitUntil("the flow's clear done") { !platform.prefs.pending }
        val before = marks.size
        core.setNotifications(false)
        Thread.sleep(300)
        assertEquals(before, marks.size)
    }

    @Test
    fun aBuildWithoutFirebaseMarksNothing() = runBlocking<Unit> {
        val unconfigured = FakePush(configured = false)
        val r = Rustket.withMemorySecrets(HostLibrary.tempDirs()).also { rustkets += it }
        val core = AppCore(r, debug = false, clock = { System.nanoTime() / 1_000_000 }, log = { logs += it }, push = unconfigured, pushCalls = calls)
        core.launch()
        core.lifecycle.state.await("started") { it == StartState.Started }
        core.appSettings.await("on") { it.notifications }
        core.setNotifications(false)
        core.appSettings.await("off") { !it.notifications }
        Thread.sleep(300)
        assertFalse(unconfigured.prefs.pending)
        assertEquals(0, unconfigured.fakeMessaging.deleteTries.get())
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
        // Spent only when an activity shows the dialog (a process without one keeps the ask).
        assertFalse(platform.asked)
        core.permissionLaunched()
        assertTrue(platform.asked)
    }

    /** A started core, in the foreground, with one account signed in on the stub (no session: its WebSocket answers 404). */
    private suspend fun signedIn(core: AppCore): Pair<String, RestStub> {
        val s = RestStub().also { stubs += it }
        s.route("POST", "/api/v1/login", RestStub.Reply.fixture(200, "login_success.json"))
        s.route("POST", "/api/v1/logout", RestStub.Reply.json(200, """{"status":"success","data":{}}"""))
        core.launch()
        core.toForeground()
        core.lifecycle.state.await("started") { it == StartState.Started }
        core.probe(s.url).use { core.addServer(it) }
        val entry = core.accounts.value.single()
        entry.timed.await("signed out with options") { it.snapshot.phase is AccountPhase.SignedOut && it.snapshot.login?.options != null }
        core.loginPassword(entry.serverId, "alice", "alicepass")
        entry.timed.await("signed in") { it.snapshot.phase == AccountPhase.SignedIn }
        return entry.serverId to s
    }

    @Test
    fun aSignInAsksOnceAndASignOutCancelsTheAccountsNotifications() = runBlocking<Unit> {
        platform.mayAskNow = true
        val core = core()
        val asks = java.util.concurrent.atomic.AtomicInteger()
        scope.launch { core.permissionAsks.collect { asks.incrementAndGet() } }
        val (sid, _) = signedIn(core)
        waitUntil("asked after the sign-in") { asks.get() == 1 }
        // The activity showed the dialog: spent.
        core.permissionLaunched()
        platform.shelf.tags += listOf("$sid|r1", "$sid|", "plain")
        core.logout(sid)
        waitUntil("the account's notifications cancelled") { "$sid|r1" in platform.shelf.cancelled && "$sid|" in platform.shelf.cancelled }
        assertTrue("plain" in platform.shelf.tags)
        // Signed in again: not asked again (a window in which nothing may happen).
        val entry = core.accounts.value.single()
        entry.timed.await("signed out") { it.snapshot.phase is AccountPhase.SignedOut }
        core.loginPassword(sid, "alice", "alicepass")
        entry.timed.await("signed in again") { it.snapshot.phase == AccountPhase.SignedIn }
        Thread.sleep(300)
        assertEquals(1, asks.get())
    }

    @Test
    fun aTappedRoomTheListLacksEndsOnTheListAndAsksTheServerNothing() = runBlocking<Unit> {
        val core = core()
        val (sid, s) = signedIn(core)
        val entry = core.accounts.value.single()
        // The account's list, loaded, without the room. The stub has no session, so the facade
        // never loads one: the test stands in for the load, also over a list the facade
        // publishes meanwhile.
        val loaded = RoomListView.EMPTY.copy(revision = 1u, loaded = true)
        scope.launch { entry.viewFlow.collect { if (!it.loaded) entry.viewFlow.value = loaded } }
        entry.viewFlow.await("the list loaded") { it.loaded }
        val before = s.requests.size
        core.openPush(PushTap.ACTION, sid, "tapped-room-id", "tapped-thread-id")
        core.messages.await("not in your list") { list -> list.any { it.text.key == "mobile.link.room_not_found" } }
        val nav = core.nav.value
        assertEquals(sid, nav.selected)
        assertNull(nav.room)
        assertNull(nav.opening)
        assertNull(core.roomRequest.value)
        // A window in which no request for the room may go out.
        Thread.sleep(300)
        val after = s.requests.drop(before)
        assertFalse(after.toString(), after.any { r -> listOf(r.path, r.query.orEmpty(), r.body).any { "tapped-" in it } })
    }

    /**
     * The first message of a new conversation: its room is not in the list of before the app
     * went away and comes with the next one. The tap waits for it instead of saying "not in
     * your list".
     */
    @Test
    fun aTappedRoomThatArrivesWithTheNextListOpens() = runBlocking<Unit> {
        val core = core(roomWaitMs = 20_000)
        val (sid, _) = signedIn(core)
        val entry = core.accounts.value.single()
        // The list of before: loaded, without the room (the test stands in for the facade's
        // list, as above), until the room is let in.
        val arrived = java.util.concurrent.atomic.AtomicBoolean(false)
        val before = RoomListView.EMPTY.copy(revision = 1u, loaded = true)
        val after = before.copy(revision = 2u, sections = listOf(section("s", row("new-room-id"))))
        scope.launch {
            entry.viewFlow.collect { v ->
                val want = if (arrived.get()) after else before
                if (v != want) entry.viewFlow.value = want
            }
        }
        entry.viewFlow.await("the list loaded") { it.loaded }
        core.openPush(PushTap.ACTION, sid, "new-room-id", null)
        core.roomRequest.await("the room asked") { it != null }
        // A window in which the tap must neither give up nor open anything.
        Thread.sleep(400)
        assertFalse(core.messages.value.any { it.text.key == "mobile.link.room_not_found" })
        assertNull(core.nav.value.room)
        arrived.set(true)
        entry.viewFlow.value = after
        core.nav.await("the room opened") { it.room == OpenRoom(sid, "new-room-id") }
        core.roomRequest.await("the request taken") { it == null }
        assertFalse(core.messages.value.any { it.text.key == "mobile.link.room_not_found" })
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

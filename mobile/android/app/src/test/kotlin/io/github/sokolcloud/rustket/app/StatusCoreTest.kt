package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.HostLibrary
import io.github.sokolcloud.rustket.RestStub
import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.ffi.Account
import io.github.sokolcloud.rustket.ffi.PresenceStatus
import io.github.sokolcloud.rustket.ffi.Rustket
import io.github.sokolcloud.rustket.ffi.StatusClear
import io.github.sokolcloud.rustket.ffi.StatusOptions
import io.github.sokolcloud.rustket.waitUntil
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

/**
 * [AppCore]'s wiring of the status sheet over a real `Rustket` (the facade's status calls
 * answered by a fake): the options read again when the account's state changes while the sheet
 * is open, the sheet closed when its account screen leaves or a screen covers it.
 */
class StatusCoreTest {
    private val stubs = CopyOnWriteArrayList<RestStub>()
    private val rustkets = CopyOnWriteArrayList<Rustket>()
    private val reads = AtomicInteger()
    private val sent = CopyOnWriteArrayList<Pair<PresenceStatus, StatusClear>>()
    @Volatile private var link = true

    /** The device's wall clock in these tests: 2026-12-17 12:00 UTC, far from any monotonic clock's value. */
    @Volatile private var wall = java.time.Instant.parse("2026-12-17T12:00:00Z").toEpochMilli()

    private val calls = object : StatusCalls {
        override suspend fun options(): StatusOptions {
            reads.incrementAndGet()
            return statusOptions()
        }

        override suspend fun setStatus(status: PresenceStatus, clear: StatusClear) {
            sent += status to clear
        }

        override suspend fun setCustomStatus(id: String, clear: StatusClear) = Unit

        override suspend fun setStatusText(text: String, clear: StatusClear) = Unit

        override suspend fun keepStatus() = Unit
    }

    @Before
    fun assume() {
        HostLibrary.assume()
        HostLibrary.assumeNoProxyFor127()
    }

    @After
    fun stop() {
        try {
            rustkets.forEach { it.close() }
        } finally {
            stubs.forEach { it.close() }
        }
    }

    /** A started core with one account, its account screen and the status sheet open. */
    private suspend fun sheetOpen(): Pair<AppCore, AccountEntry> {
        val s = RestStub().also { stubs += it }
        val r = Rustket.withMemorySecrets(HostLibrary.tempDirs()).also { rustkets += it }
        // The stub's account never signs in: "connected" follows [link] (the real rule has its own test).
        val core = AppCore(
            r,
            debug = false,
            clock = { System.nanoTime() / 1_000_000 },
            log = {},
            statusCalls = { _: Account -> calls },
            wallClock = { wall },
            connected = { link },
        )
        core.launch()
        // As an activity's start: the core starts suspended (a process may be started for a push).
        core.toForeground()
        core.lifecycle.state.await("started") { it == StartState.Started }
        core.probe(s.url).use { core.addServer(it) }
        val entry = core.accounts.value.single()
        core.openAccountScreen(entry.serverId)
        core.openStatusSheet(entry.serverId)
        entry.status.state.await("options read") { it.open && it.options != null }
        return core to entry
    }

    private fun noReadFor(ms: Long, count: Int) {
        val until = System.nanoTime() + ms * 1_000_000
        while (System.nanoTime() < until) {
            assertEquals(count, reads.get())
            Thread.sleep(10)
        }
    }

    @Test
    fun anOpenSheetReadsItsOptionsAgainWhenTheStateChanges() = runBlocking<Unit> {
        val (_, entry) = sheetOpen()
        val before = reads.get()
        bumpRevision(entry)
        waitUntil("read again") { reads.get() > before }
    }

    @Test
    fun theSheetClosesWhenItsAccountScreenLeavesOrIsCovered() = runBlocking<Unit> {
        val (core, entry) = sheetOpen()
        // The profile screen over the account screen covers it.
        core.openProfile(entry.serverId)
        entry.status.state.await("closed under the profile") { !it.open }
        core.back(Screen.Profile(entry.serverId))
        core.openStatusSheet(entry.serverId)
        entry.status.state.await("open again") { it.open }
        core.back(Screen.Account(entry.serverId))
        val s = entry.status.state.await("closed") { !it.open }
        assertFalse(s.open)
        // Closed: a state change reads nothing.
        val before = reads.get()
        bumpRevision(entry)
        noReadFor(300, before)
    }

    @Test
    fun aLatePassOfTheNavigationDoesNotCloseTheSheetOpenedSince() = runBlocking<Unit> {
        val (core, entry) = sheetOpen()
        core.closeStatusSheet(entry.serverId)
        entry.status.state.await("closed") { !it.open }
        // The pass for a state without the account screen's sheet (the profile over it) is held
        // before its decision; meanwhile the profile goes and the sheet is opened again.
        val entered = kotlinx.coroutines.CompletableDeferred<Unit>()
        val release = java.util.concurrent.CountDownLatch(1)
        val once = java.util.concurrent.atomic.AtomicBoolean()
        entry.status.deciding = {
            if (once.compareAndSet(false, true)) {
                entered.complete(Unit)
                release.await(10, java.util.concurrent.TimeUnit.SECONDS)
            }
        }
        try {
            core.openProfile(entry.serverId)
            kotlinx.coroutines.withTimeout(10_000) { entered.await() }
            core.back(Screen.Profile(entry.serverId))
            core.openStatusSheet(entry.serverId)
            assertTrue(entry.status.state.value.open)
        } finally {
            release.countDown()
        }
        val until = System.nanoTime() + 300_000_000
        while (System.nanoTime() < until) {
            assertTrue("the sheet opened since was closed by a late pass", entry.status.state.value.open)
            Thread.sleep(10)
        }
        entry.status.deciding = null
    }

    @Test
    fun aChosenTimeIsJudgedOnTheWallClock() = runBlocking<Unit> {
        val (_, entry) = sheetOpen()
        val m = entry.status
        // A minute ago on the wall clock (far ahead of the monotonic one): refused, nothing sent.
        m.pickClear(ClearPick.At(wall - 60_000))
        m.setStatus(PresenceStatus.AWAY)
        val s = m.state.await("refused") { it.said != null }
        assertEquals("later.custom_past", s.said!!.text.key)
        assertTrue("sent", sent.isEmpty())
        // In an hour: sent with that time.
        m.pickClear(ClearPick.At(wall + 3_600_000))
        m.setStatus(PresenceStatus.AWAY)
        waitUntil("sent") { sent.size == 1 }
        assertEquals(PresenceStatus.AWAY to StatusClear.At(wall + 3_600_000), sent.single())
    }

    @Test
    fun writesWaitForTheConnectionAndWhatWasTypedStays() = runBlocking<Unit> {
        val (_, entry) = sheetOpen()
        val m = entry.status
        link = false
        bumpRevision(entry)
        m.state.await("not connected") { !it.connected }
        assertFalse(m.takesATap())
        // Typing stays possible; nothing is sent.
        assertTrue(m.type("on a walk"))
        m.setStatus(PresenceStatus.BUSY)
        noSendFor(300)
        link = true
        bumpRevision(entry)
        m.state.await("connected") { it.connected }
        assertEquals("on a walk", m.state.value.typed)
        m.setStatus(PresenceStatus.BUSY)
        waitUntil("sent") { sent.size == 1 }
    }

    @Test
    fun anAccountWithoutASessionIsNotConnected() = runBlocking<Unit> {
        // The real rule (signed in and online): the stub's account never signs in.
        val s = RestStub().also { stubs += it }
        val r = Rustket.withMemorySecrets(HostLibrary.tempDirs()).also { rustkets += it }
        val core = AppCore(r, debug = false, clock = { System.nanoTime() / 1_000_000 }, log = {}, statusCalls = { _: Account -> calls })
        core.launch()
        // As an activity's start: the core starts suspended (a process may be started for a push).
        core.toForeground()
        core.lifecycle.state.await("started") { it == StartState.Started }
        core.probe(s.url).use { core.addServer(it) }
        val entry = core.accounts.value.single()
        entry.status.state.await("not connected") { !it.connected }
        entry.profile.state.await("not connected") { !it.connected }
    }

    private fun noSendFor(ms: Long) {
        val until = System.nanoTime() + ms * 1_000_000
        while (System.nanoTime() < until) {
            assertTrue("sent", sent.isEmpty())
            Thread.sleep(10)
        }
    }
}

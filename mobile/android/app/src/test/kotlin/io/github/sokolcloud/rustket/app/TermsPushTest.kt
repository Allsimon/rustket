package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.HostLibrary
import io.github.sokolcloud.rustket.RestStub
import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.ffi.AccountPhase
import io.github.sokolcloud.rustket.ffi.HostDirs
import io.github.sokolcloud.rustket.ffi.HostSecretStore
import io.github.sokolcloud.rustket.ffi.Rustket
import io.github.sokolcloud.rustket.waitUntil
import java.io.File
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

/**
 * Push and the terms: no Firebase call (a token, a delete) and no notification-permission ask
 * before the acceptance; afterwards, and for a person who accepted before, as always.
 */
class TermsPushTest {
    private val stubs = CopyOnWriteArrayList<RestStub>()
    private val rustkets = CopyOnWriteArrayList<Rustket>()
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)

    private class MapStore : HostSecretStore {
        val entries = ConcurrentHashMap<String, ByteArray>()

        private fun key(service: String, account: String) = "$service\u0000$account"

        override fun get(service: String, account: String): ByteArray? = entries[key(service, account)]

        override fun set(service: String, account: String, value: ByteArray) {
            entries[key(service, account)] = value
        }

        override fun delete(service: String, account: String): Boolean = entries.remove(key(service, account)) != null
    }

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
    }

    private fun core(r: Rustket, platform: FakePush, calls: FakePushCalls) =
        AppCore(r, debug = false, clock = { System.nanoTime() / 1_000_000 }, log = {}, push = platform, pushCalls = calls)

    private suspend fun launched(core: AppCore): AppCore {
        core.launch()
        core.toForeground()
        core.lifecycle.state.await("started") { it == StartState.Started }
        return core
    }

    /** Every call the token flow made at Firebase and at the facade. */
    private fun tokenCalls(platform: FakePush, calls: FakePushCalls) =
        listOf(platform.fakeMessaging.tokens.get(), platform.fakeMessaging.deleteTries.get(), calls.given.size, calls.clears.get())

    @Test
    fun noFirebaseCallBeforeTheAcceptanceThenOne() = runBlocking<Unit> {
        val platform = FakePush()
        val calls = FakePushCalls()
        val r = Rustket.withMemorySecrets(HostLibrary.tempDirs(acceptTerms = false)).also { rustkets += it }
        val core = launched(core(r, platform, calls))
        assertTrue(core.terms.value.pending)
        // A return to the foreground checks the token again.
        core.toBackground()
        core.toForeground()
        // A window in which nothing may happen (the token flow answers well within it).
        Thread.sleep(500)
        assertEquals(listOf(0, 0, 0, 0), tokenCalls(platform, calls))

        core.acceptTerms()
        waitUntil("the token given") { calls.given.size == 1 }
        assertEquals(1, platform.fakeMessaging.tokens.get())
        assertEquals(MARKER_TOKEN, calls.given.single())
    }

    @Test
    fun acceptedBeforeTheTokenIsAskedForAsAlways() = runBlocking<Unit> {
        val platform = FakePush()
        val calls = FakePushCalls()
        val r = Rustket.withMemorySecrets(HostLibrary.tempDirs()).also { rustkets += it }
        val core = launched(core(r, platform, calls))
        assertFalse(core.terms.value.pending)
        waitUntil("the token given at the start") { calls.given.size == 1 }
        assertEquals(1, platform.fakeMessaging.tokens.get())
    }

    /**
     * A person signed in under earlier terms: the account comes back suspended (it counts as
     * signed in, which asks for the permission), but the ask waits for "I agree".
     */
    @Test
    fun theAskAfterASignInWaitsForTheAcceptance() = runBlocking<Unit> {
        val s = RestStub().apply {
            route("POST", "/api/v1/login", RestStub.Reply.fixture(200, "login_success.json"))
            route("POST", "/api/v1/logout", RestStub.Reply.json(200, """{"status":"success","data":{}}"""))
        }.also { stubs += it }
        val dirs: HostDirs = HostLibrary.tempDirs()
        val store = MapStore()
        val first = Rustket.withHostSecrets(dirs, store).also { rustkets += it }
        // This platform may not ask: the sign-in spends nothing.
        val before = launched(core(first, FakePush(), FakePushCalls()))
        before.probe(s.url).use { before.addServer(it) }
        val entry = before.accounts.value.single()
        entry.timed.await("options") { it.snapshot.phase is AccountPhase.SignedOut && it.snapshot.login?.options != null }
        before.loginPassword(entry.serverId, "alice", "alicepass")
        entry.timed.await("signed in") { it.snapshot.phase == AccountPhase.SignedIn }
        entry.inFlight.await("idle") { it == 0 }
        first.suspend()
        first.close()
        rustkets -= first

        // The stored acceptance is older than the build's terms.
        val config = File(dirs.configDir, "config.toml")
        val text = config.readText()
        assertTrue(text, Regex("""(?m)^accepted_terms = \d+$""").containsMatchIn(text))
        config.writeText(text.replace(Regex("""(?m)^accepted_terms = \d+$"""), "accepted_terms = 0"))

        val platform = FakePush().apply { mayAskNow = true }
        val second = Rustket.withHostSecrets(dirs, store).also { rustkets += it }
        val core = core(second, platform, FakePushCalls())
        val asks = AtomicInteger()
        scope.launch { core.permissionAsks.collect { asks.incrementAndGet() } }
        launched(core)
        assertTrue(core.terms.value.pending)
        core.accounts.value.single().timed.await("restored, suspended") { it.snapshot.phase == AccountPhase.Suspended }
        // A window in which nothing may happen.
        Thread.sleep(500)
        assertEquals(0, asks.get())

        core.acceptTerms()
        waitUntil("asked after the acceptance") { asks.get() == 1 }
        Thread.sleep(300)
        assertEquals(1, asks.get())
    }
}

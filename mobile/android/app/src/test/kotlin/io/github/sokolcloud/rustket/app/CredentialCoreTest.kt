package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.HostLibrary
import io.github.sokolcloud.rustket.RestStub
import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.ffi.Account
import io.github.sokolcloud.rustket.ffi.CredentialFactor
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.FileToSend
import io.github.sokolcloud.rustket.ffi.OwnProfile
import io.github.sokolcloud.rustket.ffi.PasswordCheck
import io.github.sokolcloud.rustket.ffi.PasswordPolicy
import io.github.sokolcloud.rustket.ffi.ProfileCheck
import io.github.sokolcloud.rustket.ffi.ProfileEdits
import io.github.sokolcloud.rustket.ffi.Rustket
import io.github.sokolcloud.rustket.waitUntil
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

/**
 * [AppCore]'s wiring of the credentials sheet over a real `Rustket` (the facade's calls answered
 * by fakes): the sheet opens only over its profile screen, goes with it (what was typed too)
 * while a change under way goes on and is said as a snackbar, and nothing of it reaches the saved
 * navigation state or a core made anew.
 */
class CredentialCoreTest {
    private val stubs = CopyOnWriteArrayList<RestStub>()
    private val rustkets = CopyOnWriteArrayList<Rustket>()
    private val logs = CopyOnWriteArrayList<String>()
    private val sent = AtomicInteger()
    @Volatile private var current: OwnProfile = credProfile(CredentialFactor.PASSWORD)
    @Volatile private var gate: CompletableDeferred<Unit>? = null

    private val profileCalls = object : ProfileCalls {
        override suspend fun profile(): OwnProfile = current

        override fun check(edits: ProfileEdits) = ProfileCheck(null, null, null, false)

        override suspend fun save(edits: ProfileEdits): OwnProfile = current

        override suspend fun setAvatar(file: FileToSend) = Unit

        override suspend fun resetAvatar() = Unit
    }

    private val credentialCalls = object : CredentialCalls {
        override suspend fun profile(): OwnProfile = current

        override suspend fun passwordPolicy() = PasswordPolicy(emptyList())

        override fun checkPassword(new: String, confirm: String) = PasswordCheck(true, emptyList(), new != confirm, new.isEmpty(), false)

        override suspend fun requestProfileCode() = Unit

        override suspend fun changePassword(newPassword: String, factor: CredentialFactor, proof: String?): OwnProfile {
            sent.incrementAndGet()
            gate?.await()
            throw FfiException.Timeout()
        }

        override suspend fun changeEmail(address: String, factor: CredentialFactor, proof: String?): OwnProfile {
            sent.incrementAndGet()
            return current
        }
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

    private fun core(): AppCore {
        val r = Rustket.withMemorySecrets(HostLibrary.tempDirs()).also { rustkets += it }
        return AppCore(
            r,
            debug = false,
            clock = { System.nanoTime() / 1_000_000 },
            log = { logs += it },
            profileCalls = { _: Account -> profileCalls },
            credentialCalls = { _: Account -> credentialCalls },
        )
    }

    /** A started core with one account and its account screen open. */
    private suspend fun started(core: AppCore = core()): Pair<AppCore, AccountEntry> {
        val s = RestStub().also { stubs += it }
        core.launch()
        core.lifecycle.state.await("started") { it == StartState.Started }
        core.probe(s.url).use { core.addServer(it) }
        val entry = core.accounts.value.single()
        core.openAccountScreen(entry.serverId)
        return core to entry
    }

    private suspend fun profileOpen(core: AppCore, entry: AccountEntry) {
        core.openProfile(entry.serverId)
        // The navigation's collector closes the profile's model for a navigation state without
        // the screen; one it handles late (an earlier state) can close the model just opened. The
        // screen's call is repeated until the model is open and read (reported with this test).
        waitUntil("profile read") {
            core.showProfile(entry.serverId)
            entry.profile.state.value.let { it.open && it.profile != null }
        }
    }

    @Test
    fun theSheetOpensOverItsProfileScreenAndGoesWithIt() = runBlocking<Unit> {
        val (core, entry) = started()
        // Not without its screen.
        core.openCredentials(entry.serverId, CredentialKind.PASSWORD)
        assertNull(entry.credentials.state.value.kind)
        profileOpen(core, entry)
        core.openCredentials(entry.serverId, CredentialKind.PASSWORD)
        entry.credentials.state.await("open") { it.kind == CredentialKind.PASSWORD && it.profile != null && !it.policyReading }
        entry.credentials.type(CredentialField.NEW_PASSWORD, "Secret-123")
        entry.credentials.type(CredentialField.CONFIRM, "Secret-123")
        entry.credentials.type(CredentialField.PROOF, "Current-pw")
        val g = CompletableDeferred<Unit>().also { gate = it }
        entry.credentials.submit()
        waitUntil("sent") { sent.get() == 1 }
        // Leaving the profile screen closes the sheet and drops what was typed; the change goes on.
        core.back(Screen.Profile(entry.serverId))
        val closed = entry.credentials.state.await("closed") { it.kind == null }
        assertTrue("the form stayed", closed.form == CredentialForm())
        g.complete(Unit)
        val said = core.messages.await("said") { list -> list.any { it.text.key == "mobile.profile.password_maybe" } }
        assertEquals(1, said.count { it.text.key == "mobile.profile.password_maybe" })
        assertEquals(1, sent.get())
        // The sheet's own close. The profile's model is closed by the same navigation change, just
        // after the sheet: wait for it, or that close could land after the screen opens again.
        entry.profile.state.await("profile closed") { !it.open }
        profileOpen(core, entry)
        entry.profile.state.await("slot free") { it.busy == null }
        core.openCredentials(entry.serverId, CredentialKind.EMAIL)
        entry.credentials.state.await("open") { it.kind == CredentialKind.EMAIL }
        core.closeCredentials(entry.serverId)
        entry.credentials.state.await("closed") { it.kind == null }
    }

    @Test
    fun nothingOfTheSheetIsSavedOrComesBackInANewCore() = runBlocking<Unit> {
        val (core, entry) = started()
        profileOpen(core, entry)
        core.openCredentials(entry.serverId, CredentialKind.PASSWORD)
        entry.credentials.state.await("open") { it.kind != null && it.profile != null }
        val marks = listOf("NEWPW-MARK", "CONFIRM-MARK", "PROOF-MARK")
        entry.credentials.type(CredentialField.NEW_PASSWORD, marks[0])
        entry.credentials.type(CredentialField.CONFIRM, marks[1])
        entry.credentials.type(CredentialField.PROOF, marks[2])
        // What the activity writes into its saved state comes from here.
        val saved = core.savedNav()
        for (m in marks) assertFalse("a secret in the saved state", saved.toString().contains(m))
        assertEquals(entry.serverId, saved.profile)
        // After a process death: a new core, the navigation restored, the sheet closed and empty.
        val (again, restoredEntry) = started()
        again.restoreNav(saved)
        val s = restoredEntry.credentials.state.value
        assertNull(s.kind)
        assertTrue("the form came back", s.form == CredentialForm())
        for (l in logs) for (m in marks) assertFalse("a secret in a log line", l.contains(m))
    }
}

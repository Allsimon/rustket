package io.github.sokolcloud.rustket

import android.app.Activity
import android.content.Intent
import android.content.res.Configuration
import android.view.accessibility.AccessibilityNodeInfo
import androidx.core.view.WindowCompat
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import androidx.test.runner.lifecycle.ActivityLifecycleMonitorRegistry
import androidx.test.runner.lifecycle.Stage
import io.github.sokolcloud.rustket.app.AccountEntry
import io.github.sokolcloud.rustket.app.Screen
import io.github.sokolcloud.rustket.app.StartState
import io.github.sokolcloud.rustket.ffi.AccountPhase
import io.github.sokolcloud.rustket.ffi.AppLanguage
import io.github.sokolcloud.rustket.ffi.ThemeMode
import java.util.Locale
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assume.assumeTrue
import org.junit.Test
import org.junit.runner.RunWith

/**
 * The app's settings screen on a device against the dev server: Dark, then Russian; the activity
 * is made again in Russian and dark, and the room list's top bar speaks Russian. Needs
 * `-e rustket.liveServer <url>` (the dev server, `http://10.0.2.2:3000` from the emulator) and
 * the dev user `alice`; without it the test is skipped and contacts nothing. The settings are
 * put back as they were; an account the test added or signed in is signed out (`logout(false)`)
 * and removed or left signed out again.
 */
@RunWith(AndroidJUnit4::class)
class AppSettingsLiveTest {
    private val instrumentation = InstrumentationRegistry.getInstrumentation()
    private val app = instrumentation.targetContext.applicationContext as RustketApp

    private fun resumedMain(): Activity? {
        var found: Activity? = null
        instrumentation.runOnMainSync {
            found = ActivityLifecycleMonitorRegistry.getInstance()
                .getActivitiesInStage(Stage.RESUMED)
                .firstOrNull { it is MainActivity }
        }
        return found
    }

    private fun waitFor(what: String, timeoutMs: Long = 20_000, condition: () -> Boolean) {
        val deadline = System.nanoTime() + timeoutMs * 1_000_000
        while (!condition()) {
            check(System.nanoTime() < deadline) { "timed out waiting for $what" }
            Thread.sleep(50)
        }
    }

    /** Whether a node of the active window says [text] (as its text or its description). */
    private fun onScreen(text: String): Boolean {
        fun find(node: AccessibilityNodeInfo?): Boolean {
            if (node == null) return false
            if (node.text?.toString() == text || node.contentDescription?.toString() == text) return true
            return (0 until node.childCount).any { find(node.getChild(it)) }
        }
        return find(instrumentation.uiAutomation.rootInActiveWindow)
    }

    private fun inRussian(id: Int): String {
        val ru = Configuration(app.resources.configuration).apply { setLocale(Locale.forLanguageTag("ru")) }
        return app.createConfigurationContext(ru).getString(id)
    }

    @Test
    fun darkAndRussianFromTheSettingsScreen() = runBlocking<Unit> {
        val url = InstrumentationRegistry.getArguments().getString("rustket.liveServer")
        assumeTrue("instrumentation argument rustket.liveServer is not set", !url.isNullOrBlank())
        // The dev server is plain HTTP.
        app.rustket.setAllowCleartext(true)
        val core = app.core
        withTimeout(20_000) { core.lifecycle.state.first { it == StartState.Started } }
        // Pending terms keep the core suspended: no sign-in, no session.
        app.acceptTermsForTest()
        val before = core.appSettings.value
        // The activity first: the core starts suspended (a process may be started for a push),
        // and only an activity's start lets an account sign in or its session start.
        var activity = instrumentation.startActivitySync(Intent(app, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
        val known = core.accounts.value.map { it.serverId }.toSet()
        val existing: String?
        val id: String
        val entry: AccountEntry
        val signedIn: Boolean
        try {
            existing = core.probe(url!!).use { candidate ->
                candidate.info().existingServerId ?: run {
                    core.addServer(candidate)
                    null
                }
            }
            id = existing ?: core.accounts.value.map { it.serverId }.first { it !in known }
            entry = checkNotNull(core.entry(id))
            withTimeout(20_000) {
                entry.timed.first { it.snapshot.phase !is AccountPhase.Restoring && it.snapshot.phase != AccountPhase.Suspended }
            }
            signedIn = entry.timed.value.snapshot.phase == AccountPhase.SignedIn
            if (!signedIn) {
                core.loginPassword(id, "alice", "alicepass")
                withTimeout(20_000) { entry.timed.first { it.snapshot.phase == AccountPhase.SignedIn } }
            }
        } catch (e: Throwable) {
            val first = activity
            instrumentation.runOnMainSync { first.finish() }
            throw e
        }
        try {
            core.select(id)
            core.openAccountScreen(id)
            core.openAppSettings(id)
            waitFor("the settings screen") { core.nav.value.appSettings == id }

            val first = activity
            fun lightIcons(): Boolean {
                var light = true
                instrumentation.runOnMainSync {
                    light = WindowCompat.getInsetsController(first.window, first.window.decorView).isAppearanceLightStatusBars
                }
                return light
            }
            // Light first, so that the dark check below cannot pass on an emulator that is already dark.
            core.setThemeMode(ThemeMode.LIGHT)
            waitFor("dark icons on the light app's status bar") { lightIcons() }
            core.setThemeMode(ThemeMode.DARK)
            waitFor("light icons on the dark app's status bar") { !lightIcons() }

            core.setLanguage(AppLanguage.RUSSIAN)
            waitFor("the activity made again") { resumedMain()?.takeIf { it !== first } != null }
            activity = checkNotNull(resumedMain())
            assertEquals("ru", activity.resources.configuration.locales[0].language)
            assertEquals(inRussian(R.string.settings_title), activity.getString(R.string.settings_title))
            // Still dark, still on the settings screen.
            val remade = activity
            var light = true
            instrumentation.runOnMainSync {
                light = WindowCompat.getInsetsController(remade.window, remade.window.decorView).isAppearanceLightStatusBars
            }
            assertFalse("the remade activity is not dark", light)
            assertEquals(id, core.nav.value.appSettings)

            // Back to the room list: its top bar in Russian.
            core.back(Screen.AppSettings(id))
            core.back(Screen.Account(id))
            val search = inRussian(R.string.sidebar_search)
            assertNotEquals("no Russian text to look for", app.createConfigurationContext(
                Configuration(app.resources.configuration).apply { setLocale(Locale.ENGLISH) },
            ).getString(R.string.sidebar_search), search)
            waitFor("the room list's search in Russian") { onScreen(search) }
        } finally {
            core.setAppSettings(before)
            waitFor("the settings put back") { app.rustket.appSettings() == before }
            if (before.language != AppLanguage.RUSSIAN) waitFor("the activity made again in its language") { resumedMain()?.takeIf { it !== activity } != null }
            resumedMain()?.let { last -> instrumentation.runOnMainSync { last.finish() } }
            if (!signedIn) core.logout(id)
            if (existing == null) {
                waitFor("signed out") { entry.timed.value.snapshot.phase is AccountPhase.SignedOut }
                core.removeServer(id)
            }
        }
    }
}

package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.AppLanguage
import io.github.sokolcloud.rustket.ffi.AppSettings
import io.github.sokolcloud.rustket.ffi.ClockMode
import io.github.sokolcloud.rustket.ffi.ThemeMode
import io.github.sokolcloud.rustket.waitUntil
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** The app's theme, language and clock: the rules, and the model that shows and writes them. */
class AppSettingsTest {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val defaults = AppSettings(ThemeMode.SYSTEM, AppLanguage.SYSTEM, ClockMode.DEVICE, true)
    private val written = CopyOnWriteArrayList<AppSettings>()

    @After
    fun stop() = scope.cancel()

    private fun model(started: suspend () -> Unit = {}, write: (AppSettings) -> Unit = { written += it }) =
        AppSettingsModel(defaults, scope, started, write)

    @Test
    fun eachModeAgainstADarkAndALightSystem() {
        assertTrue(ThemeRules.dark(ThemeMode.SYSTEM, systemIsDark = true))
        assertFalse(ThemeRules.dark(ThemeMode.SYSTEM, systemIsDark = false))
        assertFalse(ThemeRules.dark(ThemeMode.LIGHT, systemIsDark = true))
        assertFalse(ThemeRules.dark(ThemeMode.LIGHT, systemIsDark = false))
        assertTrue(ThemeRules.dark(ThemeMode.DARK, systemIsDark = true))
        assertTrue(ThemeRules.dark(ThemeMode.DARK, systemIsDark = false))
        assertEquals(
            listOf("settings.theme_system", "settings.theme_light", "settings.theme_dark"),
            ThemeMode.entries.map { ThemeRules.modeText(it).key },
        )
    }

    @Test
    fun systemPutsNoLanguageOverTheSystemsAndEachLanguageHasItsTag() {
        assertNull(LanguageRules.tag(AppLanguage.SYSTEM))
        assertEquals("en", LanguageRules.tag(AppLanguage.ENGLISH))
        assertEquals("ru", LanguageRules.tag(AppLanguage.RUSSIAN))
        assertEquals("es", LanguageRules.tag(AppLanguage.SPANISH))
        assertEquals("th", LanguageRules.tag(AppLanguage.THAI))
        assertEquals("zh", LanguageRules.tag(AppLanguage.CHINESE))
        // "System", else the language's own name.
        assertEquals("settings.language_system", LanguageRules.nameText(AppLanguage.SYSTEM).key)
        for (language in AppLanguage.entries - AppLanguage.SYSTEM) {
            assertEquals("mobile.app_settings.language_${LanguageRules.tag(language)}", LanguageRules.nameText(language).key)
        }
    }

    @Test
    fun theDeviceClockFollowsTheSystemAndTheOthersIgnoreIt() {
        assertTrue(ClockRules.is24(ClockMode.DEVICE, deviceIs24 = true))
        assertFalse(ClockRules.is24(ClockMode.DEVICE, deviceIs24 = false))
        assertTrue(ClockRules.is24(ClockMode.H24, deviceIs24 = false))
        assertTrue(ClockRules.is24(ClockMode.H24, deviceIs24 = true))
        assertFalse(ClockRules.is24(ClockMode.H12, deviceIs24 = true))
        assertFalse(ClockRules.is24(ClockMode.H12, deviceIs24 = false))
        assertEquals("Hm", ClockRules.hours(true))
        assertEquals("hm", ClockRules.hours(false))
        assertEquals(
            listOf("mobile.app_settings.clock_device", "account.opt_clock_24", "account.opt_clock_12"),
            ClockMode.entries.map { ClockRules.modeText(it).key },
        )
    }

    @Test
    fun aChangeShowsAtOnceAndIsWrittenOnce() {
        val m = model()
        m.setTheme(ThemeMode.DARK)
        val dark = defaults.copy(theme = ThemeMode.DARK)
        assertEquals(dark, m.settings.value)
        waitUntil("the change written") { written.isNotEmpty() }
        m.setClock(ClockMode.H12)
        val both = dark.copy(clock = ClockMode.H12)
        assertEquals(both, m.settings.value)
        waitUntil("the second change written") { written.size >= 2 }
        m.setLanguage(AppLanguage.THAI)
        val thai = both.copy(language = AppLanguage.THAI)
        assertEquals(thai, m.settings.value)
        // In order, each once: a second write of one would come before the next.
        waitUntil("the third change written") { written.size >= 3 }
        assertEquals(listOf(dark, both, thai), written.toList())
    }

    @Test
    fun aChangeToWhatIsShownWritesNothing() {
        val m = model()
        m.setTheme(ThemeMode.SYSTEM)
        m.setLanguage(AppLanguage.SYSTEM)
        m.setClock(ClockMode.DEVICE)
        m.update { it.copy() }
        assertEquals(defaults, m.settings.value)
        // A window in which nothing may be written.
        Thread.sleep(100)
        assertTrue("a change to what is shown was written", written.isEmpty())
        m.setLanguage(AppLanguage.RUSSIAN)
        waitUntil("the change written") { written.isNotEmpty() }
        m.setLanguage(AppLanguage.RUSSIAN)
        m.setTheme(ThemeMode.LIGHT)
        waitUntil("the second change written") { written.size >= 2 }
        val russian = defaults.copy(language = AppLanguage.RUSSIAN)
        assertEquals(listOf(russian, russian.copy(theme = ThemeMode.LIGHT)), written.toList())
    }

    @Test
    fun aChangeBeforeTheCoreStartedReachesItOnceItHas() {
        val start = CompletableDeferred<Unit>()
        val m = model(started = { start.await() })
        m.setLanguage(AppLanguage.RUSSIAN)
        m.setClock(ClockMode.H24)
        val shown = defaults.copy(language = AppLanguage.RUSSIAN, clock = ClockMode.H24)
        assertEquals(shown, m.settings.value)
        // A window in which nothing may be written: the core would ignore it.
        Thread.sleep(100)
        assertTrue("written before the start", written.isEmpty())
        start.complete(Unit)
        waitUntil("the change written after the start") { written.isNotEmpty() }
        // One more change: the waiting ones were written once, as the last shown.
        m.setTheme(ThemeMode.DARK)
        waitUntil("the next change written") { written.size >= 2 }
        assertEquals(listOf(shown, shown.copy(theme = ThemeMode.DARK)), written.toList())
    }

    @Test
    fun changesWhileAWriteRunsWriteTheLast() {
        val calls = CopyOnWriteArrayList<AppSettings>()
        val release = CountDownLatch(1)
        val m = model(write = { s ->
            calls += s
            if (calls.size == 1) release.await(10, TimeUnit.SECONDS)
            written += s
        })
        m.setTheme(ThemeMode.DARK)
        waitUntil("the first write under way") { calls.size == 1 }
        m.setTheme(ThemeMode.LIGHT)
        m.setClock(ClockMode.H12)
        m.setLanguage(AppLanguage.SPANISH)
        val last = AppSettings(ThemeMode.LIGHT, AppLanguage.SPANISH, ClockMode.H12, true)
        assertEquals(last, m.settings.value)
        release.countDown()
        waitUntil("the last change written") { written.size >= 2 }
        assertEquals(listOf(defaults.copy(theme = ThemeMode.DARK), last), written.toList())
    }
}

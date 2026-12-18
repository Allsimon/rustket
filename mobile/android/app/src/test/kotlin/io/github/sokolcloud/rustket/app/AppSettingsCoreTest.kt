package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.HostLibrary
import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.ffi.AppLanguage
import io.github.sokolcloud.rustket.ffi.AppSettings
import io.github.sokolcloud.rustket.ffi.ClockMode
import io.github.sokolcloud.rustket.ffi.Rustket
import io.github.sokolcloud.rustket.ffi.ThemeMode
import io.github.sokolcloud.rustket.waitUntil
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Before
import org.junit.Test

/**
 * [AppCore]'s app settings over a real `Rustket`: read before the start, a change made before
 * the start reaches the core once it has, and the next start (a new process) begins with them.
 */
class AppSettingsCoreTest {
    private val made = mutableListOf<Rustket>()

    @Before
    fun assume() = HostLibrary.assume()

    @After
    fun stop() = made.forEach { it.close() }

    private fun rustket(dirs: io.github.sokolcloud.rustket.ffi.HostDirs) = Rustket.withMemorySecrets(dirs).also { made += it }

    private fun core(r: Rustket) = AppCore(r, debug = false, clock = { System.nanoTime() / 1_000_000 }, log = {})

    @Test
    fun aChangeBeforeTheStartIsKeptForTheNextStart() = runBlocking<Unit> {
        val dirs = HostLibrary.tempDirs()
        val r = rustket(dirs)
        val core = core(r)
        // Before the start: the defaults (no config file yet), shown at once.
        assertEquals(AppSettings(ThemeMode.SYSTEM, AppLanguage.SYSTEM, ClockMode.DEVICE, true), core.appSettings.value)
        core.setThemeMode(ThemeMode.DARK)
        core.setLanguage(AppLanguage.RUSSIAN)
        core.setClock(ClockMode.H12)
        val chosen = AppSettings(ThemeMode.DARK, AppLanguage.RUSSIAN, ClockMode.H12, true)
        assertEquals(chosen, core.appSettings.value)
        core.launch()
        // As an activity's start: the core starts suspended (a process may be started for a push).
        core.toForeground()
        core.lifecycle.state.await("started") { it == StartState.Started }
        waitUntil("the core has the change") { r.appSettings() == chosen }
        r.suspend()

        // The next process: its first frame already has them, before its start.
        val next = rustket(dirs)
        assertEquals(chosen, core(next).appSettings.value)
    }

    @Test
    fun aChangeAfterTheStartReachesTheCore() = runBlocking<Unit> {
        val r = rustket(HostLibrary.tempDirs())
        val core = core(r)
        core.launch()
        // As an activity's start: the core starts suspended (a process may be started for a push).
        core.toForeground()
        core.lifecycle.state.await("started") { it == StartState.Started }
        core.setClock(ClockMode.H24)
        waitUntil("the core has the clock") { r.appSettings().clock == ClockMode.H24 }
        core.setAppSettings(AppSettings(ThemeMode.LIGHT, AppLanguage.CHINESE, ClockMode.DEVICE, true))
        waitUntil("the core has the rest") { r.appSettings() == AppSettings(ThemeMode.LIGHT, AppLanguage.CHINESE, ClockMode.DEVICE, true) }
    }
}

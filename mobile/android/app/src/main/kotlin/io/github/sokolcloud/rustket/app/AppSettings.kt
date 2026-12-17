package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.AppLanguage
import io.github.sokolcloud.rustket.ffi.AppSettings
import io.github.sokolcloud.rustket.ffi.ClockMode
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.ThemeMode
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch

/** Light or dark: the user's mode ([ThemeMode], `ui.theme`) against the system's. */
object ThemeRules {
    fun dark(mode: ThemeMode, systemIsDark: Boolean): Boolean = when (mode) {
        ThemeMode.SYSTEM -> systemIsDark
        ThemeMode.LIGHT -> false
        ThemeMode.DARK -> true
    }

    fun modeText(mode: ThemeMode): LocalizedText = text(
        when (mode) {
            ThemeMode.SYSTEM -> "settings.theme_system"
            ThemeMode.LIGHT -> "settings.theme_light"
            ThemeMode.DARK -> "settings.theme_dark"
        },
    )
}

/** The app's language ([AppLanguage], `ui.language`): the locale the activity is made with. */
object LanguageRules {
    /** The language tag to put over the system's, null for [AppLanguage.SYSTEM] (no override). */
    fun tag(language: AppLanguage): String? = when (language) {
        AppLanguage.SYSTEM -> null
        AppLanguage.ENGLISH -> "en"
        AppLanguage.RUSSIAN -> "ru"
        AppLanguage.SPANISH -> "es"
        AppLanguage.THAI -> "th"
        AppLanguage.CHINESE -> "zh"
    }

    /** "System", else the language's own name (the same in every locale). */
    fun nameText(language: AppLanguage): LocalizedText = text(
        when (language) {
            AppLanguage.SYSTEM -> "settings.language_system"
            AppLanguage.ENGLISH -> "mobile.app_settings.language_en"
            AppLanguage.RUSSIAN -> "mobile.app_settings.language_ru"
            AppLanguage.SPANISH -> "mobile.app_settings.language_es"
            AppLanguage.THAI -> "mobile.app_settings.language_th"
            AppLanguage.CHINESE -> "mobile.app_settings.language_zh"
        },
    )
}

/** 12 or 24 hours: the user's choice ([ClockMode]) against the device's switch. */
object ClockRules {
    fun is24(mode: ClockMode, deviceIs24: Boolean): Boolean = when (mode) {
        ClockMode.DEVICE -> deviceIs24
        ClockMode.H24 -> true
        ClockMode.H12 -> false
    }

    /** The hours and minutes of an ICU skeleton. */
    fun hours(is24: Boolean): String = if (is24) "Hm" else "hm"

    fun modeText(mode: ClockMode): LocalizedText = text(
        when (mode) {
            ClockMode.DEVICE -> "mobile.app_settings.clock_device"
            ClockMode.H24 -> "account.opt_clock_24"
            ClockMode.H12 -> "account.opt_clock_12"
        },
    )
}

/**
 * The app's settings ([AppSettings]: theme, language, clock), kept only in the core's config.
 * [initial] is what `app_settings()` read at application start (before `start` answered), so
 * that the first frame has them. A change shows at once ([settings]) and is written with
 * [write] (`set_app_settings`) on [scope], in order, once [started] has returned: the core
 * ignores a write before its start, so a change made meanwhile waits for it. A burst of changes
 * while a write runs writes the last; a change to what is shown writes nothing.
 */
class AppSettingsModel(
    initial: AppSettings,
    scope: CoroutineScope,
    started: suspend () -> Unit,
    private val write: (AppSettings) -> Unit,
) {
    private val flow = MutableStateFlow(initial)
    private val writes = Channel<AppSettings>(Channel.CONFLATED)
    private val lock = Any()

    val settings: StateFlow<AppSettings> = flow.asStateFlow()

    init {
        scope.launch {
            started()
            for (s in writes) write(s)
        }
    }

    /** Shows and writes [change] of the settings shown; nothing when it changes nothing. */
    fun update(change: (AppSettings) -> AppSettings) {
        synchronized(lock) {
            val next = change(flow.value)
            if (next == flow.value) return
            flow.value = next
            writes.trySend(next)
        }
    }

    fun setTheme(mode: ThemeMode) = update { it.copy(theme = mode) }

    fun setLanguage(language: AppLanguage) = update { it.copy(language = language) }

    fun setClock(mode: ClockMode) = update { it.copy(clock = mode) }
}

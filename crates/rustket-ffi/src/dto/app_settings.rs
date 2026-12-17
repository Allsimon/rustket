//! The app's own settings (theme, language, clock, notifications), stored in
//! the shared config's `ui` table next to the desktop's
//! (`Rustket.app_settings`).

use rustket_core::config::{Language, Theme, UiPrefs};

/// The settings of the app itself, shared with the desktop's config file
/// where the desktop has the same setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct AppSettings {
    pub theme: ThemeMode,
    pub language: AppLanguage,
    pub clock: ClockMode,
    /// Whether the app shows notifications of new messages (push): the
    /// desktop's `ui.desktop_notifications`, on by default.
    pub notifications: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self::from(&UiPrefs::default())
    }
}

/// Light or dark look (`ui.theme`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ThemeMode {
    /// As the system is set.
    System,
    Light,
    Dark,
}

/// The language of the app's texts (`ui.language`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum AppLanguage {
    /// As the system is set; also any stored value that is not one of the
    /// others.
    System,
    English,
    Russian,
    Spanish,
    Thai,
    Chinese,
}

/// How times are shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ClockMode {
    /// As the device's 12/24-hour switch is set
    /// (`ui.clock_follows_device`, the default).
    Device,
    /// 24-hour (`ui.clock_24h` true).
    H24,
    /// 12-hour (`ui.clock_24h` false).
    H12,
}

impl From<&UiPrefs> for AppSettings {
    fn from(ui: &UiPrefs) -> Self {
        Self {
            theme: ui.theme.into(),
            language: AppLanguage::from(&ui.language),
            clock: ClockMode::of(ui),
            notifications: ui.desktop_notifications,
        }
    }
}

impl AppSettings {
    /// Writes into `ui` only the settings that differ from what `ui` reads
    /// as, so that a stored language this version does not know stays while
    /// the language is not changed (a theme the core does not know it
    /// already reads, and saves, as `system`). Returns whether anything
    /// changed.
    pub(crate) fn apply(&self, ui: &mut UiPrefs) -> bool {
        let now = Self::from(&*ui);
        if now.theme != self.theme {
            ui.theme = self.theme.into();
        }
        if now.language != self.language {
            ui.language = self.language.into();
        }
        if now.clock != self.clock {
            match self.clock {
                // `clock_24h` stays as it is.
                ClockMode::Device => ui.clock_follows_device = true,
                ClockMode::H24 | ClockMode::H12 => {
                    ui.clock_follows_device = false;
                    ui.clock_24h = self.clock == ClockMode::H24;
                }
            }
        }
        if now.notifications != self.notifications {
            ui.desktop_notifications = self.notifications;
        }
        now != *self
    }
}

impl From<Theme> for ThemeMode {
    fn from(t: Theme) -> Self {
        match t {
            Theme::System => Self::System,
            Theme::Light => Self::Light,
            Theme::Dark => Self::Dark,
        }
    }
}

impl From<ThemeMode> for Theme {
    fn from(t: ThemeMode) -> Self {
        match t {
            ThemeMode::System => Self::System,
            ThemeMode::Light => Self::Light,
            ThemeMode::Dark => Self::Dark,
        }
    }
}

impl AppLanguage {
    /// The code the desktop stores (`crates/rustket/src/i18n.rs`, `BUNDLED`).
    fn code(self) -> &'static str {
        match self {
            Self::System => Language::SYSTEM,
            Self::English => "en",
            Self::Russian => "ru",
            Self::Spanish => "es",
            Self::Thai => "th",
            Self::Chinese => "zh",
        }
    }
}

impl From<&Language> for AppLanguage {
    fn from(l: &Language) -> Self {
        match l.as_str() {
            "en" => Self::English,
            "ru" => Self::Russian,
            "es" => Self::Spanish,
            "th" => Self::Thai,
            "zh" => Self::Chinese,
            _ => Self::System,
        }
    }
}

impl From<AppLanguage> for Language {
    fn from(l: AppLanguage) -> Self {
        Language::new(l.code()).unwrap_or_default()
    }
}

impl ClockMode {
    fn of(ui: &UiPrefs) -> Self {
        match (ui.clock_follows_device, ui.clock_24h) {
            (true, _) => Self::Device,
            (false, true) => Self::H24,
            (false, false) => Self::H12,
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn languages_round_trip_through_their_codes() {
        for l in [
            AppLanguage::System,
            AppLanguage::English,
            AppLanguage::Russian,
            AppLanguage::Spanish,
            AppLanguage::Thai,
            AppLanguage::Chinese,
        ] {
            let stored = Language::from(l);
            assert_eq!(stored.as_str(), l.code());
            assert_eq!(AppLanguage::from(&stored), l);
        }
    }

    #[test]
    fn a_change_of_one_setting_leaves_the_others_alone() {
        let mut ui = UiPrefs {
            language: Language::new("de").unwrap(),
            clock_24h: false,
            ..UiPrefs::default()
        };
        let mut s = AppSettings::from(&ui);
        assert_eq!(s.language, AppLanguage::System);
        assert_eq!(s.clock, ClockMode::Device);
        assert!(!s.apply(&mut ui));
        s.theme = ThemeMode::Dark;
        assert!(s.apply(&mut ui));
        assert_eq!(ui.theme, Theme::Dark);
        assert_eq!(ui.language.as_str(), "de");
        assert!(ui.clock_follows_device && !ui.clock_24h);
        assert!(ui.desktop_notifications);
    }

    #[test]
    fn notifications_are_the_desktop_notifications_setting() {
        let mut ui = UiPrefs::default();
        let mut s = AppSettings::from(&ui);
        assert!(s.notifications, "on by default");
        s.notifications = false;
        assert!(s.apply(&mut ui));
        assert!(!ui.desktop_notifications);
        let theme = ui.theme;
        assert_eq!(AppSettings::from(&ui), s);
        s.notifications = true;
        assert!(s.apply(&mut ui));
        assert!(ui.desktop_notifications);
        assert_eq!(ui.theme, theme);
    }
}

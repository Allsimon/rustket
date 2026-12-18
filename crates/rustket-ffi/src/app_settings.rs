//! `Rustket.app_settings` and `set_app_settings`: the app's theme, language,
//! clock and notifications, kept in the shared config (`dto::app_settings`).
//!
//! Before `start` has loaded the config, the read answers from one bounded
//! read of `<config_dir>/config.toml` with the core's parser, made once and
//! cached; after it the loaded config answers. The early read creates
//! nothing, writes nothing and fails into the defaults.

use std::io::Read;
use std::path::Path;
use std::sync::OnceLock;

use rustket_core::config::{AppConfig, CONFIG_FILE};

use crate::Rustket;
use crate::dto::app_settings::AppSettings;

/// Most bytes the early read takes; a longer file gives the defaults. The
/// core's loader has no bound; a config file is a few KiB.
pub(crate) const MAX_EARLY_READ: u64 = 4 * 1024 * 1024;

/// The settings read from the file before `start`, once per `Rustket`.
#[derive(Default)]
pub(crate) struct EarlySettings(OnceLock<AppSettings>);

impl EarlySettings {
    fn get(&self, config_dir: &str) -> AppSettings {
        *self.0.get_or_init(|| read_early(Path::new(config_dir)))
    }
}

/// The three settings of `dir/config.toml`, or the defaults when the file
/// is missing, not a plain file, longer than [`MAX_EARLY_READ`], not UTF-8
/// or not TOML. The parser's own warnings are not logged: they may quote the
/// file.
fn read_early(dir: &Path) -> AppSettings {
    let path = dir.join(CONFIG_FILE);
    let text = (|| {
        if !std::fs::metadata(&path).ok()?.is_file() {
            return None;
        }
        let mut bytes = Vec::new();
        std::fs::File::open(&path)
            .ok()?
            .take(MAX_EARLY_READ + 1)
            .read_to_end(&mut bytes)
            .ok()?;
        if bytes.len() as u64 > MAX_EARLY_READ {
            return None;
        }
        String::from_utf8(bytes).ok()
    })();
    let Some(text) = text else {
        return AppSettings::default();
    };
    tracing::subscriber::with_default(tracing::subscriber::NoSubscriber::default(), || {
        AppConfig::parse(&text)
    })
    .map(|c| AppSettings::from(&c.ui))
    .unwrap_or_default()
}

#[uniffi::export]
impl Rustket {
    /// The app's theme, language, clock and notifications. Also before `start`: then read
    /// once from the config file (a small synchronous file read; any failure
    /// gives the defaults) and kept until `start` has loaded the config.
    pub fn app_settings(&self) -> AppSettings {
        self.shared
            .config
            .read(|c| AppSettings::from(&c.ui))
            .unwrap_or_else(|_| self.early_settings.get(&self.dirs.config_dir))
    }

    /// Saves the app's theme, language, clock and notifications; only those that differ
    /// from what `app_settings` reads are written, so a stored language this
    /// version does not know stays while the language is not changed.
    /// Changes no snapshot. Ignored before `start`.
    pub fn set_app_settings(&self, settings: AppSettings) {
        let config = &self.shared.config;
        if config
            .read(|c| AppSettings::from(&c.ui) == settings)
            .unwrap_or(true)
        {
            return;
        }
        if let Err(e) = config.edit(|c| settings.apply(&mut c.ui)) {
            tracing::debug!(error = %e, "app settings not saved");
        }
    }
}

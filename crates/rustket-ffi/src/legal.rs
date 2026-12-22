//! The app's terms and its legal addresses (`rustket_core::legal`): whether
//! the terms are pending, their acceptance, and the public pages.
//!
//! The facade refuses nothing because of the terms: the host keeps the gate.
//! While `Rustket.terms_pending()` is true it shows the terms first and,
//! until `accept_terms` has returned `Ok`, calls no `resume`, no sign-in, no
//! add-server and no link call (`handle_url`), and passes nothing that comes
//! from outside the app to the facade.

use std::sync::Arc;
use std::time::Duration;

use rustket_core::legal;

use crate::{AppShared, FfiError, Rustket, StorageFailure, runtime};

/// How long `accept_terms` waits for the config file to be saved.
const SAVE_LIMIT: Duration = Duration::from_secs(10);

/// The public pages of Rustket.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct LegalLinks {
    /// The privacy policy.
    pub privacy: String,
    /// The full terms of use.
    pub terms: String,
    /// The support page.
    pub support: String,
}

/// The addresses of the privacy policy, the terms of use and the support
/// page; the same as the desktop's.
#[uniffi::export]
pub fn legal_links() -> LegalLinks {
    LegalLinks {
        privacy: legal::PRIVACY_URL.to_owned(),
        terms: legal::TERMS_URL.to_owned(),
        support: legal::SUPPORT_URL.to_owned(),
    }
}

#[uniffi::export]
impl Rustket {
    /// Whether the person has still to accept the terms (never accepted, or
    /// an older version than this build's). While it is true the host shows
    /// the terms before anything else and, until `accept_terms` has returned
    /// `Ok`, calls no `resume`, no sign-in, no add-server and no link call.
    /// Also before `start`: then answered from the same early read of the
    /// config file as `app_settings` (a file that is missing or cannot be
    /// read is pending).
    pub fn terms_pending(&self) -> bool {
        self.shared
            .config
            .read(legal::terms_pending)
            .unwrap_or_else(|_| self.early_settings.terms_pending(&self.dirs.config_dir))
    }

    /// Records the acceptance of this build's terms in the config and waits
    /// until the file is saved. After `Ok`, `terms_pending` is false. A save
    /// that fails or does not finish in time leaves the terms pending and
    /// gives `Storage` (try again). `NotInitialized` before `start`. Changes
    /// no snapshot.
    pub async fn accept_terms(&self) -> Result<(), FfiError> {
        let shared = self.shared.clone();
        runtime::run_detached(async move { accept(shared).await }).await
    }
}

async fn accept(app: Arc<AppShared>) -> Result<(), FfiError> {
    // One acceptance at a time: a second call sees the first's outcome,
    // never its unsaved value.
    let _one = app.terms_accept.lock().await;
    if !app.config.read(legal::terms_pending)? {
        return Ok(());
    }
    let before = app.config.edit(|c| {
        let before = c.accepted_terms;
        legal::accept_terms(c);
        before
    })?;
    let store = app.clone();
    let saved = tokio::task::spawn_blocking(move || store.config.flush(SAVE_LIMIT))
        .await
        .unwrap_or(false);
    if saved {
        return Ok(());
    }
    // Back to pending, in memory and (queued after the failed copy) on disk.
    let reverted = app.config.edit(|c| {
        if c.accepted_terms == legal::TERMS_VERSION {
            c.accepted_terms = before;
        }
    });
    if reverted.is_err() {
        tracing::error!("the terms' acceptance could not be taken back");
    }
    tracing::warn!("the acceptance of the terms was not saved");
    Err(FfiError::Storage {
        failure: StorageFailure::Other,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::HostDirs;

    /// A second call made while the first waits for its save does not answer
    /// `Ok` from the first's unsaved value: it waits, and when that save fails
    /// both fail and the terms stay pending. The first's save is held open
    /// (`ConfigStore::hold`) until the second has been made.
    #[test]
    fn a_second_acceptance_waits_for_the_first_save() {
        let base = crate::test_dirs::base("legal");
        let dir = |name: &str| base.join(name).to_string_lossy().into_owned();
        let dirs = HostDirs {
            config_dir: dir("config"),
            data_dir: dir("data"),
            cache_dir: dir("cache"),
        };
        std::fs::create_dir_all(&dirs.config_dir).unwrap();
        let rk = Rustket::with_memory_secrets(dirs.clone()).unwrap();
        let app = rk.shared.clone();
        let rt = runtime::runtime().unwrap();
        rt.block_on(app.config.load()).unwrap();

        let held = app.config.hold();
        let first = rt.spawn(accept(app.clone()));
        // The first has its value in memory and waits for the held save.
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !app.config.read(|c| !legal::terms_pending(c)).unwrap() {
            assert!(
                std::time::Instant::now() < deadline,
                "the first call made no edit"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        let second = rt.spawn(accept(app.clone()));
        // Time for the second to reach the config (without the lock it would read the unsaved
        // value and answer); correct code passes however long this is.
        std::thread::sleep(Duration::from_millis(200));
        // No save can succeed now: the config directory becomes a file.
        std::fs::remove_dir_all(&dirs.config_dir).unwrap();
        std::fs::write(&dirs.config_dir, "not a directory").unwrap();
        drop(held);

        let storage = Err(FfiError::Storage {
            failure: StorageFailure::Other,
        });
        assert_eq!(rt.block_on(first).unwrap(), storage);
        assert_eq!(rt.block_on(second).unwrap(), storage);
        assert!(app.config.read(legal::terms_pending).unwrap());
        assert!(rk.terms_pending());
        drop(rk);
        let _ = std::fs::remove_file(&dirs.config_dir);
    }
}

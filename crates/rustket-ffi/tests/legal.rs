//! The terms and the legal addresses (`Rustket.terms_pending`, `accept_terms`,
//! `legal_links`): the early read, the acceptance, a restart, a failed save.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use rustket_core::config::AppConfig;
use rustket_core::legal::{PRIVACY_URL, SUPPORT_URL, TERMS_URL, TERMS_VERSION};
use rustket_ffi::{FfiError, HostDirs, Rustket, StorageFailure, legal_links};
use support::{block_on_foreign, dirs};

fn config_file(dirs: &HostDirs) -> PathBuf {
    Path::new(&dirs.config_dir).join("config.toml")
}

fn start(rk: &Arc<Rustket>) {
    let r = rk.clone();
    block_on_foreign(async move { r.start().await }).unwrap();
}

fn accept(rk: &Arc<Rustket>) -> Result<(), FfiError> {
    let r = rk.clone();
    block_on_foreign(async move { r.accept_terms().await })
}

/// Pending before `start` (the early read), after it, and in a second
/// `Rustket` over the same directories, for a file holding `content`.
fn pending_everywhere(name: &str, content: Option<&str>) -> bool {
    let dirs = dirs(name);
    if let Some(content) = content {
        std::fs::write(config_file(&dirs), content).unwrap();
    }
    let rk = Rustket::with_memory_secrets(dirs.clone()).unwrap();
    let early = rk.terms_pending();
    start(&rk);
    assert_eq!(rk.terms_pending(), early, "{name}: early and loaded differ");
    early
}

#[test]
fn a_fresh_config_is_pending() {
    assert!(pending_everywhere("terms-fresh", None));
    assert!(pending_everywhere("terms-empty", Some("")));
}

#[test]
fn an_older_or_odd_stored_value_is_pending() {
    let older = format!("accepted_terms = {}\n", TERMS_VERSION - 1);
    for (name, content) in [
        ("terms-older", older.as_str()),
        ("terms-zero", "accepted_terms = 0\n"),
        ("terms-negative", "accepted_terms = -1\n"),
        ("terms-text", "accepted_terms = \"yes\"\n"),
        ("terms-float", "accepted_terms = 1.5\n"),
        ("terms-huge", "accepted_terms = 99999999999\n"),
        ("terms-broken", "accepted_terms = 1\n[ui\n"),
    ] {
        assert!(pending_everywhere(name, Some(content)), "{name}");
    }
}

#[test]
fn the_current_or_a_newer_version_is_not_pending() {
    for (name, v) in [
        ("terms-current", TERMS_VERSION),
        ("terms-newer", TERMS_VERSION + 1),
    ] {
        let content = format!("accepted_terms = {v}\n");
        assert!(!pending_everywhere(name, Some(&content)), "{name}");
    }
}

#[test]
fn the_early_read_is_made_once() {
    let dirs = dirs("terms-once");
    let rk = Rustket::with_memory_secrets(dirs.clone()).unwrap();
    assert!(rk.terms_pending());
    std::fs::write(
        config_file(&dirs),
        format!("accepted_terms = {TERMS_VERSION}\n"),
    )
    .unwrap();
    assert!(rk.terms_pending(), "the early read is cached");
    start(&rk);
    assert!(!rk.terms_pending(), "the loaded config answers");
}

#[test]
fn accept_before_start_is_not_initialized() {
    let dirs = dirs("terms-before");
    let rk = Rustket::with_memory_secrets(dirs.clone()).unwrap();
    assert!(matches!(accept(&rk), Err(FfiError::NotInitialized { .. })));
    assert!(rk.terms_pending());
    drop(rk);
    assert!(!config_file(&dirs).exists());
}

#[test]
fn an_acceptance_is_saved_and_read_again() {
    let dirs = dirs("terms-accept");
    let rk = Rustket::with_memory_secrets(dirs.clone()).unwrap();
    start(&rk);
    assert!(rk.terms_pending());
    accept(&rk).unwrap();
    assert!(!rk.terms_pending());
    // `accept_terms` returns once the file is saved: no wait needed.
    let text = std::fs::read_to_string(config_file(&dirs)).unwrap();
    assert!(
        text.contains(&format!("accepted_terms = {TERMS_VERSION}")),
        "{text}"
    );
    // Accepting again is a success that changes nothing.
    accept(&rk).unwrap();
    assert!(!rk.terms_pending());
    drop(rk);
    let again = Rustket::with_memory_secrets(dirs.clone()).unwrap();
    assert!(!again.terms_pending(), "the early read sees the acceptance");
    start(&again);
    assert!(!again.terms_pending());
}

#[test]
fn an_older_acceptance_is_replaced() {
    let dirs = dirs("terms-upgrade");
    std::fs::write(
        config_file(&dirs),
        format!("accepted_terms = {}\n", TERMS_VERSION - 1),
    )
    .unwrap();
    let rk = Rustket::with_memory_secrets(dirs.clone()).unwrap();
    assert!(rk.terms_pending());
    start(&rk);
    accept(&rk).unwrap();
    assert!(!rk.terms_pending());
    let text = std::fs::read_to_string(config_file(&dirs)).unwrap();
    assert!(
        text.contains(&format!("accepted_terms = {TERMS_VERSION}")),
        "{text}"
    );
}

/// A newer build's acceptance is not lowered to this build's version.
#[test]
fn a_newer_acceptance_stays() {
    let dirs = dirs("terms-keep-newer");
    let newer = format!("accepted_terms = {}\n", TERMS_VERSION + 1);
    std::fs::write(config_file(&dirs), &newer).unwrap();
    let rk = Rustket::with_memory_secrets(dirs.clone()).unwrap();
    start(&rk);
    accept(&rk).unwrap();
    drop(rk);
    assert_eq!(std::fs::read_to_string(config_file(&dirs)).unwrap(), newer);
}

#[test]
fn accepting_changes_nothing_else_in_the_config() {
    let dirs = dirs("terms-nothing-else");
    let content = "\
recent_emojis = [\":joy:\"]
x_from_a_newer_build = \"kept\"

[ui]
theme = \"dark\"
language = \"th\"
clock_24h = false
desktop_notifications = false

[[servers]]
id = \"s1\"
url = \"https://a.example\"
display_name = \"A\"
username = \"ann\"
";
    std::fs::write(config_file(&dirs), content).unwrap();
    let before = AppConfig::parse(content).unwrap();
    assert_eq!(before.servers.len(), 1, "the fixture has its server");
    let rk = Rustket::with_memory_secrets(dirs.clone()).unwrap();
    start(&rk);
    accept(&rk).unwrap();
    let text = std::fs::read_to_string(config_file(&dirs)).unwrap();
    let after = AppConfig::parse(&text).unwrap();
    assert_eq!(after.accepted_terms, TERMS_VERSION);
    let mut expected = before;
    expected.accepted_terms = TERMS_VERSION;
    assert_eq!(after, expected);
    assert!(text.contains("x_from_a_newer_build = \"kept\""), "{text}");
}

/// A save that fails is an error and leaves the terms pending.
#[test]
fn a_failed_save_is_an_error() {
    let dirs = dirs("terms-unsaved");
    let rk = Rustket::with_memory_secrets(dirs.clone()).unwrap();
    start(&rk);
    // The config directory becomes a file: no save can succeed.
    let dir = Path::new(&dirs.config_dir);
    std::fs::remove_dir_all(dir).unwrap();
    std::fs::write(dir, "not a directory").unwrap();
    assert_eq!(
        accept(&rk),
        Err(FfiError::Storage {
            failure: StorageFailure::Other
        })
    );
    assert!(rk.terms_pending());
    // Once the directory is back, a second try succeeds.
    std::fs::remove_file(dir).unwrap();
    std::fs::create_dir_all(dir).unwrap();
    accept(&rk).unwrap();
    assert!(!rk.terms_pending());
    let text = std::fs::read_to_string(config_file(&dirs)).unwrap();
    assert!(
        text.contains(&format!("accepted_terms = {TERMS_VERSION}")),
        "{text}"
    );
}

#[test]
fn the_links_are_the_cores() {
    let links = legal_links();
    assert_eq!(links.privacy, PRIVACY_URL);
    assert_eq!(links.terms, TERMS_URL);
    assert_eq!(links.support, SUPPORT_URL);
}

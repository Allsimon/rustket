//! The in-app terms and the legal addresses shared by every Rustket app: the
//! version of the terms a person accepts and the public pages the apps link
//! to. The URLs live only here.

use crate::config::AppConfig;

pub const PRIVACY_URL: &str = "https://sokolcloud.github.io/rustket/privacy/";
pub const TERMS_URL: &str = "https://sokolcloud.github.io/rustket/terms/";
pub const SUPPORT_URL: &str = "https://sokolcloud.github.io/rustket/support/";

/// Version of the in-app terms (`legal.terms_*`). Bump it when their
/// meaning changes: everyone accepts them again.
pub const TERMS_VERSION: u32 = 1;

/// Whether the terms screen must be shown (never accepted, or an older
/// version).
pub fn terms_pending(cfg: &AppConfig) -> bool {
    cfg.accepted_terms < TERMS_VERSION
}

/// Records the acceptance of the current terms.
pub fn accept_terms(cfg: &mut AppConfig) {
    cfg.accepted_terms = TERMS_VERSION;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terms_are_gated_by_version() {
        let mut cfg = AppConfig::default();
        assert!(terms_pending(&cfg), "never accepted");
        accept_terms(&mut cfg);
        assert!(!terms_pending(&cfg));
        assert_eq!(cfg.accepted_terms, TERMS_VERSION);
        // An older acceptance asks again after a bump.
        cfg.accepted_terms = TERMS_VERSION - 1;
        assert!(terms_pending(&cfg));
        // A newer one (config from a later build) does not.
        cfg.accepted_terms = TERMS_VERSION + 1;
        assert!(!terms_pending(&cfg));
    }

    #[test]
    fn urls_are_https() {
        for u in [PRIVACY_URL, TERMS_URL, SUPPORT_URL] {
            assert!(u.starts_with("https://"), "{u}");
        }
        assert_ne!(SUPPORT_URL, PRIVACY_URL);
        assert_ne!(TERMS_URL, PRIVACY_URL);
    }
}

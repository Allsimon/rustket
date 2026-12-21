//! The rules a new E2E passphrase must meet (the web's `PASSPHRASE_POLICY`,
//! `docs/e2e.md` §3.3.4), item by item, as kinds the apps word. The one
//! source of the checklist: every passphrase that meets all six is one that
//! `rocketchat::e2e::validate_new_passphrase` (which `change_passphrase`
//! runs) accepts, and no other (`rules_agree_with_the_validation`).

/// One rule of a new passphrase, in the order the apps list them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PassphraseRule {
    /// At least [`rocketchat::e2e::PASSPHRASE_MIN_LENGTH`] characters.
    Length,
    /// A lowercase ASCII letter.
    Lowercase,
    /// An uppercase ASCII letter.
    Uppercase,
    /// An ASCII digit.
    Digit,
    /// A character that is neither an ASCII letter, a digit nor a space.
    Special,
    /// Printable ASCII only, and not empty (readable by every client).
    Ascii,
}

/// The six rules for `p`, each with whether `p` meets it, in the order of
/// [`PassphraseRule`].
pub fn passphrase_rules(p: &str) -> [(PassphraseRule, bool); 6] {
    [
        (
            PassphraseRule::Length,
            p.encode_utf16().count() >= rocketchat::e2e::PASSPHRASE_MIN_LENGTH,
        ),
        (
            PassphraseRule::Lowercase,
            p.chars().any(|c| c.is_ascii_lowercase()),
        ),
        (
            PassphraseRule::Uppercase,
            p.chars().any(|c| c.is_ascii_uppercase()),
        ),
        (PassphraseRule::Digit, p.chars().any(|c| c.is_ascii_digit())),
        (
            PassphraseRule::Special,
            p.chars().any(|c| !c.is_ascii_alphanumeric() && c != ' '),
        ),
        (
            PassphraseRule::Ascii,
            !p.is_empty() && p.chars().all(|c| (' '..='~').contains(&c)),
        ),
    ]
}

/// Whether `p` meets every rule of [`passphrase_rules`].
pub fn passphrase_acceptable(p: &str) -> bool {
    passphrase_rules(p).iter().all(|(_, met)| *met)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rocketchat::e2e::validate_new_passphrase;

    /// All six met exactly when the core's validation accepts: each rule
    /// failing alone, the boundaries of the length, white space, control and
    /// non-ASCII characters.
    #[test]
    fn rules_agree_with_the_validation() {
        let ok = "Correct-Horse-Battery-Staple-42-xx";
        let mut cases: Vec<String> = vec![
            ok.into(),
            String::new(),
            " ".repeat(40),
            "short-A1".into(),
            // 29 and 30 characters.
            format!("Aa1-{}", "x".repeat(25)),
            format!("Aa1-{}", "x".repeat(26)),
            ok.to_lowercase(),
            ok.to_uppercase(),
            ok.replace("42", "xy"),
            ok.replace('-', "x"),
            ok.replace('-', " "),
            format!("{ok} "),
            format!("{ok}\t"),
            format!("{ok}\u{7f}"),
            format!("{ok}é"),
            format!("{ok}\u{1F600}"),
            "Ключ-очень-длинный-ABC-123-abcdef-ghijk".into(),
            format!("{ok}~!@#$%^&*()_+{{}}|:\"<>?`[]\\;',./"),
        ];
        for c in (0u8..=0x7f).map(char::from) {
            cases.push(format!("{ok}{c}"));
        }
        for p in &cases {
            assert_eq!(
                passphrase_acceptable(p),
                validate_new_passphrase(p).is_ok(),
                "{p:?}"
            );
        }
    }

    #[test]
    fn each_rule_alone() {
        let ok = "Correct-Horse-Battery-Staple-42-xx";
        let unmet = |p: &str| -> Vec<PassphraseRule> {
            passphrase_rules(p)
                .iter()
                .filter(|(_, met)| !met)
                .map(|(r, _)| *r)
                .collect()
        };
        assert!(unmet(ok).is_empty());
        assert_eq!(unmet("Aa1-x"), [PassphraseRule::Length]);
        assert_eq!(unmet(&ok.to_uppercase()), [PassphraseRule::Lowercase]);
        assert_eq!(unmet(&ok.to_lowercase()), [PassphraseRule::Uppercase]);
        assert_eq!(unmet(&ok.replace("42", "xy")), [PassphraseRule::Digit]);
        assert_eq!(unmet(&ok.replace('-', "x")), [PassphraseRule::Special]);
        assert_eq!(unmet(&format!("{ok}é")), [PassphraseRule::Ascii]);
        let order: Vec<PassphraseRule> = passphrase_rules("").iter().map(|(r, _)| *r).collect();
        assert_eq!(
            order,
            [
                PassphraseRule::Length,
                PassphraseRule::Lowercase,
                PassphraseRule::Uppercase,
                PassphraseRule::Digit,
                PassphraseRule::Special,
                PassphraseRule::Ascii,
            ]
        );
    }
}

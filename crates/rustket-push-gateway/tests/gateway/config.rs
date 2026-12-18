//! Configuration with a real (test) key file (test 7; the rest is in `src/config.rs`).

use rustket_push_gateway::Config;
use rustket_push_gateway::config::{Content, FCM_API_BASE, GOOGLE_TOKEN_URL};

use crate::support::*;

fn with_fcm(dir: &std::path::Path, sa_text: &str, fcm_extra: &str) -> Result<Config, String> {
    let sa = dir.join("sa.json");
    std::fs::write(&sa, sa_text).expect("write");
    let text = format!(
        "listen = \"127.0.0.1:8787\"\npath_secret = \"{SECRET}\"\n[fcm]\nservice_account = {}\n{fcm_extra}",
        serde_json::json!(sa.to_str().expect("utf8"))
    );
    Config::from_toml(&text).map_err(|e| {
        let (s, d) = (e.to_string(), format!("{e:?}"));
        for leak in [SECRET, test_key().0.as_str(), "MII"] {
            assert!(!s.contains(leak) && !d.contains(leak), "{s} / {d}");
        }
        s
    })
}

#[test]
fn a_full_configuration_is_accepted_and_its_debug_hides_secrets() {
    let dir = temp_dir();
    let c = with_fcm(&dir, &service_account_json(PROJECT), "").expect("valid");
    let fcm = c.fcm.as_ref().expect("fcm");
    assert_eq!(fcm.account.project_id, PROJECT);
    assert_eq!(fcm.content, Content::Full);
    // the file's token_uri does not redirect the assertions
    assert_eq!(fcm.token_url, GOOGLE_TOKEN_URL);
    assert_eq!(fcm.api_base, FCM_API_BASE);
    let d = format!("{c:?}");
    assert!(!d.contains(SECRET), "{d}");
    assert!(!d.contains("PRIVATE KEY") && !d.contains("MII"), "{d}");
    assert!(d.contains(PROJECT));
    let c = with_fcm(
        &dir,
        &service_account_json(PROJECT),
        "content = \"id-only\"\n",
    )
    .expect("valid");
    assert_eq!(c.fcm.expect("fcm").content, Content::IdOnly);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_urls_follow_the_upstream_rules() {
    let dir = temp_dir();
    let sa = service_account_json(PROJECT);
    let c = with_fcm(
        &dir,
        &sa,
        "token_url = \"http://127.0.0.1:1/token/\"\napi_base = \"https://localhost/\"\n",
    )
    .expect("valid");
    let fcm = c.fcm.expect("fcm");
    assert_eq!(fcm.token_url, "http://127.0.0.1:1/token");
    assert_eq!(fcm.api_base, "https://localhost");
    for (extra, key) in [
        ("token_url = \"http://10.1.1.1/token\"\n", "fcm.token_url"),
        ("token_url = \"https://u:p@h/token\"\n", "fcm.token_url"),
        ("api_base = \"https://h/?q\"\n", "fcm.api_base"),
        ("api_base = \"http://example.org\"\n", "fcm.api_base"),
        // test-only keys: a loopback host only, so the access token cannot go elsewhere
        ("api_base = \"https://fcm.example.org/\"\n", "fcm.api_base"),
        (
            "token_url = \"https://oauth2.example.org/token\"\n",
            "fcm.token_url",
        ),
    ] {
        let e = with_fcm(&dir, &sa, extra).expect_err(extra);
        assert!(e.starts_with(key), "{e}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn key_file_rules() {
    let dir = temp_dir();
    // over 64 KiB
    let mut big = service_account_json(PROJECT);
    big.insert_str(1, &format!("\"pad\":\"{}\",", "x".repeat(70 * 1024)));
    assert!(
        with_fcm(&dir, &big, "")
            .expect_err("big")
            .contains("larger than 65536")
    );
    // unknown fields are fine (Google adds fields)
    let mut extra = service_account_json(PROJECT);
    extra.insert_str(1, "\"new_google_field\":{\"a\":1},");
    assert!(with_fcm(&dir, &extra, "").is_ok());
    // a key that is not RSA PKCS#8
    let bad = service_account_json(PROJECT).replace(
        "-----BEGIN PRIVATE KEY-----",
        "-----BEGIN RSA PRIVATE KEY-----",
    );
    let e = with_fcm(&dir, &bad, "").expect_err("pkcs1 header");
    assert!(e.contains("private_key"), "{e}");
    // a project id that would not fit a URL
    let e = with_fcm(&dir, &service_account_json("a/b?c"), "").expect_err("pid");
    assert!(e.contains("project_id"), "{e}");
    // the file missing
    std::fs::remove_file(dir.join("sa.json")).ok();
    let text = format!(
        "listen = \"127.0.0.1:8787\"\npath_secret = \"{SECRET}\"\n[fcm]\nservice_account = {}\n",
        serde_json::json!(dir.join("missing.json").to_str().expect("utf8"))
    );
    let e = Config::from_toml(&text).expect_err("missing").to_string();
    assert!(e.contains("service account file"), "{e}");
    let _ = std::fs::remove_dir_all(&dir);
}

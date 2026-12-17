//! The configuration file (TOML, unknown keys refused) and the service-account key.
//!
//! Error texts name the key and the rule, never a value of the path secret, of the
//! key file or of the private key: a TOML error is reduced to its line and, for a
//! missing or unknown key, the key's name.

use std::fmt;
use std::io::Read;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use aws_lc_rs::signature::RsaKeyPair;
use rustls_pki_types::PrivatePkcs8KeyDer;
use rustls_pki_types::pem::PemObject;
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::limits::{MAX_KEY_FILE_BYTES, MAX_SECRET_FILE_BYTES};

pub const DEFAULT_UPSTREAM: &str = "https://gateway.rocket.chat";
pub const GOOGLE_TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
pub const FCM_API_BASE: &str = "https://fcm.googleapis.com";
/// Shortest path secret, in characters.
pub const MIN_PATH_SECRET: usize = 32;

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("cannot read the {what} file {}: {kind}", path.display())]
    Read {
        what: &'static str,
        path: PathBuf,
        kind: std::io::ErrorKind,
    },
    #[error("the {what} file {} is larger than {limit} bytes", path.display())]
    TooLarge {
        what: &'static str,
        path: PathBuf,
        limit: u64,
    },
    #[error("configuration line {line}: {detail}")]
    Syntax { line: usize, detail: String },
    #[error("{key}: {rule}")]
    Invalid {
        key: &'static str,
        rule: &'static str,
    },
    #[error("service account file: {key}: {rule}")]
    KeyFile {
        key: &'static str,
        rule: &'static str,
    },
}

fn invalid(key: &'static str, rule: &'static str) -> ConfigError {
    ConfigError::Invalid { key, rule }
}

fn key_file(key: &'static str, rule: &'static str) -> ConfigError {
    ConfigError::KeyFile { key, rule }
}

/// What the Firebase message carries (see the guide, "The Firebase message").
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
pub enum Content {
    #[serde(rename = "full")]
    Full,
    #[serde(rename = "id-only")]
    IdOnly,
}

// The raw file. No Debug: it carries the path secret.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawConfig {
    listen: String,
    path_secret: Option<String>,
    path_secret_file: Option<PathBuf>,
    upstream: Option<String>,
    workspaces: Option<Vec<String>>,
    fcm: Option<RawFcm>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawFcm {
    service_account: PathBuf,
    content: Option<Content>,
    token_url: Option<String>,
    api_base: Option<String>,
}

/// A validated configuration. Holds only the digest of the path secret.
pub struct Config {
    pub listen: SocketAddr,
    secret_digest: [u8; 32],
    /// Without a trailing slash.
    pub upstream: String,
    pub workspaces: Option<Vec<String>>,
    pub fcm: Option<FcmConfig>,
}

impl fmt::Debug for Config {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Config")
            .field("listen", &self.listen)
            .field("path_secret", &"<redacted>")
            .field("upstream", &self.upstream)
            .field("workspaces", &self.workspaces)
            .field("fcm", &self.fcm)
            .finish()
    }
}

pub struct FcmConfig {
    pub account: ServiceAccount,
    pub content: Content,
    pub token_url: String,
    pub api_base: String,
}

impl fmt::Debug for FcmConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FcmConfig")
            .field("project_id", &self.account.project_id)
            .field("content", &self.content)
            .field("token_url", &self.token_url)
            .field("api_base", &self.api_base)
            .finish_non_exhaustive()
    }
}

/// Google's service-account key, parsed once at start.
pub struct ServiceAccount {
    pub client_email: String,
    pub private_key_id: String,
    pub project_id: String,
    pub(crate) key: Arc<RsaKeyPair>,
}

impl fmt::Debug for ServiceAccount {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ServiceAccount")
            .field("project_id", &self.project_id)
            .field("private_key", &"<redacted>")
            .finish_non_exhaustive()
    }
}

impl Config {
    /// Reads and validates the file and everything it names.
    pub fn load(path: &Path) -> Result<Self, ConfigError> {
        let text = read_bounded(path, "configuration", MAX_KEY_FILE_BYTES)?;
        let text = String::from_utf8(text).map_err(|_| ConfigError::Syntax {
            line: 1,
            detail: "the file is not UTF-8".into(),
        })?;
        Self::from_toml(&text)
    }

    /// Validates a configuration given as text; file names in it are read.
    pub fn from_toml(text: &str) -> Result<Self, ConfigError> {
        let raw: RawConfig = toml::from_str(text).map_err(|e| toml_error(text, &e))?;
        let listen: SocketAddr = raw
            .listen
            .parse()
            .map_err(|_| invalid("listen", "must be an IP address and a port"))?;
        let secret = match (raw.path_secret, raw.path_secret_file) {
            (Some(s), None) => s,
            (None, Some(p)) => {
                let bytes = read_bounded(&p, "path secret", MAX_SECRET_FILE_BYTES)?;
                String::from_utf8(bytes)
                    .map_err(|_| invalid("path_secret_file", "the file must be UTF-8"))?
                    .trim()
                    .to_string()
            }
            _ => {
                return Err(invalid(
                    "path_secret",
                    "exactly one of path_secret and path_secret_file is required",
                ));
            }
        };
        if secret.chars().count() < MIN_PATH_SECRET
            || !secret
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        {
            return Err(invalid(
                "path_secret",
                "must be at least 32 characters of A-Z, a-z, 0-9, '_' and '-'",
            ));
        }
        let upstream = match raw.upstream {
            Some(u) => base_url("upstream", &u)?,
            None => DEFAULT_UPSTREAM.to_string(),
        };
        if let Some(ws) = &raw.workspaces {
            if ws.is_empty() {
                return Err(invalid("workspaces", "must not be empty when set"));
            }
            if ws.iter().any(|w| w.is_empty()) {
                return Err(invalid("workspaces", "an entry must not be empty"));
            }
        }
        let fcm = match raw.fcm {
            None => None,
            Some(f) => Some(FcmConfig {
                account: ServiceAccount::load(&f.service_account)?,
                content: f.content.unwrap_or(Content::Full),
                token_url: match f.token_url {
                    Some(u) => base_url("fcm.token_url", &u)?,
                    None => GOOGLE_TOKEN_URL.to_string(),
                },
                api_base: match f.api_base {
                    Some(u) => base_url("fcm.api_base", &u)?,
                    None => FCM_API_BASE.to_string(),
                },
            }),
        };
        Ok(Self {
            listen,
            secret_digest: Sha256::digest(secret.as_bytes()).into(),
            upstream,
            workspaces: raw.workspaces,
            fcm,
        })
    }

    /// Whether `candidate` is the path secret. Compares SHA-256 digests, so the time
    /// taken does not tell how much of a guess was right.
    pub fn secret_matches(&self, candidate: &[u8]) -> bool {
        let d: [u8; 32] = Sha256::digest(candidate).into();
        d.iter()
            .zip(self.secret_digest.iter())
            .fold(0u8, |acc, (a, b)| acc | (a ^ b))
            == 0
    }
}

impl ServiceAccount {
    pub fn load(path: &Path) -> Result<Self, ConfigError> {
        let bytes = read_bounded(path, "service account", MAX_KEY_FILE_BYTES)?;
        Self::from_json(&bytes)
    }

    /// Parses Google's service-account JSON; fields other than the four used are ignored.
    pub fn from_json(bytes: &[u8]) -> Result<Self, ConfigError> {
        let v: serde_json::Value = serde_json::from_slice(bytes)
            .map_err(|_| key_file("(file)", "must be a JSON object"))?;
        if !v.is_object() {
            return Err(key_file("(file)", "must be a JSON object"));
        }
        let field = |name: &'static str| -> Result<String, ConfigError> {
            match v.get(name) {
                Some(serde_json::Value::String(s)) if !s.is_empty() => Ok(s.clone()),
                _ => Err(key_file(name, "a non-empty string is required")),
            }
        };
        let client_email = field("client_email")?;
        let private_key_id = field("private_key_id")?;
        let project_id = field("project_id")?;
        let pem = field("private_key")?;
        if !(4..=40).contains(&project_id.len())
            || !project_id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        {
            return Err(key_file("project_id", "must match [a-z0-9-]{4,40}"));
        }
        let der = PrivatePkcs8KeyDer::from_pem_slice(pem.as_bytes())
            .map_err(|_| key_file("private_key", "must be a PEM PKCS#8 private key"))?;
        let key = RsaKeyPair::from_pkcs8(der.secret_pkcs8_der())
            .map_err(|_| key_file("private_key", "must be an RSA key of 2048 bits or more"))?;
        Ok(Self {
            client_email,
            private_key_id,
            project_id,
            key: Arc::new(key),
        })
    }
}

fn read_bounded(path: &Path, what: &'static str, limit: u64) -> Result<Vec<u8>, ConfigError> {
    let err = |e: std::io::Error| ConfigError::Read {
        what,
        path: path.to_path_buf(),
        kind: e.kind(),
    };
    let file = std::fs::File::open(path).map_err(err)?;
    let mut out = Vec::new();
    file.take(limit + 1).read_to_end(&mut out).map_err(err)?;
    if out.len() as u64 > limit {
        return Err(ConfigError::TooLarge {
            what,
            path: path.to_path_buf(),
            limit,
        });
    }
    Ok(out)
}

/// `https` (or `http` to a loopback host), no user-info, query or fragment; the
/// trailing slash dropped.
fn base_url(key: &'static str, value: &str) -> Result<String, ConfigError> {
    let url = url::Url::parse(value).map_err(|_| invalid(key, "must be an absolute URL"))?;
    let loopback = match url.host() {
        Some(url::Host::Ipv4(ip)) => IpAddr::V4(ip).is_loopback(),
        Some(url::Host::Ipv6(ip)) => IpAddr::V6(ip).is_loopback(),
        Some(url::Host::Domain(d)) => d.eq_ignore_ascii_case("localhost"),
        None => return Err(invalid(key, "must name a host")),
    };
    match url.scheme() {
        "https" => {}
        "http" if loopback => {}
        _ => return Err(invalid(key, "must be https (http only to a loopback host)")),
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(invalid(key, "must not carry a user name or password"));
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err(invalid(key, "must not carry a query or a fragment"));
    }
    Ok(url.as_str().trim_end_matches('/').to_string())
}

/// A TOML error reduced to what may be shown: the line, and the name of a missing or
/// unknown key. toml's own text quotes the source line and may quote a value.
fn toml_error(text: &str, e: &toml::de::Error) -> ConfigError {
    let line = e
        .span()
        .map(|s| {
            text.as_bytes()[..s.start.min(text.len())]
                .iter()
                .filter(|b| **b == b'\n')
                .count()
                + 1
        })
        .unwrap_or(1);
    let msg = e.message();
    let named = |prefix: &str| -> Option<String> {
        let rest = msg.strip_prefix(prefix)?;
        let name = rest.split('`').next()?;
        let safe = !name.is_empty()
            && name.len() <= 64
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-' || b == b'.');
        Some(if safe {
            name.to_string()
        } else {
            "(a key)".to_string()
        })
    };
    let detail = if let Some(k) = named("unknown field `") {
        format!("unknown key `{k}`")
    } else if let Some(k) = named("missing field `") {
        format!("missing key `{k}`")
    } else {
        "not valid TOML, or a value of the wrong type".to_string()
    };
    ConfigError::Syntax { line, detail }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECRET: &str = "Abcdefghijklmnopqrstuvwxyz012345_-";

    fn cfg(extra: &str) -> String {
        format!("listen = \"127.0.0.1:8787\"\npath_secret = \"{SECRET}\"\n{extra}")
    }

    #[test]
    fn minimal_file_is_accepted_with_defaults() {
        let c = Config::from_toml(&cfg("")).expect("valid");
        assert_eq!(c.listen, "127.0.0.1:8787".parse().expect("addr"));
        assert_eq!(c.upstream, DEFAULT_UPSTREAM);
        assert!(c.fcm.is_none());
        assert!(c.workspaces.is_none());
        assert!(c.secret_matches(SECRET.as_bytes()));
        assert!(!c.secret_matches(b"Abcdefghijklmnopqrstuvwxyz012345_x"));
    }

    #[test]
    fn listen_must_be_address_and_port() {
        for bad in ["localhost:80", "127.0.0.1", "", "[::1]"] {
            let t = format!("listen = \"{bad}\"\npath_secret = \"{SECRET}\"\n");
            let e = Config::from_toml(&t).expect_err(bad).to_string();
            assert!(e.starts_with("listen:"), "{e}");
        }
        let t = format!("listen = \"[::1]:9\"\npath_secret = \"{SECRET}\"\n");
        assert!(Config::from_toml(&t).is_ok());
    }

    #[test]
    fn path_secret_rules() {
        let ok = "a".repeat(32);
        let t = format!("listen = \"127.0.0.1:1\"\npath_secret = \"{ok}\"\n");
        assert!(Config::from_toml(&t).is_ok());
        for bad in [
            "a".repeat(31),
            format!("{}!", "a".repeat(32)),
            format!("{}é", "a".repeat(32)),
            format!("{} ", "a".repeat(32)),
        ] {
            let t = format!("listen = \"127.0.0.1:1\"\npath_secret = \"{bad}\"\n");
            let e = Config::from_toml(&t).expect_err("bad secret").to_string();
            assert!(e.starts_with("path_secret:"), "{e}");
            assert!(!e.contains(&bad), "{e}");
        }
        let t = "listen = \"127.0.0.1:1\"\n";
        assert!(
            Config::from_toml(t)
                .expect_err("none")
                .to_string()
                .contains("exactly one")
        );
    }

    #[test]
    fn path_secret_file_is_read_and_trimmed() {
        let dir = std::env::temp_dir().join(format!("rpg-secret-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let p = dir.join("secret");
        std::fs::write(&p, format!("  {SECRET}\n")).expect("write");
        let t = format!(
            "listen = \"127.0.0.1:1\"\npath_secret_file = {:?}\n",
            p.to_str().expect("utf8")
        );
        let c = Config::from_toml(&t).expect("valid");
        assert!(c.secret_matches(SECRET.as_bytes()));
        // both at once
        let t2 = format!("{t}path_secret = \"{SECRET}\"\n");
        assert!(Config::from_toml(&t2).is_err());
        // short secret in the file: refused without quoting it
        std::fs::write(&p, "short-secret-value").expect("write");
        let e = Config::from_toml(&t).expect_err("short").to_string();
        assert!(
            e.starts_with("path_secret:") && !e.contains("short-secret-value"),
            "{e}"
        );
        // missing file
        let t3 = format!(
            "listen = \"127.0.0.1:1\"\npath_secret_file = {:?}\n",
            dir.join("nope").to_str().expect("utf8")
        );
        assert!(
            Config::from_toml(&t3)
                .expect_err("missing")
                .to_string()
                .contains("path secret file")
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn upstream_rules() {
        for (u, want) in [
            ("https://gw.example.org/", "https://gw.example.org"),
            (
                "https://gw.example.org/base/",
                "https://gw.example.org/base",
            ),
            ("http://127.0.0.1:9000", "http://127.0.0.1:9000"),
            ("http://[::1]:9000/", "http://[::1]:9000"),
            ("http://localhost:9000", "http://localhost:9000"),
        ] {
            let c = Config::from_toml(&cfg(&format!("upstream = \"{u}\"\n"))).expect(u);
            assert_eq!(c.upstream, want);
        }
        for u in [
            "http://gw.example.org",
            "ftp://127.0.0.1",
            "https://user:pw@gw.example.org",
            "https://user@gw.example.org",
            "https://gw.example.org/?a=1",
            "https://gw.example.org/?",
            "https://gw.example.org/#x",
            "not a url",
            "http://10.0.0.1",
        ] {
            let e = Config::from_toml(&cfg(&format!("upstream = \"{u}\"\n"))).expect_err(u);
            assert!(e.to_string().starts_with("upstream:"), "{e}");
        }
    }

    #[test]
    fn workspaces_rules() {
        let c = Config::from_toml(&cfg("workspaces = [\"a\", \"b\"]\n")).expect("ok");
        assert_eq!(
            c.workspaces.as_deref(),
            Some(&["a".to_string(), "b".to_string()][..])
        );
        assert!(Config::from_toml(&cfg("workspaces = []\n")).is_err());
        assert!(Config::from_toml(&cfg("workspaces = [\"\"]\n")).is_err());
    }

    #[test]
    fn unknown_keys_are_refused() {
        let e = Config::from_toml(&cfg("listne = \"x\"\n")).expect_err("unknown");
        assert_eq!(e.to_string(), "configuration line 3: unknown key `listne`");
        let e = Config::from_toml(&cfg("[fcm]\nservice_account = \"x\"\nkontent = \"full\"\n"))
            .expect_err("unknown in fcm");
        assert!(e.to_string().contains("unknown key `kontent`"), "{e}");
    }

    #[test]
    fn toml_errors_never_quote_the_file() {
        let t = format!("listen = \"127.0.0.1:1\"\npath_secret = \"{SECRET}\" trailing\n");
        let e = Config::from_toml(&t).expect_err("syntax");
        let (s, d) = (e.to_string(), format!("{e:?}"));
        assert!(!s.contains(SECRET) && !d.contains(SECRET), "{s} {d}");
        assert!(s.starts_with("configuration line 2"), "{s}");
        let t = format!("listen = \"127.0.0.1:1\"\npath_secret = [\"{SECRET}\"]\n");
        let e = Config::from_toml(&t).expect_err("type");
        assert!(!e.to_string().contains(SECRET) && !format!("{e:?}").contains(SECRET));
        let e = Config::from_toml("path_secret = \"x\"\n").expect_err("missing");
        assert!(e.to_string().contains("missing key `listen`"), "{e}");
    }

    #[test]
    fn config_debug_hides_the_secret() {
        let c = Config::from_toml(&cfg("")).expect("valid");
        let d = format!("{c:?}");
        assert!(!d.contains(SECRET) && d.contains("<redacted>"), "{d}");
    }

    #[test]
    fn content_values() {
        // The [fcm] table fails later on the missing key file; the content key itself
        // must parse or be refused by name.
        let e = Config::from_toml(&cfg(
            "[fcm]\nservice_account = \"/nonexistent-rpg\"\ncontent = \"partial\"\n",
        ))
        .expect_err("bad content");
        assert!(e.to_string().starts_with("configuration line"), "{e}");
        let e = Config::from_toml(&cfg(
            "[fcm]\nservice_account = \"/nonexistent-rpg\"\ncontent = \"id-only\"\n",
        ))
        .expect_err("no file");
        assert!(e.to_string().contains("service account file"), "{e}");
    }

    #[test]
    fn service_account_json_rules() {
        let e = ServiceAccount::from_json(b"[1]").expect_err("not object");
        assert!(e.to_string().contains("JSON object"));
        let e = ServiceAccount::from_json(b"{\"client_email\":\"a@b\"}").expect_err("missing");
        assert!(e.to_string().contains("private_key_id"), "{e}");
        let base = |pid: &str, key: &str| {
            serde_json::json!({
                "client_email": "a@b", "private_key_id": "k1", "project_id": pid, "private_key": key
            })
            .to_string()
        };
        for pid in ["abc", "Abcd", "a_bcd", &"a".repeat(41)] {
            let e = ServiceAccount::from_json(base(pid, "x").as_bytes()).expect_err(pid);
            assert!(e.to_string().contains("project_id"), "{e}");
        }
        let marker = "PRIVATE-KEY-MARKER-0123456789";
        let e = ServiceAccount::from_json(base("abcd", marker).as_bytes()).expect_err("pem");
        assert!(e.to_string().contains("private_key") && !e.to_string().contains(marker));
        assert!(!format!("{e:?}").contains(marker));
    }
}

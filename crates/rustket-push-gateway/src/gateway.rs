//! One push request from start to answer: path, bounds, body, decision, sending.

use std::sync::Arc;
use std::time::Instant;

use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::Semaphore;

use crate::cache::{Known, TokenCache, TokenHash};
use crate::clock::Clock;
use crate::config::Config;
use crate::decision::{
    Fixed, ProbeVerdict, RelayBasis, Reply, Route, SendOutcome, Service, UpstreamAnswer,
    probe_verdict, relay_reply, route, send_reply,
};
use crate::fcm::{Firebase, build_data};
use crate::http::{Body, BodyError, Head};
use crate::limits::{Limits, MAX_BODY_BYTES, MAX_TOKEN_BYTES};
use crate::net::{ClientBuildError, client};
use crate::oauth::{AccessTokens, Signer};
use crate::upstream::Upstream;

#[derive(Debug, thiserror::Error)]
pub enum StartError {
    #[error(transparent)]
    Client(#[from] ClientBuildError),
}

enum Target {
    Health,
    Push(Service),
    Unknown,
}

/// What the debug line of a request says. No token, only its hash's first 8 hex digits.
struct Trace {
    route: &'static str,
    short_hash: String,
}

pub struct Gateway {
    config: Config,
    limits: Limits,
    upstream: Upstream,
    firebase: Option<Firebase>,
    cache: TokenCache,
    in_work: Arc<Semaphore>,
}

impl Gateway {
    pub fn new(
        mut config: Config,
        limits: Limits,
        clock: Arc<dyn Clock>,
    ) -> Result<Self, StartError> {
        let upstream = Upstream::new(
            client(limits.upstream_connect_timeout, limits.upstream_timeout)?,
            config.upstream.clone(),
        );
        let firebase = match config.fcm.take() {
            None => None,
            Some(f) => {
                let google = client(limits.google_connect_timeout, limits.google_timeout)?;
                let tokens = Arc::new(AccessTokens::new(
                    Signer::new(&f.account),
                    f.token_url.clone(),
                    google.clone(),
                    clock.clone(),
                ));
                let fb = Firebase::new(
                    google,
                    &f.api_base,
                    &f.account.project_id,
                    tokens,
                    f.content,
                );
                tracing::info!(project_id = %f.account.project_id, "Firebase configured");
                config.fcm = Some(f);
                Some(fb)
            }
        };
        if firebase.is_none() {
            tracing::info!("Firebase not configured: relay only");
        }
        tracing::info!(upstream_host = %upstream.host(), "upstream");
        Ok(Self {
            in_work: Arc::new(Semaphore::new(limits.max_in_work)),
            config,
            limits,
            upstream,
            firebase,
            cache: TokenCache::new(clock),
        })
    }

    pub fn limits(&self) -> &Limits {
        &self.limits
    }

    pub fn config(&self) -> &Config {
        &self.config
    }

    pub fn cache(&self) -> &TokenCache {
        &self.cache
    }

    fn target(&self, path: &str) -> Target {
        if path == "/healthz" {
            return Target::Health;
        }
        let Some(rest) = path.strip_prefix("/k/") else {
            return Target::Unknown;
        };
        let Some((secret, tail)) = rest.split_once('/') else {
            return Target::Unknown;
        };
        let service = match tail {
            "push/gcm/send" => Service::Gcm,
            "push/apn/send" => Service::Apn,
            _ => return Target::Unknown,
        };
        if self.config.secret_matches(secret.as_bytes()) {
            Target::Push(service)
        } else {
            Target::Unknown
        }
    }

    pub async fn handle<S>(&self, head: &Head, body: &mut Body<'_, S>) -> Reply
    where
        S: AsyncRead + AsyncWrite + Unpin,
    {
        match self.target(&head.path) {
            Target::Unknown => Reply::fixed_status(Fixed::NotFound),
            Target::Health if head.method == "GET" => Reply::ok_text("ok"),
            Target::Health => Reply::fixed_status(Fixed::MethodNotAllowed),
            Target::Push(_) if head.method != "POST" => {
                Reply::fixed_status(Fixed::MethodNotAllowed)
            }
            Target::Push(service) => {
                let started = Instant::now();
                let Ok(_permit) = self.in_work.clone().try_acquire_owned() else {
                    tracing::warn!(service = service.as_str(), "too many requests in work");
                    return Reply::fixed_status(Fixed::Unavailable);
                };
                let mut trace = Trace {
                    route: "none",
                    short_hash: String::new(),
                };
                let work = self.push(service, head, body, &mut trace);
                let reply = tokio::time::timeout(self.limits.handling_timeout, work)
                    .await
                    .unwrap_or_else(|_| {
                        tracing::warn!(
                            service = service.as_str(),
                            token = %trace.short_hash,
                            "request took too long"
                        );
                        Reply::fixed_status(Fixed::Unavailable)
                    });
                tracing::debug!(
                    service = service.as_str(),
                    route = trace.route,
                    token = %trace.short_hash,
                    status = reply.status(),
                    ms = started.elapsed().as_millis() as u64,
                    "push"
                );
                reply
            }
        }
    }

    async fn push<S>(
        &self,
        service: Service,
        head: &Head,
        body: &mut Body<'_, S>,
        trace: &mut Trace,
    ) -> Reply
    where
        S: AsyncRead + AsyncWrite + Unpin,
    {
        let bytes = match body
            .read(MAX_BODY_BYTES, self.limits.body_read_timeout)
            .await
        {
            Ok(b) => b,
            Err(BodyError::TooLarge) => return Reply::fixed_status(Fixed::PayloadTooLarge),
            Err(BodyError::LengthRequired) => return Reply::fixed_status(Fixed::LengthRequired),
            Err(BodyError::Timeout) => return Reply::fixed_status(Fixed::RequestTimeout),
            Err(BodyError::Closed) => return Reply::fixed_status(Fixed::BadRequest),
        };
        let Some((token, options)) = parse_request(&bytes) else {
            return Reply::fixed_status(Fixed::Unprocessable);
        };
        let hash: TokenHash = Sha256::digest(token.as_bytes()).into();
        trace.short_hash = short_hash(&hash);
        if let Some(allowed) = &self.config.workspaces {
            let ok = matches!(options.get("uniqueId"), Some(Value::String(id)) if allowed.iter().any(|a| a == id));
            if !ok {
                trace.route = "refused";
                return Reply::fixed_status(Fixed::Unauthorized);
            }
        }
        let auth = head.authorization.as_deref();
        let Some(fb) = &self.firebase else {
            trace.route = "relay";
            return self
                .relay(service, bytes, auth, RelayBasis::Foreign, trace)
                .await;
        };
        if route(service, &token, &options) == Route::Relay {
            trace.route = "relay";
            return self
                .relay(service, bytes, auth, RelayBasis::Foreign, trace)
                .await;
        }
        match self.cache.get(&hash) {
            Some(Known::NotOurs) => {
                trace.route = "relay";
                self.relay(service, bytes, auth, RelayBasis::Foreign, trace)
                    .await
            }
            Some(Known::Ours) => {
                trace.route = "fcm";
                self.send(fb, &token, &options, &hash, trace).await
            }
            None => {
                trace.route = "probe";
                match probe_verdict(fb.probe(&token).await) {
                    ProbeVerdict::Ours => {
                        self.cache.set(hash, Known::Ours);
                        trace.route = "probe+fcm";
                        self.send(fb, &token, &options, &hash, trace).await
                    }
                    ProbeVerdict::NotOurs => {
                        self.cache.set(hash, Known::NotOurs);
                        trace.route = "probe+relay";
                        self.relay(service, bytes, auth, RelayBasis::Foreign, trace)
                            .await
                    }
                    ProbeVerdict::Unknown(kind) => {
                        tracing::warn!(
                            token = %trace.short_hash,
                            kind = kind.as_str(),
                            "probe failed; relaying without a 406"
                        );
                        trace.route = "probe+relay-unsure";
                        self.relay(service, bytes, auth, RelayBasis::Unsure, trace)
                            .await
                    }
                }
            }
        }
    }

    async fn relay(
        &self,
        service: Service,
        bytes: Vec<u8>,
        auth: Option<&[u8]>,
        basis: RelayBasis,
        trace: &Trace,
    ) -> Reply {
        let answer = self.upstream.relay(service, bytes, auth).await;
        if matches!(answer, UpstreamAnswer::Failed) {
            tracing::warn!(
                service = service.as_str(),
                token = %trace.short_hash,
                "upstream unreachable"
            );
        }
        relay_reply(answer, basis)
    }

    async fn send(
        &self,
        fb: &Firebase,
        token: &str,
        options: &Map<String, Value>,
        hash: &TokenHash,
        trace: &Trace,
    ) -> Reply {
        let Ok(data) = build_data(options, fb.content) else {
            tracing::warn!(token = %trace.short_hash, "message too large even in its short form");
            return Reply::fixed_status(Fixed::Unprocessable);
        };
        let outcome = fb.send(token, &data).await;
        match outcome {
            SendOutcome::Sent => {}
            SendOutcome::Unregistered | SendOutcome::SenderIdMismatch => {
                self.cache.remove(hash);
                tracing::warn!(token = %trace.short_hash, outcome = ?outcome, "Firebase refused the token");
            }
            SendOutcome::InvalidArgument => {
                tracing::warn!(token = %trace.short_hash, "Firebase refused the message");
            }
            SendOutcome::Failed(kind) => {
                tracing::warn!(token = %trace.short_hash, kind = kind.as_str(), "Firebase send failed");
            }
        }
        send_reply(outcome)
    }
}

/// `{"token": <non-empty string of at most 4096 bytes>, "options": <object>}`.
fn parse_request(bytes: &[u8]) -> Option<(String, Map<String, Value>)> {
    let Value::Object(mut root) = serde_json::from_slice::<Value>(bytes).ok()? else {
        return None;
    };
    let Some(Value::String(token)) = root.remove("token") else {
        return None;
    };
    let Some(Value::Object(options)) = root.remove("options") else {
        return None;
    };
    if token.is_empty() || token.len() > MAX_TOKEN_BYTES {
        return None;
    }
    Some((token, options))
}

/// The first 8 hex digits of a token's SHA-256, for logs.
pub fn short_hash(hash: &TokenHash) -> String {
    hash[..4].iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_shape() {
        assert!(parse_request(br#"{"token":"t","options":{}}"#).is_some());
        assert!(parse_request(br#"{"token":"t","options":{},"extra":1}"#).is_some());
        for bad in [
            &br#"{"token":"","options":{}}"#[..],
            br#"{"options":{}}"#,
            br#"{"token":"t"}"#,
            br#"{"token":"t","options":[]}"#,
            br#"{"token":1,"options":{}}"#,
            br#"[]"#,
            b"not json",
        ] {
            assert!(parse_request(bad).is_none());
        }
        let long = format!(
            r#"{{"token":"{}","options":{{}}}}"#,
            "a".repeat(MAX_TOKEN_BYTES)
        );
        assert!(parse_request(long.as_bytes()).is_some());
        let long = format!(
            r#"{{"token":"{}","options":{{}}}}"#,
            "a".repeat(MAX_TOKEN_BYTES + 1)
        );
        assert!(parse_request(long.as_bytes()).is_none());
    }

    #[test]
    fn short_hash_is_eight_hex_digits() {
        let h: TokenHash = Sha256::digest(b"x").into();
        let s = short_hash(&h);
        assert_eq!(s.len(), 8);
        assert!(s.bytes().all(|b| b.is_ascii_hexdigit()));
    }
}

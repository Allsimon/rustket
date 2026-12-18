//! Google OAuth for a service account: a signed JWT assertion exchanged for an access
//! token, kept until shortly before its end.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::signature::{RSA_PKCS1_SHA256, RsaKeyPair};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::json;
use tokio::sync::watch;
use tokio::time::Instant;

use crate::clock::Clock;
use crate::config::ServiceAccount;
use crate::limits::{
    ACCESS_TOKEN_MARGIN_SECS, JWT_LIFETIME_SECS, MAX_ACCESS_TOKEN_BYTES, MAX_GOOGLE_BODY,
    REFRESH_PAUSE_SECS,
};
use crate::net::{budget, read_capped};

pub const FCM_SCOPE: &str = "https://www.googleapis.com/auth/firebase.messaging";
const GRANT_TYPE_FORM: &str = "grant_type=urn%3Aietf%3Aparams%3Aoauth%3Agrant-type%3Ajwt-bearer";

/// Why no access token could be had (named in logs; nothing from Google's text).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TokenFailure {
    /// A refresh failed less than the pause ago.
    Pausing,
    /// The request's deadline left no time, or ran out while waiting.
    Deadline,
    Network,
    Timeout,
    Status(u16),
    Unreadable,
    Signing,
}

/// The signing half of the service account.
pub struct Signer {
    email: String,
    key_id: String,
    key: Arc<RsaKeyPair>,
}

impl Signer {
    pub fn new(account: &ServiceAccount) -> Self {
        Self {
            email: account.client_email.clone(),
            key_id: account.private_key_id.clone(),
            key: account.key.clone(),
        }
    }

    /// The JWT assertion for the token endpoint `aud` at wall-clock time `now`.
    pub fn assertion(&self, aud: &str, now: u64) -> Result<String, TokenFailure> {
        let header = json!({"alg": "RS256", "typ": "JWT", "kid": self.key_id});
        let claims = json!({
            "iss": self.email,
            "scope": FCM_SCOPE,
            "aud": aud,
            "iat": now,
            "exp": now + JWT_LIFETIME_SECS,
        });
        let mut input = URL_SAFE_NO_PAD.encode(header.to_string());
        input.push('.');
        input.push_str(&URL_SAFE_NO_PAD.encode(claims.to_string()));
        let mut sig = vec![0u8; self.key.public_modulus_len()];
        self.key
            .sign(
                &RSA_PKCS1_SHA256,
                &SystemRandom::new(),
                input.as_bytes(),
                &mut sig,
            )
            .map_err(|_| TokenFailure::Signing)?;
        input.push('.');
        input.push_str(&URL_SAFE_NO_PAD.encode(&sig));
        Ok(input)
    }
}

struct Held {
    value: Arc<str>,
    /// Used until this monotonic time (its end less the margin).
    use_until: u64,
}

type Outcome = Option<Result<Arc<str>, TokenFailure>>;

#[derive(Default)]
struct State {
    held: Option<Held>,
    /// Monotonic time of the last failed refresh.
    failed_at: Option<u64>,
    /// The refresh in flight, if any.
    inflight: Option<watch::Receiver<Outcome>>,
}

struct Inner {
    signer: Signer,
    token_url: String,
    http: reqwest::Client,
    clock: Arc<dyn Clock>,
    /// How long one refresh may take: a request's whole deadline less the margin, not
    /// what its first caller has left, since later callers wait for it too.
    bound: Duration,
    state: Mutex<State>,
}

/// The access token. One refresh at a time, in a task of its own: callers that arrive
/// meanwhile wait for its result, and a caller that gives up (its deadline) does not
/// cancel it for the others.
pub struct AccessTokens {
    inner: Arc<Inner>,
}

impl AccessTokens {
    pub fn new(
        signer: Signer,
        token_url: String,
        http: reqwest::Client,
        clock: Arc<dyn Clock>,
        bound: Duration,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                signer,
                token_url,
                http,
                clock,
                bound,
                state: Mutex::new(State::default()),
            }),
        }
    }

    /// A valid access token, waiting at most until `deadline` less `margin`.
    pub async fn get(&self, deadline: Instant, margin: Duration) -> Result<Arc<str>, TokenFailure> {
        let wait_until = deadline.checked_sub(margin).unwrap_or(deadline);
        let (mut rx, refresh) = {
            let mut st = self.inner.lock();
            let now = self.inner.clock.mono();
            if let Some(h) = &st.held
                && now < h.use_until
            {
                return Ok(h.value.clone());
            }
            st.held = None;
            if let Some(t) = st.failed_at
                && now < t.saturating_add(REFRESH_PAUSE_SECS)
            {
                return Err(TokenFailure::Pausing);
            }
            match &st.inflight {
                Some(rx) => (rx.clone(), None),
                None => {
                    if budget(deadline, margin).is_none() {
                        return Err(TokenFailure::Deadline);
                    }
                    let time = self.inner.bound;
                    let (tx, rx) = watch::channel(None);
                    st.inflight = Some(rx.clone());
                    let inner = self.inner.clone();
                    let refresh = async move {
                        let result = inner.fetch(time).await;
                        let shared = inner.finish(result);
                        let _ = tx.send(Some(shared));
                    };
                    (rx, Some(refresh))
                }
            }
        };
        if let Some(refresh) = refresh {
            // A task of its own: the caller that started it may give up (its deadline,
            // its connection), the others still get its result.
            tokio::spawn(refresh);
        }
        let waited = tokio::time::timeout_at(wait_until, rx.wait_for(Option::is_some))
            .await
            .map(|r| r.map(|v| v.clone()));
        match waited {
            Ok(Ok(v)) => v.unwrap_or(Err(TokenFailure::Network)),
            // The refresh task ended without a result: forget it.
            Ok(Err(_)) => {
                let mut st = self.inner.lock();
                if st.inflight.as_ref().is_some_and(|r| r.same_channel(&rx)) {
                    st.inflight = None;
                }
                Err(TokenFailure::Network)
            }
            Err(_) => Err(TokenFailure::Deadline),
        }
    }

    /// Forgets the token after Firebase refused it (HTTP 401), unless a newer one
    /// replaced it meanwhile.
    pub fn drop_token(&self, used: &str) {
        let mut st = self.inner.lock();
        if st.held.as_ref().is_some_and(|h| &*h.value == used) {
            st.held = None;
        }
    }
}

impl Inner {
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        // Each critical section is a few assignments; a poisoned state is still whole.
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn finish(
        &self,
        result: Result<(String, u64), TokenFailure>,
    ) -> Result<Arc<str>, TokenFailure> {
        let mut st = self.lock();
        st.inflight = None;
        let now = self.clock.mono();
        match result {
            Ok((value, expires_in)) => {
                let value: Arc<str> = value.into();
                let margin = ACCESS_TOKEN_MARGIN_SECS.min(expires_in / 2);
                st.failed_at = None;
                st.held = Some(Held {
                    value: value.clone(),
                    use_until: now.saturating_add(expires_in - margin),
                });
                Ok(value)
            }
            Err(f) => {
                st.failed_at = Some(now);
                tracing::warn!(kind = ?f, "access token refresh failed");
                Err(f)
            }
        }
    }

    async fn fetch(&self, time: Duration) -> Result<(String, u64), TokenFailure> {
        let jwt = self.signer.assertion(&self.token_url, self.clock.now())?;
        let mut form = String::with_capacity(GRANT_TYPE_FORM.len() + 11 + jwt.len());
        form.push_str(GRANT_TYPE_FORM);
        form.push_str("&assertion=");
        form.push_str(&jwt);
        let call = async {
            let mut resp = self
                .http
                .post(&self.token_url)
                .header("content-type", "application/x-www-form-urlencoded")
                .body(form)
                .send()
                .await
                .map_err(|_| TokenFailure::Network)?;
            let status = resp.status().as_u16();
            let (body, more) = read_capped(&mut resp, MAX_GOOGLE_BODY)
                .await
                .map_err(|_| TokenFailure::Network)?;
            Ok::<_, TokenFailure>((status, body, more))
        };
        let (status, body, more) = tokio::time::timeout(time, call)
            .await
            .map_err(|_| TokenFailure::Timeout)??;
        if !(200..300).contains(&status) {
            return Err(TokenFailure::Status(status));
        }
        if more {
            return Err(TokenFailure::Unreadable);
        }
        let v: serde_json::Value =
            serde_json::from_slice(&body).map_err(|_| TokenFailure::Unreadable)?;
        let token = v
            .get("access_token")
            .and_then(|t| t.as_str())
            .ok_or(TokenFailure::Unreadable)?;
        let expires_in = v
            .get("expires_in")
            .and_then(|e| e.as_u64())
            .ok_or(TokenFailure::Unreadable)?;
        if token.is_empty()
            || token.len() > MAX_ACCESS_TOKEN_BYTES
            || !token.bytes().all(|b| (0x21..=0x7e).contains(&b))
        {
            return Err(TokenFailure::Unreadable);
        }
        Ok((token.to_string(), expires_in))
    }
}

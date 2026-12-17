//! Google OAuth for a service account: a signed JWT assertion exchanged for an access
//! token, kept until shortly before its end.

use std::sync::Arc;

use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::signature::{RSA_PKCS1_SHA256, RsaKeyPair};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::json;
use tokio::sync::Mutex;

use crate::clock::Clock;
use crate::config::ServiceAccount;
use crate::limits::{
    ACCESS_TOKEN_MARGIN_SECS, JWT_LIFETIME_SECS, MAX_ACCESS_TOKEN_BYTES, MAX_GOOGLE_BODY,
    REFRESH_PAUSE_SECS,
};
use crate::net::read_capped;

pub const FCM_SCOPE: &str = "https://www.googleapis.com/auth/firebase.messaging";
const GRANT_TYPE_FORM: &str = "grant_type=urn%3Aietf%3Aparams%3Aoauth%3Agrant-type%3Ajwt-bearer";

/// Why no access token could be had (named in logs; nothing from Google's text).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TokenFailure {
    /// A refresh failed less than the pause ago.
    Pausing,
    Network,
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

    /// The JWT assertion for the token endpoint `aud` at time `now`.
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
    /// Used until this time (its end less the margin).
    use_until: u64,
}

#[derive(Default)]
struct State {
    held: Option<Held>,
    failed_at: Option<u64>,
}

/// The access token. One refresh at a time: the state's lock is held across the
/// refresh, so callers that arrive meanwhile wait for it and then use its result.
pub struct AccessTokens {
    signer: Signer,
    token_url: String,
    http: reqwest::Client,
    clock: Arc<dyn Clock>,
    state: Mutex<State>,
}

impl AccessTokens {
    pub fn new(
        signer: Signer,
        token_url: String,
        http: reqwest::Client,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            signer,
            token_url,
            http,
            clock,
            state: Mutex::new(State::default()),
        }
    }

    pub async fn get(&self) -> Result<Arc<str>, TokenFailure> {
        let mut state = self.state.lock().await;
        let now = self.clock.now();
        if let Some(h) = &state.held
            && now < h.use_until
        {
            return Ok(h.value.clone());
        }
        state.held = None;
        if let Some(t) = state.failed_at
            && now < t.saturating_add(REFRESH_PAUSE_SECS)
        {
            return Err(TokenFailure::Pausing);
        }
        match self.fetch(now).await {
            Ok((value, expires_in)) => {
                let value: Arc<str> = value.into();
                state.failed_at = None;
                state.held = Some(Held {
                    value: value.clone(),
                    use_until: now
                        .saturating_add(expires_in)
                        .saturating_sub(ACCESS_TOKEN_MARGIN_SECS),
                });
                Ok(value)
            }
            Err(f) => {
                state.failed_at = Some(self.clock.now());
                tracing::warn!(kind = ?f, "access token refresh failed");
                Err(f)
            }
        }
    }

    /// Forgets the token after Firebase refused it (HTTP 401), unless a newer one
    /// replaced it meanwhile.
    pub async fn drop_token(&self, used: &str) {
        let mut state = self.state.lock().await;
        if state.held.as_ref().is_some_and(|h| &*h.value == used) {
            state.held = None;
        }
    }

    async fn fetch(&self, now: u64) -> Result<(String, u64), TokenFailure> {
        let jwt = self.signer.assertion(&self.token_url, now)?;
        let mut form = String::with_capacity(GRANT_TYPE_FORM.len() + 11 + jwt.len());
        form.push_str(GRANT_TYPE_FORM);
        form.push_str("&assertion=");
        form.push_str(&jwt);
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

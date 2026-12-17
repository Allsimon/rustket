//! Push notifications: a device's push token (`push.token`) and the server's
//! push settings (`push.info`).
//!
//! The token value goes only in a request body, never in a URL; the
//! answers' copies of it are not kept.

use reqwest::Method;
use serde::Deserialize;
use serde_json::{Value, json};

use super::{Query, RestClient};
use crate::error::{Error, Result};

/// The push service a device token belongs to (`type` of `push.token`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PushTokenKind {
    /// Firebase Cloud Messaging (`gcm`).
    Gcm,
    /// Apple Push Notification service (`apn`).
    Apn,
}

impl PushTokenKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Gcm => "gcm",
            Self::Apn => "apn",
        }
    }
}

/// What `DELETE push.token` did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PushTokenRemoved {
    /// The caller's records with the token were removed.
    Removed,
    /// The caller held no record with the token (the server's 404).
    NoneThere,
}

/// `push.info`: whether the server sends pushes, and whether through
/// Rocket.Chat's own gateway.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PushInfo {
    /// The server's `Push_enable`.
    #[serde(default)]
    pub push_gateway_enabled: Option<bool>,
    /// The server's `Push_gateway` is Rocket.Chat's default gateway, which
    /// delivers only to Rocket.Chat's own apps.
    #[serde(default)]
    pub default_push_gateway: Option<bool>,
}

/// The body of `POST push.token`.
fn push_token_body(kind: PushTokenKind, value: &str, app_name: &str) -> Value {
    json!({"type": kind.as_str(), "value": value, "appName": app_name})
}

impl RestClient {
    /// `POST push.token`: registers the device token `value` for this login
    /// (the server ties the record to the caller's auth token and replaces
    /// the login's earlier one; a record of another login with the same
    /// token and app name is taken over).
    pub async fn push_token_register(
        &self,
        kind: PushTokenKind,
        value: &str,
        app_name: &str,
    ) -> Result<()> {
        self.post_ok("push.token", &push_token_body(kind, value, app_name))
            .await
    }

    /// `DELETE push.token`: removes the caller's records with the token
    /// `value`. A server that held none answers 404: `NoneThere`.
    pub async fn push_token_remove(&self, value: &str) -> Result<PushTokenRemoved> {
        let url = self.inner.server.api("push.token");
        let rb = self
            .request(Method::DELETE, &url, None)
            .json(&json!({"token": value}));
        // The answer is `{success: true}`: read only to see it succeeded.
        match self.send::<Value>(rb).await.map(|_| ()) {
            Ok(()) => Ok(PushTokenRemoved::Removed),
            Err(Error::Api { status: 404, .. } | Error::Status { status: 404, .. }) => {
                Ok(PushTokenRemoved::NoneThere)
            }
            Err(e) => Err(e),
        }
    }

    /// `GET push.info`.
    pub async fn push_info(&self) -> Result<PushInfo> {
        self.get("push.info", &Query::new()).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn body_names_the_kind() {
        assert_eq!(
            push_token_body(PushTokenKind::Gcm, "t", "app"),
            json!({"type": "gcm", "value": "t", "appName": "app"})
        );
        assert_eq!(
            push_token_body(PushTokenKind::Apn, "t", "app")["type"],
            "apn"
        );
    }

    #[test]
    fn info_is_tolerant() {
        let info: PushInfo = serde_json::from_value(
            json!({"pushGatewayEnabled": true, "defaultPushGateway": false, "success": true, "x": 1}),
        )
        .unwrap_or_default();
        assert_eq!(info.push_gateway_enabled, Some(true));
        assert_eq!(info.default_push_gateway, Some(false));
        let empty: PushInfo = serde_json::from_value(json!({})).unwrap_or_default();
        assert_eq!(empty, PushInfo::default());
    }
}

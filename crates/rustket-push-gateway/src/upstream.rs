//! The relay to Rocket.Chat's gateway: the exact body bytes and the server's own
//! `Authorization` header, nothing else of the inbound request.

use std::time::Duration;

use tokio::time::Instant;

use crate::decision::{Service, UpstreamAnswer};
use crate::limits::MAX_UPSTREAM_BODY;
use crate::net::{budget, read_capped};

pub struct Upstream {
    http: reqwest::Client,
    /// Without a trailing slash.
    base: String,
}

impl Upstream {
    pub fn new(http: reqwest::Client, base: String) -> Self {
        Self { http, base }
    }

    pub fn host(&self) -> String {
        url::Url::parse(&self.base)
            .ok()
            .and_then(|u| u.host_str().map(str::to_string))
            .unwrap_or_default()
    }

    pub async fn relay(
        &self,
        service: Service,
        body: Vec<u8>,
        authorization: Option<&[u8]>,
        deadline: Instant,
        margin: Duration,
    ) -> UpstreamAnswer {
        let Some(time) = budget(deadline, margin) else {
            return UpstreamAnswer::TimedOut;
        };
        let url = format!("{}/push/{}/send", self.base, service.as_str());
        let mut req = self
            .http
            .post(url)
            .timeout(time)
            .header("content-type", "application/json")
            .body(body);
        if let Some(a) = authorization {
            // The inbound parser admits only bytes a header value may hold.
            match reqwest::header::HeaderValue::from_bytes(a) {
                Ok(v) => req = req.header("authorization", v),
                Err(_) => return UpstreamAnswer::Failed,
            }
        }
        let mut resp = match req.send().await {
            Ok(r) => r,
            // A connect timeout is a failure to reach it (502); the deadline is 503.
            Err(e) if e.is_timeout() && !e.is_connect() => return UpstreamAnswer::TimedOut,
            Err(_) => return UpstreamAnswer::Failed,
        };
        let status = resp.status().as_u16();
        let content_type = resp
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .filter(|v| v.len() <= 200)
            .map(str::to_string);
        match read_capped(&mut resp, MAX_UPSTREAM_BODY).await {
            Ok((body, _)) => UpstreamAnswer::Answered {
                status,
                body,
                content_type,
            },
            Err(e) if e.is_timeout() => UpstreamAnswer::TimedOut,
            Err(_) => UpstreamAnswer::Failed,
        }
    }
}

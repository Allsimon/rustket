//! The relay to Rocket.Chat's gateway: the exact body bytes and the server's own
//! `Authorization` header, nothing else of the inbound request.

use crate::decision::{Service, UpstreamAnswer};
use crate::limits::MAX_UPSTREAM_BODY;
use crate::net::read_capped;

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
    ) -> UpstreamAnswer {
        let url = format!("{}/push/{}/send", self.base, service.as_str());
        let mut req = self
            .http
            .post(url)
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
            Err(_) => UpstreamAnswer::Failed,
        }
    }
}

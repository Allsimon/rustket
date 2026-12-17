//! Outbound HTTP: clients that ignore proxy settings and follow no redirect, and
//! bounded reading of answers.

use std::time::Duration;

#[derive(Debug, thiserror::Error)]
#[error("cannot build an HTTP client")]
pub struct ClientBuildError;

/// A client for one kind of peer. No proxy from the environment (a gateway must not
/// send tokens through one), no redirects, no cookies.
pub fn client(connect: Duration, total: Duration) -> Result<reqwest::Client, ClientBuildError> {
    reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(connect)
        .timeout(total)
        .build()
        .map_err(|_| ClientBuildError)
}

/// Reads at most `cap` bytes of an answer's body; the rest is not read.
pub async fn read_capped(
    resp: &mut reqwest::Response,
    cap: usize,
) -> Result<(Vec<u8>, bool), reqwest::Error> {
    let mut out = Vec::new();
    while let Some(chunk) = resp.chunk().await? {
        let room = cap - out.len();
        if chunk.len() > room {
            out.extend_from_slice(&chunk[..room]);
            return Ok((out, true));
        }
        out.extend_from_slice(&chunk);
    }
    Ok((out, false))
}

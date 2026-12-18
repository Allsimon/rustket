//! Outbound HTTP: clients that ignore proxy settings and follow no redirect, the time
//! budget of a call, and bounded reading of answers.

use std::time::Duration;

use tokio::time::Instant;

#[derive(Debug, thiserror::Error)]
#[error("cannot build an HTTP client")]
pub struct ClientBuildError;

/// A client for one kind of peer. No proxy from the environment (a gateway must not
/// send tokens through one), no redirects, no cookies. Each request sets its own
/// timeout from the request's deadline ([`budget`]).
///
/// No automatic decompression, whatever features reqwest was built with: in a
/// workspace build other crates switch them on, and the client would then add an
/// `accept-encoding` header to a relayed request and inflate an answer before it is
/// read with a bound.
pub fn client(connect: Duration) -> Result<reqwest::Client, ClientBuildError> {
    reqwest::Client::builder()
        .no_proxy()
        .no_gzip()
        .no_brotli()
        .no_zstd()
        .no_deflate()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(connect)
        .build()
        .map_err(|_| ClientBuildError)
}

/// What is left until `deadline` less `margin`; `None` when nothing is.
pub fn budget(deadline: Instant, margin: Duration) -> Option<Duration> {
    deadline
        .saturating_duration_since(Instant::now())
        .checked_sub(margin)
        .filter(|d| !d.is_zero())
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

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn budget_leaves_the_margin() {
        let m = Duration::from_millis(500);
        assert!(budget(Instant::now(), m).is_none());
        assert!(budget(Instant::now() + Duration::from_millis(400), m).is_none());
        let b = budget(Instant::now() + Duration::from_secs(2), m).expect("time left");
        assert!(b <= Duration::from_millis(1500) && b > Duration::from_millis(1000));
    }
}

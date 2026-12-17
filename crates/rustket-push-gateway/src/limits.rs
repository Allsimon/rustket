//! Bounds and timeouts. The constants are what the binary uses; tests shorten the
//! durations through [`Limits`].

use std::time::Duration;

/// Largest request head (request line and headers) read from a client.
pub const MAX_HEAD_BYTES: usize = 16 * 1024;
/// Most headers in one request head.
pub const MAX_HEADERS: usize = 64;
/// The request head must arrive within this time.
pub const HEAD_READ_TIMEOUT: Duration = Duration::from_secs(10);
/// Largest request body; a longer one is answered 413.
pub const MAX_BODY_BYTES: usize = 256 * 1024;
/// The request body must arrive within this time.
pub const BODY_READ_TIMEOUT: Duration = Duration::from_secs(10);
/// The whole handling of one push request; then 503.
pub const HANDLING_TIMEOUT: Duration = Duration::from_secs(40);
/// Push requests in work at once; one more is answered 503 without reading its body.
pub const MAX_IN_WORK: usize = 256;
/// Open client connections at once; more are closed at once.
pub const MAX_CONNECTIONS: usize = 1024;
/// Requests in flight may end within this time after a stop signal.
pub const SHUTDOWN_GRACE: Duration = Duration::from_secs(10);

/// Largest push token accepted, in bytes.
pub const MAX_TOKEN_BYTES: usize = 4096;

/// Upstream (Rocket.Chat's gateway): connect and whole-request timeouts.
pub const UPSTREAM_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
pub const UPSTREAM_TIMEOUT: Duration = Duration::from_secs(20);
/// Upstream answer bodies are passed back cut to this size.
pub const MAX_UPSTREAM_BODY: usize = 4 * 1024;

/// Google (token endpoint and FCM): connect and whole-request timeouts.
pub const GOOGLE_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
pub const GOOGLE_TIMEOUT: Duration = Duration::from_secs(15);
/// Google's answers are read up to this size.
pub const MAX_GOOGLE_BODY: usize = 64 * 1024;

/// Token cache entries; the least recently used leaves first.
pub const TOKEN_CACHE_ENTRIES: usize = 100_000;
/// How long a token stays known as not ours, in seconds.
pub const NOT_OURS_TTL_SECS: u64 = 24 * 3600;

/// An access token is used until this many seconds before its end.
pub const ACCESS_TOKEN_MARGIN_SECS: u64 = 300;
/// After a failed refresh, the next attempt waits this many seconds.
pub const REFRESH_PAUSE_SECS: u64 = 5;
/// Lifetime asked for in the JWT assertion, in seconds.
pub const JWT_LIFETIME_SECS: u64 = 3600;
/// Longest access token accepted, in bytes.
pub const MAX_ACCESS_TOKEN_BYTES: usize = 8 * 1024;

/// Firebase data above this many bytes (keys and values) is sent in the short form.
pub const MAX_DATA_BYTES: usize = 3072;
/// In the short form: the longest `host` and `messageId` kept, and the cut of a test
/// push's title.
pub const MAX_SHORT_HOST: usize = 2048;
pub const MAX_SHORT_MESSAGE_ID: usize = 128;
pub const MAX_SHORT_TITLE: usize = 256;

/// Largest service-account file and path-secret file read at start.
pub const MAX_KEY_FILE_BYTES: u64 = 64 * 1024;
pub const MAX_SECRET_FILE_BYTES: u64 = 4 * 1024;

/// The durations and counts the service runs with.
#[derive(Clone, Debug)]
pub struct Limits {
    pub head_read_timeout: Duration,
    pub body_read_timeout: Duration,
    pub handling_timeout: Duration,
    pub max_in_work: usize,
    pub max_connections: usize,
    pub shutdown_grace: Duration,
    pub upstream_connect_timeout: Duration,
    pub upstream_timeout: Duration,
    pub google_connect_timeout: Duration,
    pub google_timeout: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            head_read_timeout: HEAD_READ_TIMEOUT,
            body_read_timeout: BODY_READ_TIMEOUT,
            handling_timeout: HANDLING_TIMEOUT,
            max_in_work: MAX_IN_WORK,
            max_connections: MAX_CONNECTIONS,
            shutdown_grace: SHUTDOWN_GRACE,
            upstream_connect_timeout: UPSTREAM_CONNECT_TIMEOUT,
            upstream_timeout: UPSTREAM_TIMEOUT,
            google_connect_timeout: GOOGLE_CONNECT_TIMEOUT,
            google_timeout: GOOGLE_TIMEOUT,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constants_are_as_specified() {
        assert_eq!(MAX_BODY_BYTES, 262_144);
        assert_eq!(HEAD_READ_TIMEOUT, Duration::from_secs(10));
        assert_eq!(BODY_READ_TIMEOUT, Duration::from_secs(10));
        assert_eq!(HANDLING_TIMEOUT, Duration::from_secs(40));
        assert_eq!(MAX_IN_WORK, 256);
        assert_eq!(SHUTDOWN_GRACE, Duration::from_secs(10));
        assert_eq!(MAX_TOKEN_BYTES, 4096);
        assert_eq!(UPSTREAM_CONNECT_TIMEOUT, Duration::from_secs(5));
        assert_eq!(UPSTREAM_TIMEOUT, Duration::from_secs(20));
        assert_eq!(MAX_UPSTREAM_BODY, 4096);
        assert_eq!(GOOGLE_CONNECT_TIMEOUT, Duration::from_secs(5));
        assert_eq!(GOOGLE_TIMEOUT, Duration::from_secs(15));
        assert_eq!(MAX_GOOGLE_BODY, 65_536);
        assert_eq!(TOKEN_CACHE_ENTRIES, 100_000);
        assert_eq!(NOT_OURS_TTL_SECS, 86_400);
        assert_eq!(ACCESS_TOKEN_MARGIN_SECS, 300);
        assert_eq!(REFRESH_PAUSE_SECS, 5);
        assert_eq!(MAX_ACCESS_TOKEN_BYTES, 8192);
        assert_eq!(MAX_DATA_BYTES, 3072);
        assert_eq!(MAX_KEY_FILE_BYTES, 65_536);
        let d = Limits::default();
        assert_eq!(d.max_in_work, MAX_IN_WORK);
        assert_eq!(d.handling_timeout, HANDLING_TIMEOUT);
    }
}

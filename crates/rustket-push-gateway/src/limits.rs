//! Bounds and timeouts. The constants are what the binary uses; tests shorten the
//! durations through [`Limits`].

use std::time::Duration;

/// Largest request head (request line and headers) read from a client.
pub const MAX_HEAD_BYTES: usize = 16 * 1024;
/// Most headers in one request head.
pub const MAX_HEADERS: usize = 64;
/// The request head must arrive within this time (Rocket.Chat writes it at once).
pub const HEAD_READ_TIMEOUT: Duration = Duration::from_secs(5);
/// Largest request body; a longer one is answered 413.
pub const MAX_BODY_BYTES: usize = 64 * 1024;
/// The request body must arrive within this time (and within the request's deadline).
pub const BODY_READ_TIMEOUT: Duration = Duration::from_secs(10);
/// Every push request is answered within this time from the end of its head.
/// Rocket.Chat's fetch gives up after 20 s and never retries a failed fetch, so an
/// answer must come well before that; at the deadline the answer is 503 (retried).
pub const REQUEST_DEADLINE: Duration = Duration::from_secs(15);
/// An outbound call gets what is left of the deadline less this margin.
pub const OUTBOUND_MARGIN: Duration = Duration::from_millis(500);
/// The classification of a token not in the cache (the wait for an access token and
/// the probe) takes at most this long; then the token counts as unknown and the
/// request is relayed as unsure.
pub const CLASSIFY_BUDGET: Duration = Duration::from_secs(7);
/// The classification also ends this long before the request's deadline, so that the
/// relay that may follow it keeps at least this much.
pub const RELAY_RESERVE: Duration = Duration::from_secs(7);
/// Connect timeout of every outbound call.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
/// Push requests in work at once; one more is answered 503 without reading its body.
pub const MAX_IN_WORK: usize = 256;
/// Firebase probes in flight at once; beyond it a request is relayed as unsure.
pub const MAX_PROBES_IN_FLIGHT: usize = 32;
/// Open client connections at once; a further one waits in the kernel's backlog.
pub const MAX_CONNECTIONS: usize = 1024;
/// After a stop signal, requests in work may end for this long (each ends by its own
/// deadline); whatever is still open then is answered 503.
pub const SHUTDOWN_GRACE: Duration = Duration::from_secs(15 + 3);
/// Writing an answer may take at most this long.
pub const ANSWER_WRITE_TIMEOUT: Duration = Duration::from_secs(5);
/// After an answer, unread request bytes are drained for at most this long, so that
/// closing the socket does not reset the connection before the client read the answer.
pub const LINGER: Duration = Duration::from_secs(1);

/// Largest push token accepted, in bytes.
pub const MAX_TOKEN_BYTES: usize = 4096;

/// Upstream answer bodies are passed back cut to this size.
pub const MAX_UPSTREAM_BODY: usize = 4 * 1024;
/// Google's answers are read up to this size.
pub const MAX_GOOGLE_BODY: usize = 64 * 1024;

/// Token cache entries; the least recently used leaves first.
pub const TOKEN_CACHE_ENTRIES: usize = 100_000;
/// How long a token stays known as not ours, in seconds.
pub const NOT_OURS_TTL_SECS: u64 = 24 * 3600;

/// An access token is used until this many seconds before its end (at most half
/// its lifetime).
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
/// `options.userId` longer than this is not passed on as the `userId` data key.
pub const MAX_USER_ID: usize = 128;

/// Largest service-account file and path-secret file read at start.
pub const MAX_KEY_FILE_BYTES: u64 = 64 * 1024;
pub const MAX_SECRET_FILE_BYTES: u64 = 4 * 1024;

/// The counts of tokens classified ours and not ours are logged at most this often.
pub const CLASSIFICATION_REPORT_SECS: u64 = 3600;
/// Refused connections and accept failures are logged at most this often.
pub const REFUSAL_REPORT_SECS: u64 = 60;
/// An upstream 401 or 5xx is logged at most this often per status.
pub const UPSTREAM_STATUS_REPORT_SECS: u64 = 60;

/// The durations and counts the service runs with.
#[derive(Clone, Debug)]
pub struct Limits {
    pub head_read_timeout: Duration,
    pub body_read_timeout: Duration,
    pub request_deadline: Duration,
    pub outbound_margin: Duration,
    pub classify_budget: Duration,
    pub relay_reserve: Duration,
    pub connect_timeout: Duration,
    pub max_in_work: usize,
    pub max_probes: usize,
    pub max_connections: usize,
    pub shutdown_grace: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            head_read_timeout: HEAD_READ_TIMEOUT,
            body_read_timeout: BODY_READ_TIMEOUT,
            request_deadline: REQUEST_DEADLINE,
            outbound_margin: OUTBOUND_MARGIN,
            classify_budget: CLASSIFY_BUDGET,
            relay_reserve: RELAY_RESERVE,
            connect_timeout: CONNECT_TIMEOUT,
            max_in_work: MAX_IN_WORK,
            max_probes: MAX_PROBES_IN_FLIGHT,
            max_connections: MAX_CONNECTIONS,
            shutdown_grace: SHUTDOWN_GRACE,
        }
    }
}

impl Limits {
    /// How long one access-token refresh may run: the whole request deadline less the
    /// margin, whoever started it (the one outbound call with its own bound).
    pub fn refresh_bound(&self) -> Duration {
        self.request_deadline.saturating_sub(self.outbound_margin)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Rocket.Chat gives up after 20 s without a retry.
    const _: () = assert!(REQUEST_DEADLINE.as_secs() < 20);

    #[test]
    fn constants_are_as_specified() {
        assert_eq!(MAX_BODY_BYTES, 65_536);
        assert_eq!(HEAD_READ_TIMEOUT, Duration::from_secs(5));
        assert_eq!(BODY_READ_TIMEOUT, Duration::from_secs(10));
        assert_eq!(REQUEST_DEADLINE, Duration::from_secs(15));
        assert_eq!(OUTBOUND_MARGIN, Duration::from_millis(500));
        assert_eq!(CONNECT_TIMEOUT, Duration::from_secs(3));
        assert_eq!(SHUTDOWN_GRACE, REQUEST_DEADLINE + Duration::from_secs(3));
        assert_eq!(MAX_IN_WORK, 256);
        assert_eq!(MAX_PROBES_IN_FLIGHT, 32);
        assert_eq!(MAX_TOKEN_BYTES, 4096);
        assert_eq!(MAX_UPSTREAM_BODY, 4096);
        assert_eq!(MAX_GOOGLE_BODY, 65_536);
        assert_eq!(TOKEN_CACHE_ENTRIES, 100_000);
        assert_eq!(NOT_OURS_TTL_SECS, 86_400);
        assert_eq!(ACCESS_TOKEN_MARGIN_SECS, 300);
        assert_eq!(REFRESH_PAUSE_SECS, 5);
        assert_eq!(MAX_ACCESS_TOKEN_BYTES, 8192);
        assert_eq!(MAX_DATA_BYTES, 3072);
        assert_eq!(MAX_KEY_FILE_BYTES, 65_536);
        assert_eq!(CLASSIFICATION_REPORT_SECS, 3600);
        assert_eq!(UPSTREAM_STATUS_REPORT_SECS, 60);
        assert_eq!(CLASSIFY_BUDGET, Duration::from_secs(7));
        assert_eq!(RELAY_RESERVE, Duration::from_secs(7));
        assert!(CLASSIFY_BUDGET + RELAY_RESERVE <= REQUEST_DEADLINE);
        assert_eq!(
            Limits::default().refresh_bound(),
            Duration::from_millis(14_500)
        );
        let d = Limits::default();
        assert_eq!(d.max_in_work, MAX_IN_WORK);
        assert_eq!(d.request_deadline, REQUEST_DEADLINE);
        assert_eq!(d.shutdown_grace, SHUTDOWN_GRACE);
        assert_eq!(d.head_read_timeout, HEAD_READ_TIMEOUT);
        assert_eq!(d.connect_timeout, CONNECT_TIMEOUT);
        assert_eq!(d.max_probes, MAX_PROBES_IN_FLIGHT);
    }
}

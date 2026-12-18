//! Where a request goes, and what the server is answered.
//!
//! The answer 406 makes Rocket.Chat delete the push token. A [`Reply`] can carry 406
//! only through two functions: [`send_reply`] for a token cached ours that Firebase
//! reported `UNREGISTERED` on a real send, and [`relay_reply`] when the relay was made
//! on [`RelayBasis::Foreign`]. Every other reply is built from a fixed status that is
//! not 406.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Service {
    Gcm,
    Apn,
}

impl Service {
    pub fn as_str(self) -> &'static str {
        match self {
            Service::Gcm => "gcm",
            Service::Apn => "apn",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    /// Forward to Rocket.Chat's gateway; the token is not ours.
    Relay,
    /// Ask Firebase whether the token is ours (through the cache) and send it there.
    Firebase,
}

/// The one decision of where a request goes when Firebase is configured.
///
/// Every `apn` request is relayed: the sender for Apple comes with the iOS app, and
/// then an `apn` request whose `topic` is our app is routed to it here.
pub fn route(service: Service, _token: &str) -> Route {
    match service {
        Service::Gcm => Route::Firebase,
        Service::Apn => Route::Relay,
    }
}

/// An answer to the Rocket.Chat server. Its `Debug` shows the status and the body's
/// length only: a relayed body may echo a token.
#[derive(Clone, PartialEq, Eq)]
pub struct Reply {
    status: u16,
    body: Vec<u8>,
    content_type: Option<String>,
}

impl std::fmt::Debug for Reply {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Reply")
            .field("status", &self.status)
            .field("body_len", &self.body.len())
            .finish_non_exhaustive()
    }
}

impl Reply {
    fn fixed(status: Fixed) -> Self {
        Self {
            status: status as u16,
            body: Vec::new(),
            content_type: None,
        }
    }

    pub fn status(&self) -> u16 {
        self.status
    }

    pub fn body(&self) -> &[u8] {
        &self.body
    }

    pub fn content_type(&self) -> Option<&str> {
        self.content_type.as_deref()
    }

    pub fn ok_text(text: &'static str) -> Self {
        Self {
            status: 200,
            body: text.as_bytes().to_vec(),
            content_type: Some("text/plain".into()),
        }
    }

    pub fn fixed_status(status: Fixed) -> Self {
        Self::fixed(status)
    }
}

/// Statuses the gateway answers by itself. 406 is deliberately not among them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u16)]
pub enum Fixed {
    Ok = 200,
    BadRequest = 400,
    Unauthorized = 401,
    NotFound = 404,
    MethodNotAllowed = 405,
    RequestTimeout = 408,
    LengthRequired = 411,
    PayloadTooLarge = 413,
    Unprocessable = 422,
    HeadersTooLarge = 431,
    BadGateway = 502,
    Unavailable = 503,
}

/// Why a relay is being made; it decides whether an upstream 406 may pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RelayBasis {
    /// The token is not ours: relay-only mode, a token cached (or just probed) as not
    /// ours, or an `apn` request. Upstream's 406 passes.
    Foreign,
    /// The probe could not find out. Upstream's 406 becomes 503.
    Unsure,
}

/// What came back from Rocket.Chat's gateway.
pub enum UpstreamAnswer {
    Answered {
        status: u16,
        /// Already cut to the upstream body limit.
        body: Vec<u8>,
        content_type: Option<String>,
    },
    /// A network error or an answer that is not HTTP.
    Failed,
    /// The request's deadline left no time, or ran out.
    TimedOut,
}

impl std::fmt::Debug for UpstreamAnswer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            UpstreamAnswer::Answered { status, body, .. } => f
                .debug_struct("Answered")
                .field("status", status)
                .field("body_len", &body.len())
                .finish_non_exhaustive(),
            UpstreamAnswer::Failed => f.write_str("Failed"),
            UpstreamAnswer::TimedOut => f.write_str("TimedOut"),
        }
    }
}

/// The answer for a relayed request. A status Rocket.Chat cannot use (outside
/// 200..=599, or a redirect, which its fetch would follow without a `Location`)
/// becomes 502, which it retries.
pub fn relay_reply(answer: UpstreamAnswer, basis: RelayBasis) -> Reply {
    match answer {
        UpstreamAnswer::Failed => Reply::fixed(Fixed::BadGateway),
        UpstreamAnswer::TimedOut => Reply::fixed(Fixed::Unavailable),
        UpstreamAnswer::Answered { status, .. }
            if !(200..=599).contains(&status) || (300..400).contains(&status) =>
        {
            Reply::fixed(Fixed::BadGateway)
        }
        UpstreamAnswer::Answered { status: 406, .. } if basis == RelayBasis::Unsure => {
            Reply::fixed(Fixed::Unavailable)
        }
        UpstreamAnswer::Answered {
            status,
            body,
            content_type,
        } => Reply {
            status,
            body,
            content_type,
        },
    }
}

/// Why a Firebase call did not give a clear answer (named in logs).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FailKind {
    QuotaExceeded,
    Unavailable,
    Internal,
    ThirdPartyAuth,
    Unauthorized,
    Forbidden,
    OtherCode,
    Unreadable,
    Network,
    Timeout,
    NoAccessToken,
    TooLarge,
    /// Too many probes in flight.
    ProbeBudget,
}

impl FailKind {
    pub fn as_str(self) -> &'static str {
        match self {
            FailKind::QuotaExceeded => "QUOTA_EXCEEDED",
            FailKind::Unavailable => "UNAVAILABLE",
            FailKind::Internal => "INTERNAL",
            FailKind::ThirdPartyAuth => "THIRD_PARTY_AUTH_ERROR",
            FailKind::Unauthorized => "http-401",
            FailKind::Forbidden => "http-403",
            FailKind::OtherCode => "other-error",
            FailKind::Unreadable => "unreadable-answer",
            FailKind::Network => "network-error",
            FailKind::Timeout => "timeout",
            FailKind::NoAccessToken => "no-access-token",
            FailKind::TooLarge => "message-too-large",
            FailKind::ProbeBudget => "probe-budget",
        }
    }
}

/// The outcome of one `messages:send` call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SendOutcome {
    Sent,
    Unregistered,
    SenderIdMismatch,
    InvalidArgument,
    Failed(FailKind),
}

impl SendOutcome {
    /// The `FcmError` code of a token-is-not-ours answer.
    pub fn not_ours_code(self) -> Option<&'static str> {
        match self {
            SendOutcome::Unregistered => Some("UNREGISTERED"),
            SendOutcome::SenderIdMismatch => Some("SENDER_ID_MISMATCH"),
            SendOutcome::InvalidArgument => Some("INVALID_ARGUMENT"),
            _ => None,
        }
    }
}

/// The answer for a real send of a token cached ours.
pub fn send_reply(outcome: SendOutcome) -> Reply {
    match outcome {
        SendOutcome::Sent => Reply::fixed(Fixed::Ok),
        // Ours and dead: the server deletes the token.
        SendOutcome::Unregistered => Reply {
            status: 406,
            body: Vec::new(),
            content_type: None,
        },
        SendOutcome::SenderIdMismatch => Reply::fixed(Fixed::Unavailable),
        SendOutcome::InvalidArgument => Reply::fixed(Fixed::Unprocessable),
        SendOutcome::Failed(_) => Reply::fixed(Fixed::Unavailable),
    }
}

/// What a probe (`validate_only`) says about a token.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProbeVerdict {
    Ours,
    NotOurs,
    Unknown(FailKind),
}

pub fn probe_verdict(outcome: SendOutcome) -> ProbeVerdict {
    match outcome {
        SendOutcome::Sent => ProbeVerdict::Ours,
        // The probe's message is constant, so only the token can be wrong.
        SendOutcome::Unregistered
        | SendOutcome::SenderIdMismatch
        | SendOutcome::InvalidArgument => ProbeVerdict::NotOurs,
        SendOutcome::Failed(k) => ProbeVerdict::Unknown(k),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answered(status: u16) -> UpstreamAnswer {
        UpstreamAnswer::Answered {
            status,
            body: b"x".to_vec(),
            content_type: None,
        }
    }

    #[test]
    fn unusable_upstream_statuses_become_502() {
        for s in [101, 199, 301, 302, 307, 399, 600, 999] {
            for basis in [RelayBasis::Foreign, RelayBasis::Unsure] {
                assert_eq!(relay_reply(answered(s), basis).status(), 502, "{s}");
            }
        }
        assert_eq!(
            relay_reply(UpstreamAnswer::TimedOut, RelayBasis::Foreign).status(),
            503
        );
    }

    #[test]
    fn debug_shows_no_body() {
        let r = relay_reply(
            UpstreamAnswer::Answered {
                status: 500,
                body: b"echo TOKENMARKER".to_vec(),
                content_type: None,
            },
            RelayBasis::Foreign,
        );
        assert!(!format!("{r:?}").contains("TOKENMARKER"));
        let a = UpstreamAnswer::Answered {
            status: 500,
            body: b"echo TOKENMARKER".to_vec(),
            content_type: None,
        };
        assert!(!format!("{a:?}").contains("TOKENMARKER"));
    }

    #[test]
    fn upstream_answers_pass_on_foreign_basis() {
        for s in [200, 401, 406, 422, 500, 599] {
            assert_eq!(relay_reply(answered(s), RelayBasis::Foreign).status(), s);
        }
        assert_eq!(
            relay_reply(UpstreamAnswer::Failed, RelayBasis::Foreign).status(),
            502
        );
    }

    #[test]
    fn unsure_relay_never_answers_406() {
        for s in [200, 401, 406, 422, 500] {
            let r = relay_reply(answered(s), RelayBasis::Unsure);
            assert_ne!(r.status(), 406);
            if s != 406 {
                assert_eq!(r.status(), s);
            }
        }
    }

    #[test]
    fn send_replies() {
        assert_eq!(send_reply(SendOutcome::Sent).status(), 200);
        assert_eq!(send_reply(SendOutcome::Unregistered).status(), 406);
        assert_eq!(send_reply(SendOutcome::SenderIdMismatch).status(), 503);
        assert_eq!(send_reply(SendOutcome::InvalidArgument).status(), 422);
        assert_eq!(
            send_reply(SendOutcome::Failed(FailKind::Timeout)).status(),
            503
        );
    }

    #[test]
    fn apn_is_relayed_gcm_goes_to_firebase() {
        assert_eq!(route(Service::Apn, "t"), Route::Relay);
        assert_eq!(route(Service::Gcm, "t"), Route::Firebase);
    }
}

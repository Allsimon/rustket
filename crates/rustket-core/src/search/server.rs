//! What drives the server part of a [`SearchRun`], shared by the desktop's
//! search view and the mobile facade: the provider's lookup state and the
//! backend it picks, the set-up of a run from a parsed query, what a failed
//! request notes on the run, and the request of one [`Target`]. How a
//! failed request counts for the run's pacing is
//! [`crate::inbox::load::load_failure`].

use std::collections::HashSet;
use std::time::{Duration, Instant};

use rocketchat::models::{Message, SearchProvider};
use rocketchat::{Error, RestClient};

use super::query::SearchQuery;
use super::run::{
    Backend, GLOBAL_LIMIT, PER_ROOM_LIMIT, SearchRun, Target, resolve_rooms, rooms_to_search,
};
use crate::workspace::Workspace;

/// First wait before a failed provider lookup is retried; it doubles with
/// each failure in a row.
pub const PROVIDER_RETRY: Duration = Duration::from_secs(30);
/// Longest wait between two provider lookups.
pub const PROVIDER_RETRY_MAX: Duration = Duration::from_secs(600);

/// The server's search provider as far as it is known (per session).
#[derive(Debug, Clone, Default, PartialEq)]
pub enum Provider {
    #[default]
    Unknown,
    /// The lookup is running; `failures`: lookups failed in a row before
    /// it (a retry keeps counting for the back-off).
    Loading {
        failures: u32,
    },
    Known(Option<SearchProvider>),
    /// `rocketchatSearch.getProvider` failed (`failures` times in a row):
    /// `chat.search` per room meanwhile, asked again from `retry_at`.
    Failed {
        failures: u32,
        retry_at: Instant,
    },
}

impl Provider {
    /// The lookup should be (re)started at `now`.
    pub fn due(&self, now: Instant) -> bool {
        match self {
            Provider::Unknown => true,
            Provider::Failed { retry_at, .. } => *retry_at <= now,
            Provider::Loading { .. } | Provider::Known(_) => false,
        }
    }

    /// The state while a lookup started from this one runs.
    pub fn loading(&self) -> Provider {
        let failures = match self {
            Provider::Failed { failures, .. } | Provider::Loading { failures } => *failures,
            Provider::Unknown | Provider::Known(_) => 0,
        };
        Provider::Loading { failures }
    }

    /// The state after a failed lookup: retried after a back-off
    /// ([`PROVIDER_RETRY`] doubling up to [`PROVIDER_RETRY_MAX`]), or the
    /// server's rate-limit wait if longer.
    pub fn failed(&self, now: Instant, wait: Option<Duration>) -> Provider {
        let failures = match self {
            Provider::Failed { failures, .. } | Provider::Loading { failures } => failures + 1,
            Provider::Unknown | Provider::Known(_) => 1,
        };
        let backoff =
            Duration::from_secs(PROVIDER_RETRY.as_secs() << failures.saturating_sub(1).min(5))
                .min(PROVIDER_RETRY_MAX);
        Provider::Failed {
            failures,
            retry_at: now + wait.map_or(backoff, |w| w.max(backoff)),
        }
    }
}

/// The backend for the provider the server reported (`None`: not known
/// yet).
pub fn backend(p: &Provider) -> Option<Backend> {
    match p {
        Provider::Known(Some(p)) if p.global_search() => Some(Backend::Global),
        Provider::Known(Some(p)) if p.is_default() => Some(Backend::Provider),
        // Another provider, none, or the lookup failed (asked again
        // later): `chat.search` parses the default operators whatever is
        // active.
        // A retry after a failure keeps to `chat.search` meanwhile.
        Provider::Known(_) | Provider::Failed { .. } => Some(Backend::ChatSearch),
        Provider::Loading { failures } if *failures > 0 => Some(Backend::ChatSearch),
        Provider::Unknown | Provider::Loading { .. } => None,
    }
}

/// What a run for a parsed (non-empty) query searches on the server, before
/// it becomes a [`SearchRun`] ([`Self::into_run`]).
pub struct RunPlan {
    /// The `in:` rooms resolved to ids (`None`: no `in:` filter). The local
    /// search keeps to them too.
    pub only: Option<HashSet<String>>,
    /// Non-encrypted rooms to ask, most recently active first (none when
    /// the server cannot run the query).
    pub rooms: Vec<String>,
    /// Encrypted rooms left out (the server holds ciphertext).
    pub encrypted: usize,
    /// Ask `rooms` one by one even when the server searches every room at
    /// once (an `in:` filter, or nothing to ask).
    pub rooms_only: bool,
    /// The query as the server is asked it, `me` as the user.
    pub server_query: String,
}

impl RunPlan {
    pub fn new(ws: &Workspace, q: &SearchQuery) -> Self {
        let only = (!q.rooms.is_empty()).then(|| resolve_rooms(ws, &q.rooms));
        let (plain, encrypted) = rooms_to_search(ws, only.as_ref());
        // A regex the server cannot run finds nothing there: not asked.
        let (plain, rooms_only) = if q.regex_unsupported() {
            (Vec::new(), true)
        } else {
            (plain, only.is_some())
        };
        Self {
            only,
            rooms: plain,
            encrypted: encrypted.len(),
            rooms_only,
            server_query: q.server_query_as(ws.username()),
        }
    }

    /// The run `id`, its server part waiting for the backend
    /// ([`SearchRun::start_server`]), and the `in:` rooms.
    pub fn into_run(self, id: u64) -> (SearchRun, Option<HashSet<String>>) {
        let run = SearchRun::deferred(
            id,
            self.server_query,
            self.rooms,
            self.encrypted,
            self.rooms_only,
        );
        (run, self.only)
    }
}

/// Notes on `run` what a failed request of it says to the user.
pub fn note_failure(run: &mut SearchRun, e: &Error) {
    if matches!(e, Error::BodyTooLarge) {
        run.too_large = true;
    }
}

/// Asks the server for `target` of a run with backend `backend` and server
/// query `query`: `rocketchatSearch.search` server-wide or per room, or
/// `chat.search` per room.
pub async fn fetch(
    rest: &RestClient,
    backend: Backend,
    target: &Target,
    query: &str,
) -> rocketchat::Result<Vec<Message>> {
    match (target, backend) {
        (Target::All, _) => rest.provider_search(query, None, GLOBAL_LIMIT).await,
        (Target::Room(r), Backend::ChatSearch) => {
            rest.search_messages(r, query, 0, u64::from(PER_ROOM_LIMIT))
                .await
        }
        (Target::Room(r), _) => rest.provider_search(query, Some(r), PER_ROOM_LIMIT).await,
    }
}

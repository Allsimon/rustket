//! Message search across the rooms of one server: the query language
//! ([`query`]), local matching and highlighting ([`matcher`]), the paced
//! fan-out with merged results ([`run`]) and what drives its server part
//! ([`server`]). Nothing here is stored.

pub mod matcher;
pub mod query;
pub mod run;
pub mod server;

#[cfg(test)]
mod tests;

pub use matcher::{LocalMatcher, MatchCtx, highlight, snippet};
pub use query::{Has, SearchQuery, format_date, parse_date};
pub use run::{
    Backend, GLOBAL_LIMIT, Hit, Next, Origin, PER_ROOM_LIMIT, Pacing, SearchRun, Target,
    resolve_rooms, rooms_to_search,
};
pub use server::{Provider, RunPlan, backend, fetch, note_failure};

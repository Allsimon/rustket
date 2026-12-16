//! Helpers of the search tests (`tests/search.rs`): the mock's `chat.search`
//! route, whose answers a test scripts one by one, the fixtures captured
//! from the dev server, and `Room.search`.

use std::sync::Arc;

use rustket_ffi::{FfiError, Room, SearchPage};
use serde_json::{Value, json};

use super::find::Scripted;
use super::mock_rc::{MockRc, Reply};
use super::rooms::{call, message};

pub const SEARCH_PATH: &str = "/api/v1/chat.search";

/// The room id of the captured fixtures (`chat_search.json`).
const CAPTURED_RID: &str = "6b213cbec303b7948fab6f23";
/// The thread parent of `chat_search.json` (alice's "hello **zebra** one").
pub const CAPTURED_PARENT: &str = "ni2uuNyH9JojXDGaB";
/// The thread reply of `chat_search.json` ("zebra in thread").
pub const CAPTURED_REPLY: &str = "TmWfSKQjRGs4WLgSn";

/// A fixture of `crates/rustket-ffi/tests/fixtures/f7b/` (captured from the
/// dev server as `alice`, whose id is the mock's `UID`).
pub fn fixture(name: &str) -> String {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/f7b")
        .join(name);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("fixture {}: {e}", path.display()))
}

/// The captured `chat.search` page (two hits, a thread parent and its
/// reply), its room id replaced by `rid`.
pub fn captured_page(rid: &str) -> Reply {
    Reply::raw(
        200,
        "application/json",
        fixture("chat_search.json").replace(CAPTURED_RID, rid),
    )
}

/// A `chat.search` answer of `messages`.
pub fn page_of(messages: Vec<Value>) -> Reply {
    Reply::json(200, json!({"messages": messages, "success": true}))
}

/// `n` messages of `rid` from bob, newest first, ids `{prefix}-{i}`.
pub fn found(rid: &str, prefix: &str, n: usize, t0: i64) -> Vec<Value> {
    (0..n)
        .rev()
        .map(|i| {
            message(
                rid,
                &format!("{prefix}-{i:05}"),
                t0 + i as i64 * 1000,
                ("u-bob", "bob"),
                &format!("found {i}"),
            )
        })
        .collect()
}

/// Installs the `chat.search` route on `mock`: an empty page unless a test
/// queued its answers.
pub fn install(mock: &MockRc) -> Arc<Scripted> {
    Scripted::install(mock, "GET", SEARCH_PATH, page_of(Vec::new()))
}

/// The `(searchText, offset, roomId)` of every `chat.search` request so far.
pub fn searches(mock: &MockRc) -> Vec<(String, String, String)> {
    mock.requests_to("GET", SEARCH_PATH)
        .iter()
        .map(|r| {
            let p = |k: &str| r.query_param(k).unwrap_or_default();
            (p("searchText"), p("offset"), p("roomId"))
        })
        .collect()
}

/// `Room.search(text, offset)`.
pub fn search(room: &Arc<Room>, text: &str, offset: u32) -> Result<SearchPage, FfiError> {
    let (r, text) = (room.clone(), text.to_owned());
    call("search", async move { r.search(text, offset).await })
}

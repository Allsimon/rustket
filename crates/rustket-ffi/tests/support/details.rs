//! Helpers of the room details tests (`tests/details.rs`,
//! `tests/room_actions.rs`): the mock's routes of the members, message
//! lists, files, `users.info`, room roles and the room actions, whose
//! answers a test scripts one by one, the fixtures captured from the dev
//! server, and the calls of the details slice.

use std::sync::Arc;

use rustket_ffi::{
    Account, FfiError, FileKind, FilesPage, FilesQuery, MembersPage, MembersQuery, MessageListKind,
    Room, RoomDetails, SearchPage, UserCard, UserRef,
};
use serde_json::{Value, json};

use super::find::Scripted;
use super::mock_rc::{MockRc, Reply};
use super::rooms::call;

pub const MEMBERS_PATH: &str = "/api/v1/rooms.membersOrderedByRole";
pub const IM_MEMBERS_PATH: &str = "/api/v1/im.members";
pub const PINNED_PATH: &str = "/api/v1/chat.getPinnedMessages";
pub const STARRED_PATH: &str = "/api/v1/chat.getStarredMessages";
pub const MENTIONED_PATH: &str = "/api/v1/chat.getMentionedMessages";
pub const CHANNEL_FILES_PATH: &str = "/api/v1/channels.files";
pub const GROUP_FILES_PATH: &str = "/api/v1/groups.files";
pub const IM_FILES_PATH: &str = "/api/v1/im.files";
pub const USERS_INFO_PATH: &str = "/api/v1/users.info";
pub const CHANNEL_ROLES_PATH: &str = "/api/v1/channels.roles";
pub const GROUP_ROLES_PATH: &str = "/api/v1/groups.roles";
pub const FAVORITE_PATH: &str = "/api/v1/rooms.favorite";
pub const HIDE_PATH: &str = "/api/v1/rooms.hide";
pub const LEAVE_PATH: &str = "/api/v1/rooms.leave";

/// The room id of the captured fixtures (`f8/*.json`).
pub const CAPTURED_RID: &str = "6b217536c303b7948fab7814";
/// Bob's id on the dev server (`users_info.json`, `members.json`).
pub const CAPTURED_BOB: &str = "SLiu9igvh94B9T9Xu";
/// The captured pinned (and starred) message: alice's "pin me".
pub const CAPTURED_PINNED: &str = "DTxhRCY8BTrz97KRu";
/// The captured message that mentions alice: bob's "hi @alice".
pub const CAPTURED_MENTION: &str = "bgYwzpGtmkpnyoSTo";
/// The captured file (`files.json`): alice's `note.txt`.
pub const CAPTURED_FILE: &str = "6b217536c303b7948fab781d";

/// A fixture of `crates/rustket-ffi/tests/fixtures/f8/` (captured from the
/// dev server as `alice`, whose id is the mock's `UID`), its room id
/// replaced by `rid`.
pub fn fixture(name: &str, rid: &str) -> String {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/f8")
        .join(name);
    std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("fixture {}: {e}", path.display()))
        .replace(CAPTURED_RID, rid)
}

pub fn captured(name: &str, rid: &str) -> Reply {
    Reply::raw(200, "application/json", fixture(name, rid))
}

/// A paged answer of `items` under `key`.
pub fn page(key: &str, items: Vec<Value>) -> Reply {
    let n = items.len();
    Reply::json(
        200,
        json!({key: items, "count": n, "offset": 0, "total": n, "success": true}),
    )
}

/// The routes of this slice, each an empty page (or bob's record, or no
/// room roles) unless a test queued its answers.
pub struct DetailsRoutes {
    pub members: Arc<Scripted>,
    pub im_members: Arc<Scripted>,
    pub pinned: Arc<Scripted>,
    pub starred: Arc<Scripted>,
    pub mentioned: Arc<Scripted>,
    pub channel_files: Arc<Scripted>,
    pub group_files: Arc<Scripted>,
    pub im_files: Arc<Scripted>,
    pub users_info: Arc<Scripted>,
    pub channel_roles: Arc<Scripted>,
    pub group_roles: Arc<Scripted>,
}

impl DetailsRoutes {
    pub fn install(mock: &MockRc) -> Self {
        let get = |path: &str, default: Reply| Scripted::install(mock, "GET", path, default);
        let roles = || Reply::json(200, json!({"roles": [], "success": true}));
        Self {
            members: get(MEMBERS_PATH, page("members", Vec::new())),
            im_members: get(IM_MEMBERS_PATH, page("members", Vec::new())),
            pinned: get(PINNED_PATH, page("messages", Vec::new())),
            starred: get(STARRED_PATH, page("messages", Vec::new())),
            mentioned: get(MENTIONED_PATH, page("messages", Vec::new())),
            channel_files: get(CHANNEL_FILES_PATH, page("files", Vec::new())),
            group_files: get(GROUP_FILES_PATH, page("files", Vec::new())),
            im_files: get(IM_FILES_PATH, page("files", Vec::new())),
            users_info: get(USERS_INFO_PATH, captured("users_info.json", "")),
            channel_roles: get(CHANNEL_ROLES_PATH, roles()),
            group_roles: get(GROUP_ROLES_PATH, roles()),
        }
    }
}

/// The routes of the room actions, each `{"success": true}` unless a test
/// queued its answers.
pub struct ActionRoutes {
    pub favorite: Arc<Scripted>,
    pub hide: Arc<Scripted>,
    pub leave: Arc<Scripted>,
}

impl ActionRoutes {
    pub fn install(mock: &MockRc) -> Self {
        let post = |path: &str| {
            Scripted::install(
                mock,
                "POST",
                path,
                Reply::json(200, json!({"success": true})),
            )
        };
        Self {
            favorite: post(FAVORITE_PATH),
            hide: post(HIDE_PATH),
            leave: post(LEAVE_PATH),
        }
    }
}

/// A refusal of the dev server captured in `f8/<name>`, with status 400.
pub fn refusal(name: &str) -> Reply {
    Reply::raw(400, "application/json", fixture(name, ""))
}

pub fn set_favorite(room: &Arc<Room>, on: bool) -> Result<(), FfiError> {
    let r = room.clone();
    call("set_favorite", async move { r.set_favorite(on).await })
}

pub fn hide(room: &Arc<Room>) -> Result<(), FfiError> {
    let r = room.clone();
    call("hide", async move { r.hide().await })
}

pub fn leave(room: &Arc<Room>) -> Result<(), FfiError> {
    let r = room.clone();
    call("leave", async move { r.leave().await })
}

/// The requests to `path` so far.
pub fn asked(mock: &MockRc, path: &str) -> usize {
    mock.requests_to("GET", path).len()
}

/// The POST requests to `path` so far.
pub fn posted(mock: &MockRc, path: &str) -> usize {
    mock.requests_to("POST", path).len()
}

/// Query parameter `key` of the last request to `path`.
pub fn last_param(mock: &MockRc, path: &str, key: &str) -> Option<String> {
    mock.requests_to("GET", path)
        .last()
        .and_then(|r| r.query_param(key))
}

pub fn details(room: &Arc<Room>) -> Result<RoomDetails, FfiError> {
    let r = room.clone();
    call("details", async move { r.details().await })
}

pub fn members(
    room: &Arc<Room>,
    text: &str,
    online_only: bool,
    offset: u32,
) -> Result<MembersPage, FfiError> {
    let r = room.clone();
    let query = MembersQuery {
        text: text.to_owned(),
        online_only,
        offset,
    };
    call("members", async move { r.members(query).await })
}

pub fn message_list(
    room: &Arc<Room>,
    kind: MessageListKind,
    offset: u32,
) -> Result<SearchPage, FfiError> {
    let r = room.clone();
    call(
        "message_list",
        async move { r.message_list(kind, offset).await },
    )
}

pub fn files(
    room: &Arc<Room>,
    kind: FileKind,
    text: &str,
    offset: u32,
) -> Result<FilesPage, FfiError> {
    let r = room.clone();
    let query = FilesQuery {
        kind,
        text: text.to_owned(),
        offset,
    };
    call("files", async move { r.files(query).await })
}

pub fn user_card(
    account: &Arc<Account>,
    username: &str,
    rid: Option<&str>,
) -> Result<UserCard, FfiError> {
    let who = UserRef::Username {
        username: username.to_owned(),
    };
    card_of(account, who, rid)
}

pub fn user_card_by_id(
    account: &Arc<Account>,
    user_id: &str,
    rid: Option<&str>,
) -> Result<UserCard, FfiError> {
    let who = UserRef::Id {
        user_id: user_id.to_owned(),
    };
    card_of(account, who, rid)
}

fn card_of(account: &Arc<Account>, who: UserRef, rid: Option<&str>) -> Result<UserCard, FfiError> {
    let (a, rid) = (account.clone(), rid.map(str::to_owned));
    call("user_card", async move { a.user_card(who, rid).await })
}

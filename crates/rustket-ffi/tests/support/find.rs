//! Helpers of the find tests (`tests/find.rs`): routes whose answers a test
//! scripts one by one, the permissions behind `Abilities`, extra rooms of
//! the mock's account (hidden, archived, a direct message, Rustket's service
//! room), and the calls of the find slice.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use rustket_ffi::{
    Account, DirectoryKind, DirectoryPage, DirectoryQuery, DirectorySort, FfiError, FindResults,
    NameCheck, NewRoom, Room, RoomListSnapshot, RoomTarget,
};
use serde_json::{Value, json};

use super::mock_rc::{Gate, MockRc, Reply, UID};
use super::rooms::{BOB, RoomRec, T0, call, iso, room, rooms, sub, subscriptions};

/// A route that answers its queued replies one per request, then its
/// default. Each request is logged by the mock as usual.
pub struct Scripted {
    queue: Mutex<VecDeque<Reply>>,
    default: Mutex<Reply>,
}

impl Scripted {
    /// Installs it as `method path` of `mock`.
    pub fn install(mock: &MockRc, method: &str, path: &str, default: Reply) -> Arc<Self> {
        let s = Arc::new(Self {
            queue: Mutex::default(),
            default: Mutex::new(default),
        });
        let route = s.clone();
        mock.route_fn(method, path, move |_| route.next());
        s
    }

    /// The answer to the next request (after the ones queued before).
    pub fn push(&self, reply: Reply) {
        self.queue.lock().unwrap().push_back(reply);
    }

    /// The answer once the queue is empty.
    pub fn set_default(&self, reply: Reply) {
        *self.default.lock().unwrap() = reply;
    }

    fn next(&self) -> Reply {
        let queued = self.queue.lock().unwrap().pop_front();
        queued.unwrap_or_else(|| self.default.lock().unwrap().clone())
    }
}

/// A fixture of `crates/rustket-ffi/tests/fixtures/f7/` (captured from the
/// dev server as `alice`, whose id is [`UID`]).
pub fn fixture(name: &str) -> String {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/f7")
        .join(name);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("fixture {}: {e}", path.display()))
}

pub fn fixture_reply(name: &str) -> Reply {
    Reply::raw(200, "application/json", fixture(name))
}

/// Every permission of the find and create slices, granted to `user`
/// (alice's role) unless `except` names it.
pub fn permissions(mock: &MockRc, except: &[&str]) {
    let list: Vec<Value> = [
        "create-c",
        "create-p",
        "create-d",
        "view-c-room",
        "view-outside-room",
        "view-d-room",
        "preview-c-room",
    ]
    .into_iter()
    .map(|id| {
        let roles = if except.contains(&id) {
            json!(["admin"])
        } else {
            json!(["admin", "user"])
        };
        json!({"_id": id, "roles": roles, "_updatedAt": iso(T0)})
    })
    .collect();
    mock.route(
        "GET",
        "/api/v1/permissions.listAll",
        Reply::json(200, json!({"update": list, "remove": [], "success": true})),
    );
}

/// A permission change as the server streams it (`stream-notify-logged`).
pub fn permission_changed(mock: &MockRc, id: &str, roles: &[&str]) {
    mock.stream(
        "stream-notify-logged",
        "permissions-changed",
        json!(["updated", {"_id": id, "roles": roles, "_updatedAt": {"$date": T0 + 1}}]),
    );
}

/// A hidden channel (`open: false`).
pub const HIDDEN: &str = "r-hidden-b";
/// An archived channel.
pub const ARCHIVED: &str = "r-archive-b";
/// A hidden direct message with `jonas`.
pub const DM_JONAS: &str = "r-dm-jonas";
/// Rustket's service room of the user.
pub const SERVICE: &str = "r-service";

/// The rooms of `support::rooms` plus [`HIDDEN`], [`ARCHIVED`],
/// [`DM_JONAS`] and [`SERVICE`]: (subscriptions, rooms).
pub fn extra_rooms() -> (Vec<Value>, Vec<Value>) {
    let mut subs = subscriptions();
    let mut all = rooms();
    let mut hidden = sub(HIDDEN, "c", 0, None);
    hidden["open"] = json!(false);
    subs.push(hidden);
    all.push(room(HIDDEN, "c", json!({})));
    let mut archived = sub(ARCHIVED, "c", 0, None);
    archived["archived"] = json!(true);
    subs.push(archived);
    all.push(room(ARCHIVED, "c", json!({"archived": true})));
    let mut dm = sub(DM_JONAS, "d", 0, None);
    dm["name"] = json!("jonas");
    dm["fname"] = json!("Jonas Berg");
    dm["open"] = json!(false);
    subs.push(dm);
    all.push(room(
        DM_JONAS,
        "d",
        json!({"usernames": ["alice", "jonas"], "uids": [UID, "7j72ZLvMHKiAeuv9k"],
               "usersCount": 2}),
    ));
    let marker = json!({"rustketService": {"v": 1, "owner": UID}});
    let mut svc = sub(SERVICE, "p", 0, None);
    svc["name"] = json!("rustket-sync-b");
    svc["open"] = json!(false);
    svc["roles"] = json!(["owner"]);
    svc["customFields"] = marker.clone();
    subs.push(svc);
    all.push(room(
        SERVICE,
        "p",
        json!({"name": "rustket-sync-b", "usersCount": 1, "customFields": marker,
               "u": {"_id": UID, "username": "alice"}}),
    ));
    (subs, all)
}

/// Serves `subs` and `all` as the account's subscriptions and rooms.
pub fn serve_rooms(mock: &MockRc, subs: Vec<Value>, all: Vec<Value>) {
    mock.route(
        "GET",
        "/api/v1/subscriptions.get",
        Reply::json(200, json!({"update": subs, "remove": [], "success": true})),
    );
    mock.route(
        "GET",
        "/api/v1/rooms.get",
        Reply::json(200, json!({"update": all, "remove": [], "success": true})),
    );
}

/// The routes of the reads: `spotlight` (nobody found by default),
/// `directory` (the fixture of the query's `type`, unless scripted) and
/// `rooms.nameExists` (false by default).
pub struct FindRoutes {
    pub spotlight: Arc<Scripted>,
    pub directory: Arc<Scripted>,
    pub name_exists: Arc<Scripted>,
}

pub fn install(mock: &MockRc) -> FindRoutes {
    let spotlight = Scripted::install(
        mock,
        "GET",
        "/api/v1/spotlight",
        Reply::json(200, json!({"users": [], "rooms": [], "success": true})),
    );
    let name_exists = Scripted::install(
        mock,
        "GET",
        "/api/v1/rooms.nameExists",
        fixture_reply("name_exists_false.json"),
    );
    // The default answer depends on the query: the scripted one wins.
    let directory = Arc::new(Scripted {
        queue: Mutex::default(),
        default: Mutex::new(Reply::json(404, json!({"success": false}))),
    });
    let d = directory.clone();
    mock.route_fn("GET", "/api/v1/directory", move |r| {
        if let Some(reply) = d.queue.lock().unwrap().pop_front() {
            return reply;
        }
        match r.query_param("type").as_deref() {
            Some("channels") => fixture_reply("directory_channels.json"),
            Some("users") => fixture_reply("directory_users.json"),
            Some("teams") => fixture_reply("directory_teams.json"),
            _ => d.default.lock().unwrap().clone(),
        }
    });
    FindRoutes {
        spotlight,
        directory,
        name_exists,
    }
}

pub fn find(account: &Arc<Account>, text: &str) -> Result<FindResults, FfiError> {
    let (a, text) = (account.clone(), text.to_owned());
    call("find", async move { a.find(text).await })
}

pub fn directory(account: &Arc<Account>, query: DirectoryQuery) -> Result<DirectoryPage, FfiError> {
    let a = account.clone();
    call("directory", async move { a.directory(query).await })
}

/// The first page of `kind`, sorted by name.
pub fn dir_query(kind: DirectoryKind, text: &str) -> DirectoryQuery {
    DirectoryQuery {
        kind,
        text: text.to_owned(),
        sort: DirectorySort::Name,
        ascending: true,
        offset: 0,
    }
}

pub fn check_name(account: &Arc<Account>, name: &str) -> Result<NameCheck, FfiError> {
    let (a, name) = (account.clone(), name.to_owned());
    call(
        "check_room_name",
        async move { a.check_room_name(name).await },
    )
}

// --- the writes: opening targets, creating rooms, joining ------------------

/// The public channel of the captured `rooms.info`, which the user has not
/// joined (it asks for a join code).
pub const PUBLIC: &str = "6b2113c9c303b7948fab69a6";
pub const PUBLIC_NAME: &str = "f7-jc-189498526";
/// The direct room `im.create` of `bob` answers (captured).
pub const DM_BOB: &str = "6aef51a5ff2338a3f2a2bebf";
/// The channel and group `channels.create` and `groups.create` answer.
pub const NEW_CHANNEL: &str = "6b2113c9c303b7948fab69b0";
pub const NEW_GROUP: &str = "6b2113cfc303b7948fab69aa";

/// The server's rooms and the user's subscriptions as `rooms.info` and
/// `subscriptions.getOne` read them, the users `users.info` knows, and the
/// scripted write routes.
pub struct WriteRoutes {
    /// Room documents by id (`rooms.info` by `roomId` or by `roomName`).
    pub rooms: Mutex<Vec<Value>>,
    /// Subscription documents by room id.
    pub subs: Mutex<std::collections::HashMap<String, Value>>,
    /// Holds the next `rooms.info` answer until the gate opens.
    pub info_gate: Mutex<Option<Gate>>,
    /// Answers of the next `subscriptions.getOne` requests, before the
    /// documents of `subs` (a failure, a held answer).
    pub get_one: Mutex<VecDeque<Reply>>,
    pub users: Mutex<Vec<String>>,
    pub im: Arc<Scripted>,
    pub channels: Arc<Scripted>,
    pub groups: Arc<Scripted>,
    pub join: Arc<Scripted>,
}

/// A captured room document (`rooms.info`, `channels.create`, …) of
/// `fixture_name` under `key`, with `extra` merged.
pub fn captured(fixture_name: &str, key: &str, extra: Value) -> Value {
    let v: Value = serde_json::from_str(&fixture(fixture_name)).unwrap();
    let mut r = v[key].clone();
    for (k, x) in extra.as_object().unwrap() {
        r[k] = x.clone();
    }
    r
}

/// The user's subscription to `rid` (named `name`, of type `t`).
pub fn new_sub(rid: &str, name: &str, t: &str) -> Value {
    json!({
        "_id": format!("s-{rid}"), "rid": rid, "name": name, "fname": name, "t": t,
        "open": true, "unread": 0, "alert": false, "userMentions": 0, "groupMentions": 0,
        "ts": iso(T0), "_updatedAt": iso(T0),
        "u": {"_id": UID, "username": "alice", "name": "Alice"},
    })
}

pub fn install_writes(mock: &MockRc) -> Arc<WriteRoutes> {
    let (subs, all) = extra_rooms();
    let mut by_rid = std::collections::HashMap::new();
    for s in subs {
        by_rid.insert(s["rid"].as_str().unwrap().to_owned(), s);
    }
    let mut rooms = all;
    rooms.push(captured("rooms_info_unjoined.json", "room", json!({})));
    rooms.push(json!({
        "_id": DM_BOB, "t": "d", "usernames": ["alice", "bob"], "uids": [UID, BOB],
        "usersCount": 2, "msgs": 0, "ts": iso(T0), "_updatedAt": iso(T0),
    }));
    let channel = captured(
        "channels_create.json",
        "channel",
        json!({"_id": NEW_CHANNEL, "name": "f7-new", "fname": "f7-new"}),
    );
    rooms.push(channel.clone());
    rooms.push(captured("groups_create.json", "group", json!({})));
    // What the server has once the rooms are made (asked only after that).
    for (rid, name, t) in [
        (DM_BOB, "bob", "d"),
        (NEW_CHANNEL, "f7-new", "c"),
        (NEW_GROUP, "f7-grp-189498526", "p"),
    ] {
        by_rid.insert(rid.to_owned(), new_sub(rid, name, t));
    }
    let w = Arc::new(WriteRoutes {
        rooms: Mutex::new(rooms),
        subs: Mutex::new(by_rid),
        info_gate: Mutex::default(),
        get_one: Mutex::default(),
        users: Mutex::new(vec!["bob".into(), "jonas".into()]),
        im: Scripted::install(
            mock,
            "POST",
            "/api/v1/im.create",
            fixture_reply("im_create_bob.json"),
        ),
        channels: Scripted::install(
            mock,
            "POST",
            "/api/v1/channels.create",
            Reply::json(200, json!({"channel": channel, "success": true})),
        ),
        groups: Scripted::install(
            mock,
            "POST",
            "/api/v1/groups.create",
            fixture_reply("groups_create.json"),
        ),
        join: Scripted::install(
            mock,
            "POST",
            "/api/v1/rooms.join",
            fixture_reply("join_ok.json"),
        ),
    });
    let s = w.clone();
    mock.route_fn("GET", "/api/v1/rooms.info", move |r| {
        let id = r.query_param("roomId");
        let name = r.query_param("roomName");
        let found = s
            .rooms
            .lock()
            .unwrap()
            .iter()
            .find(|x| {
                id.as_deref().is_some_and(|i| x["_id"] == i)
                    || name.as_deref().is_some_and(|n| x["name"] == n)
            })
            .cloned();
        let reply = match found {
            Some(room) => Reply::json(200, json!({"room": room, "success": true})),
            None => Reply::raw(400, "application/json", fixture("room_not_found.json")),
        };
        match s.info_gate.lock().unwrap().take() {
            Some(g) => reply.held(&g),
            None => reply,
        }
    });
    let s = w.clone();
    mock.route_fn("GET", "/api/v1/subscriptions.getOne", move |r| {
        if let Some(reply) = s.get_one.lock().unwrap().pop_front() {
            return reply;
        }
        let rid = r.query_param("roomId").unwrap_or_default();
        let sub = s.subs.lock().unwrap().get(&rid).cloned();
        Reply::json(200, json!({"subscription": sub, "success": true}))
    });
    mock.route(
        "POST",
        "/api/v1/rooms.open",
        Reply::json(200, json!({"success": true})),
    );
    let s = w.clone();
    mock.route_fn("GET", "/api/v1/users.info", move |r| {
        let u = r.query_param("username").unwrap_or_default();
        if s.users.lock().unwrap().contains(&u) {
            Reply::json(
                200,
                json!({"user": {"_id": format!("u-{u}"), "username": u}, "success": true}),
            )
        } else {
            Reply::raw(400, "application/json", fixture("user_not_found.json"))
        }
    });
    w
}

pub fn open_target(
    account: &Arc<Account>,
    target: RoomTarget,
    obs: &Arc<RoomRec>,
) -> Result<Arc<Room>, FfiError> {
    let (a, obs) = (account.clone(), obs.clone());
    call(
        "open_target",
        async move { a.open_target(target, obs).await },
    )
}

pub fn create_room(account: &Arc<Account>, room: NewRoom) -> Result<String, FfiError> {
    let a = account.clone();
    call("create_room", async move { a.create_room(room).await })
}

pub fn join(room: &Arc<Room>, code: Option<&str>) -> Result<(), FfiError> {
    let (r, code) = (room.clone(), code.map(str::to_owned));
    call("join", async move { r.join(code).await })
}

/// A public channel named `name` with nothing else set.
pub fn new_room(name: &str) -> NewRoom {
    NewRoom {
        private: false,
        name: name.to_owned(),
        topic: None,
        members: Vec::new(),
        read_only: false,
        broadcast: false,
        encrypted: false,
    }
}

/// The subscription `new_sub` describes, as the session's stream sends it
/// (DDP dates).
pub fn sub_streamed(rid: &str, name: &str, t: &str) -> Value {
    let mut s = new_sub(rid, name, t);
    for key in ["ts", "_updatedAt"] {
        s[key] = json!({ "$date": T0 });
    }
    s
}

/// The session's stream brings the user's subscription `sub`.
pub fn stream_sub(mock: &MockRc, sub: Value) {
    mock.stream(
        "stream-notify-user",
        &format!("{UID}/subscriptions-changed"),
        json!(["inserted", sub]),
    );
}

pub fn listed(list: &RoomListSnapshot, rid: &str) -> bool {
    list.sections
        .iter()
        .flat_map(|s| &s.rooms)
        .any(|r| r.rid == rid)
}

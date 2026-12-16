#![allow(clippy::unwrap_used)]
use super::*;
use crate::workspace::Change;
use rocketchat::models::{Permission, Setting, Subscription};

// ---- moved from the desktop's room panel (api.rs) -----------------------------

#[test]
fn room_settings_payload_only_changes() {
    let room: Room = serde_json::from_value(json!({
        "_id": "r", "t": "c", "name": "dev", "topic": "t", "ro": false, "sysMes": true
    }))
    .unwrap();
    let before = RoomSettings::from_room(&room, false);
    assert!(!before.hide_system_messages);
    assert_eq!(before.payload("r", &before), None);
    let mut after = before.clone();
    after.topic = "new".into();
    after.private = true;
    after.hide_system_messages = true;
    let p = after.payload("r", &before).unwrap();
    assert_eq!(p["rid"], "r");
    assert_eq!(p["roomTopic"], "new");
    assert_eq!(p["roomType"], "p");
    assert!(p.get("roomName").is_none());
    assert_eq!(
        p["systemMessages"].as_array().unwrap().len(),
        SYSTEM_MESSAGE_TYPES.len()
    );
    let mut archived = before.clone();
    archived.archived = true;
    assert_eq!(archived.payload("r", &before), None);
}

#[test]
fn room_settings_from_sysmes_list() {
    let room: Room =
        serde_json::from_value(json!({"_id": "r", "t": "p", "sysMes": ["uj"]})).unwrap();
    let s = RoomSettings::from_room(&room, false);
    assert!(s.hide_system_messages && s.private);
}

#[test]
fn room_settings_name_source() {
    let disc: Room = serde_json::from_value(
        json!({"_id": "r", "t": "p", "name": "T8uMNfR6", "fname": "Hotfix 0.1.1", "prid": "x"}),
    )
    .unwrap();
    let s = RoomSettings::from_room(&disc, false);
    assert_eq!(s.name, "Hotfix 0.1.1");
    assert_eq!(s.payload("r", &s), None);
    let room: Room = serde_json::from_value(
        json!({"_id": "r", "t": "c", "name": "dev-team", "fname": "Dev team"}),
    )
    .unwrap();
    assert_eq!(RoomSettings::from_room(&room, false).name, "dev-team");
    assert_eq!(RoomSettings::from_room(&room, true).name, "Dev team");
}

/// A text the gate cut is shown but never sent back, edited or not;
/// the other settings still save.
#[test]
fn room_settings_locked_field_never_sent() {
    let long = "x".repeat(70 * 1024);
    let room: Room = serde_json::from_value(json!({
        "_id": "r", "t": "c", "name": "dev", "topic": long, "announcement": "a",
        "description": long, "ro": false
    }))
    .unwrap();
    assert!(room.bounded.topic_cut && room.bounded.description_cut);
    let before = RoomSettings::from_room(&room, false);
    let mut after = before.clone();
    after.topic = "short".into();
    after.description.push('!');
    after.announcement = "b".into();
    after.read_only = true;
    assert_eq!(
        after.payload("r", &before),
        Some(json!({"rid": "r", "roomAnnouncement": "b", "readOnly": true}))
    );
    after.read_only = false;
    after.announcement = "a".into();
    assert_eq!(
        after.payload("r", &before),
        None,
        "only locked fields changed"
    );
}

/// A room whose name was dropped (`name_over`), or a discussion whose
/// `fname` was cut: the name is locked, never validated or sent, and
/// every other setting saves.
#[test]
fn room_settings_locked_name_skips_validate() {
    let room: Room = serde_json::from_value(json!({
        "_id": "r", "t": "c", "name": "n".repeat(17 * 1024), "topic": "t"
    }))
    .unwrap();
    assert!(room.bounded.name_over && room.name.is_none());
    let before = RoomSettings::from_room(&room, false);
    let mut after = before.clone();
    after.topic = "new".into();
    assert_eq!(after.validate(false), None);
    after.name = "renamed".into();
    assert_eq!(
        after.payload("r", &before),
        Some(json!({"rid": "r", "roomTopic": "new"}))
    );
    let disc: Room = serde_json::from_value(json!({
        "_id": "r", "t": "p", "name": "T8uMNfR6", "fname": "f".repeat(400), "prid": "x"
    }))
    .unwrap();
    assert!(disc.bounded.fname_cut);
    let before = RoomSettings::from_room(&disc, false);
    let mut after = before.clone();
    after.name = " ".into();
    assert_eq!(after.validate(true), None);
    assert_eq!(after.payload("r", &before), None);
    // The name of a room not edited by its `fname` is not locked by it.
    let room: Room = serde_json::from_value(
        json!({"_id": "r", "t": "c", "name": "dev", "fname": "f".repeat(400)}),
    )
    .unwrap();
    let before = RoomSettings::from_room(&room, false);
    let mut after = before.clone();
    after.name = "ops".into();
    assert_eq!(
        after.payload("r", &before),
        Some(json!({"rid": "r", "roomName": "ops"}))
    );
}

/// An ordinary room sends exactly the body it sent before the gate.
#[test]
fn room_settings_ordinary_save_sends_todays_body() {
    let room: Room = serde_json::from_value(json!({
        "_id": "r", "t": "c", "name": "dev", "topic": "t", "announcement": "a",
        "description": "d", "ro": false
    }))
    .unwrap();
    let before = RoomSettings::from_room(&room, false);
    assert_eq!(before.locked, Locked::default());
    let mut after = before.clone();
    after.name = " ops ".into();
    after.topic = "t2".into();
    after.announcement = "a2".into();
    after.description = "d2".into();
    after.read_only = true;
    assert_eq!(after.validate(false), None);
    assert_eq!(
        after.payload("r", &before),
        Some(json!({
            "rid": "r", "roomName": "ops", "roomTopic": "t2", "roomAnnouncement": "a2",
            "roomDescription": "d2", "readOnly": true
        }))
    );
}

#[test]
fn system_message_types_match_web() {
    assert_eq!(SYSTEM_MESSAGE_TYPES.len(), 37);
    assert!(SYSTEM_MESSAGE_TYPES.contains(&"room_e2e_enabled"));
    assert!(SYSTEM_MESSAGE_TYPES.contains(&"room_e2e_disabled"));
}

#[test]
fn room_settings_validation() {
    let mut s = RoomSettings {
        name: " ".into(),
        ..Default::default()
    };
    assert_eq!(s.validate(false), Some("room_panel.err_name_required"));
    s.name = "a b".into();
    assert_eq!(s.validate(false), Some("room_panel.err_name_spaces"));
    assert_eq!(s.validate(true), None);
    s.name = "ab".into();
    assert_eq!(s.validate(false), None);
}

#[test]
fn user_action_endpoints() {
    let c = user_action_call(
        &UserAction::SetRole(Role::Owner, true),
        RoomType::Channel,
        "r",
        None,
        "u",
        "bob",
    );
    assert_eq!(
        c,
        Call::Post(
            "channels.addOwner".into(),
            json!({"roomId": "r", "userId": "u"})
        )
    );
    let c = user_action_call(
        &UserAction::SetRole(Role::Leader, false),
        RoomType::Private,
        "r",
        None,
        "u",
        "bob",
    );
    assert!(matches!(c, Call::Post(p, _) if p == "groups.removeLeader"));
    let c = user_action_call(
        &UserAction::Mute(true),
        RoomType::Private,
        "r",
        None,
        "u",
        "bob",
    );
    assert_eq!(
        c,
        Call::Post(
            "rooms.muteUser".into(),
            json!({"roomId": "r", "username": "bob"})
        )
    );
    let c = user_action_call(&UserAction::Remove, RoomType::Private, "r", None, "u", "b");
    assert!(matches!(c, Call::Post(p, _) if p == "groups.kick"));
    let c = user_action_call(
        &UserAction::Remove,
        RoomType::Channel,
        "r",
        Some("t"),
        "u",
        "b",
    );
    assert_eq!(
        c,
        Call::Post(
            "teams.removeMember".into(),
            json!({"teamId": "t", "userId": "u"})
        )
    );
    let c = user_action_call(
        &UserAction::Ignore(false),
        RoomType::Channel,
        "r",
        None,
        "u",
        "b",
    );
    assert!(
        matches!(c, Call::Get(p, q) if p == "chat.ignoreUser" && q.contains(&("ignore".into(), "false".into())))
    );
}

/// A cut announcement is never sent back, edited or not, while another
/// setting saves.
#[test]
fn room_settings_cut_announcement_never_sent() {
    let room: Room = serde_json::from_value(json!({
        "_id": "r", "t": "c", "name": "dev", "announcement": "x".repeat(70 * 1024)
    }))
    .unwrap();
    assert!(room.bounded.announcement_cut);
    let before = RoomSettings::from_room(&room, false);
    let mut after = before.clone();
    after.announcement = "b".into();
    after.read_only = true;
    assert_eq!(
        after.payload("r", &before),
        Some(json!({"rid": "r", "readOnly": true}))
    );
}

// ---- moved from the desktop's user panel (user_info.rs) -----------------------

fn ws(roles: &[&str], t: &str) -> Workspace {
    let mut ws = Workspace::new();
    ws.apply_me(
        serde_json::from_value(json!({"_id": "me", "username": "me", "roles": ["user"]})).unwrap(),
    );
    let sub: Subscription = serde_json::from_value(json!({
        "_id": "s", "rid": "r", "name": "dev", "t": t, "u": {"_id": "me"}, "roles": roles,
        "ignored": ["ign"]
    }))
    .unwrap();
    ws.apply_subscription(Change::Inserted, sub);
    ws.apply_room(
        Change::Inserted,
        serde_json::from_value(json!({"_id": "r", "t": t, "name": "dev", "muted": ["bob"]}))
            .unwrap(),
    );
    for (p, r) in [
        (ids::SET_OWNER, vec!["owner"]),
        (ids::SET_MODERATOR, vec!["owner"]),
        (ids::SET_LEADER, vec!["owner"]),
        (ids::MUTE_USER, vec!["owner", "moderator"]),
        (ids::REMOVE_USER, vec!["owner", "moderator"]),
    ] {
        perm(&mut ws, p, &r);
    }
    ws
}

fn perm(ws: &mut Workspace, id: &str, roles: &[&str]) {
    ws.apply_permission(
        Change::Updated,
        Permission {
            id: id.into(),
            roles: roles.iter().map(|r| (*r).to_owned()).collect(),
            updated_at: None,
        },
    );
}

#[test]
fn owner_gets_all_actions() {
    let ws = ws(&["owner"], "c");
    let a = available_actions(&ws, "r", "u-bob", "bob", Some(&["moderator".into()]));
    assert_eq!(
        a,
        vec![
            UserAction::SetRole(Role::Owner, true),
            UserAction::SetRole(Role::Moderator, false),
            UserAction::SetRole(Role::Leader, true),
            UserAction::Mute(false),
            UserAction::Remove,
            UserAction::Ignore(true),
        ]
    );
    let a = available_actions(&ws, "r", "ign", "x", Some(&[]));
    assert!(a.contains(&UserAction::Ignore(false)));
    assert!(a.contains(&UserAction::Mute(true)));
}

/// A `muted` list the gate cut to its tail without the user: the state
/// is unknown, so both Mute and Unmute are offered (the server refuses
/// what it must). The same for a read-only room's `unmuted` list.
#[test]
fn member_mute_unknown_offers_both() {
    let mut ws = ws(&["owner"], "c");
    let mut room = ws.room("r").unwrap().room.clone().unwrap();
    room.bounded.muted_total = Some(6000);
    ws.apply_room(Change::Updated, room.clone());
    let mutes = |ws: &Workspace, username: &str| -> Vec<UserAction> {
        available_actions(ws, "r", "u-x", username, Some(&[]))
            .into_iter()
            .filter(|a| matches!(a, UserAction::Mute(_)))
            .collect()
    };
    assert_eq!(
        mutes(&ws, "carol"),
        [UserAction::Mute(true), UserAction::Mute(false)]
    );
    assert_eq!(mutes(&ws, "bob"), [UserAction::Mute(false)], "in the tail");
    room.ro = Some(true);
    room.unmuted = Some(vec!["dan".into()]);
    room.bounded.unmuted_total = Some(6000);
    ws.apply_room(Change::Updated, room.clone());
    assert_eq!(
        mutes(&ws, "carol"),
        [UserAction::Mute(true), UserAction::Mute(false)]
    );
    assert_eq!(mutes(&ws, "dan"), [UserAction::Mute(true)], "unmuted");
    // Whole lists: today's answers.
    room.bounded = Default::default();
    ws.apply_room(Change::Updated, room);
    assert_eq!(mutes(&ws, "carol"), [UserAction::Mute(false)], "read-only");
    assert_eq!(mutes(&ws, "dan"), [UserAction::Mute(true)]);
}

#[test]
fn plain_member_only_ignores_and_never_self() {
    let ws = ws(&[], "p");
    assert_eq!(
        available_actions(&ws, "r", "u-bob", "bob", Some(&[])),
        vec![UserAction::Ignore(true)]
    );
    assert!(available_actions(&ws, "r", "me", "me", Some(&[])).is_empty());
}

#[test]
fn role_actions_wait_for_roles() {
    let ws = ws(&["owner"], "c");
    let a = available_actions(&ws, "r", "u-bob", "bob", None);
    assert!(!a.iter().any(|a| matches!(a, UserAction::SetRole(..))));
    assert!(a.contains(&UserAction::Remove));
}

#[test]
fn no_actions_in_dms() {
    let ws = ws(&["owner"], "d");
    assert!(available_actions(&ws, "r", "u-bob", "bob", Some(&[])).is_empty());
}

// ---- added with the move ------------------------------------------------------

/// The mute state and the ignore list the user panel reads: a plain
/// room's `muted` list; a read-only room mutes everyone not in `unmuted`
/// unless the user may post there (then `muted` minus `unmuted`).
#[test]
fn mute_state_and_ignored() {
    let mut ws = ws(&["owner"], "c");
    assert_eq!(mute_state(&ws, "r", "bob"), OwnState::Yes);
    assert_eq!(mute_state(&ws, "r", "carol"), OwnState::No);
    assert_eq!(mute_state(&ws, "nowhere", "bob"), OwnState::No);
    let mut room = ws.room("r").unwrap().room.clone().unwrap();
    room.ro = Some(true);
    room.unmuted = Some(vec!["dan".into()]);
    ws.apply_room(Change::Updated, room.clone());
    assert_eq!(mute_state(&ws, "r", "carol"), OwnState::Yes);
    assert_eq!(mute_state(&ws, "r", "dan"), OwnState::No);
    perm(&mut ws, ids::POST_READONLY, &["owner"]);
    assert_eq!(mute_state(&ws, "r", "carol"), OwnState::No);
    assert_eq!(mute_state(&ws, "r", "bob"), OwnState::Yes);
    room.unmuted = Some(vec!["bob".into()]);
    ws.apply_room(Change::Updated, room);
    assert_eq!(mute_state(&ws, "r", "bob"), OwnState::No);
    assert!(is_ignored(&ws, "r", "ign"));
    assert!(!is_ignored(&ws, "r", "bob"));
    assert!(!is_ignored(&ws, "nowhere", "ign"));
}

/// The user panel's call: the room's type, and in a team's main room the
/// team (a member is removed from the team); nothing for an unknown room.
#[test]
fn member_action_call_follows_the_room() {
    let mut ws = ws(&["owner"], "p");
    assert_eq!(
        member_action_call(&ws, "r", &UserAction::Remove, "u", "bob"),
        Some(Call::Post(
            "groups.kick".into(),
            json!({"roomId": "r", "userId": "u"})
        ))
    );
    assert_eq!(
        member_action_call(
            &ws,
            "r",
            &UserAction::SetRole(Role::Moderator, true),
            "u",
            "bob"
        ),
        Some(Call::Post(
            "groups.addModerator".into(),
            json!({"roomId": "r", "userId": "u"})
        ))
    );
    assert_eq!(
        member_action_call(&ws, "x", &UserAction::Remove, "u", "bob"),
        None
    );
    // A room that carries a team id without being the team's main room.
    let mut room = ws.room("r").unwrap().room.clone().unwrap();
    room.team_id = Some("T".into());
    ws.apply_room(Change::Updated, room.clone());
    assert!(matches!(
        member_action_call(&ws, "r", &UserAction::Remove, "u", "bob"),
        Some(Call::Post(p, _)) if p == "groups.kick"
    ));
    room.team_main = Some(true);
    ws.apply_room(Change::Updated, room);
    assert!(ws.room("r").unwrap().is_team());
    assert_eq!(
        member_action_call(&ws, "r", &UserAction::Remove, "u", "bob"),
        Some(Call::Post(
            "teams.removeMember".into(),
            json!({"teamId": "T", "userId": "u"})
        ))
    );
    assert_eq!(
        member_action_call(&ws, "r", &UserAction::Mute(false), "u", "bob"),
        Some(Call::Post(
            "rooms.unmuteUser".into(),
            json!({"roomId": "r", "username": "bob"})
        ))
    );
}

fn room_ws(t: &str, extra_room: Value, roles: &[&str]) -> Workspace {
    let mut ws = Workspace::new();
    ws.apply_me(
        serde_json::from_value(json!({"_id": "me", "username": "me", "roles": ["user"]})).unwrap(),
    );
    let sub: Subscription = serde_json::from_value(json!({
        "_id": "s", "rid": "r", "name": "bob", "t": t, "u": {"_id": "me"}, "roles": roles
    }))
    .unwrap();
    ws.apply_subscription(Change::Inserted, sub);
    let mut room = json!({"_id": "r", "t": t, "name": "bob"});
    if let (Some(o), Some(e)) = (room.as_object_mut(), extra_room.as_object()) {
        o.extend(e.clone());
    }
    ws.apply_room(Change::Inserted, serde_json::from_value(room).unwrap());
    for p in [
        "edit-room",
        "set-readonly",
        "set-react-when-readonly",
        ids::ARCHIVE_ROOM,
        ids::UNARCHIVE_ROOM,
    ] {
        perm(&mut ws, p, &["owner"]);
    }
    // Server-wide: by the user's own roles, not the room's.
    for p in ["create-c", "create-p"] {
        perm(&mut ws, p, &["user"]);
    }
    ws
}

/// What the settings form lets an owner, a plain member and an
/// administrator change, by room type; broadcast and default rooms.
#[test]
fn allowed_follows_the_web() {
    let owner = room_ws("c", json!({}), &["owner"]);
    assert_eq!(
        Allowed::compute(&owner, "r"),
        Allowed {
            edit: true,
            change_type: true,
            read_only: true,
            react_when_read_only: true,
            archive: true,
            unarchive: true,
        }
    );
    assert!(settings_offered(&owner, "r"));
    let member = room_ws("p", json!({}), &[]);
    assert_eq!(Allowed::compute(&member, "r"), Allowed::default());
    assert!(!settings_offered(&member, "r"));
    for t in ["d", "l"] {
        let ws = room_ws(t, json!({}), &["owner"]);
        assert_eq!(Allowed::compute(&ws, "r"), Allowed::default(), "{t}");
        assert!(!settings_offered(&ws, "r"), "{t}");
    }
    assert_eq!(Allowed::compute(&owner, "nowhere"), Allowed::default());
    let broadcast = room_ws("c", json!({"broadcast": true, "ro": true}), &["owner"]);
    let a = Allowed::compute(&broadcast, "r");
    assert!(a.edit && a.change_type && !a.read_only && !a.react_when_read_only);
    // A default room changes type only for an administrator.
    let mut default = room_ws("c", json!({"default": true}), &["owner"]);
    assert!(!Allowed::compute(&default, "r").change_type);
    default.apply_me(
        serde_json::from_value(json!({"_id": "me", "username": "me", "roles": ["user", "admin"]}))
            .unwrap(),
    );
    assert!(Allowed::compute(&default, "r").change_type);
    // Without `create-p` a channel stays public, a group may still go public.
    let mut ws = room_ws("c", json!({}), &["owner"]);
    perm(&mut ws, "create-p", &["admin"]);
    assert!(!Allowed::compute(&ws, "r").change_type);
    let mut ws = room_ws("p", json!({}), &["owner"]);
    perm(&mut ws, "create-p", &["admin"]);
    assert!(Allowed::compute(&ws, "r").change_type);
}

/// "Invite" in channels and groups with either permission, never in a
/// direct message; the link and adding people each by their own.
#[test]
fn invite_offers() {
    let mut ws = room_ws("c", json!({}), &["owner"]);
    assert!(!invite_offered(&ws, "r"));
    perm(&mut ws, ids::CREATE_INVITE_LINKS, &["owner"]);
    assert!(invite_offered(&ws, "r") && invite_link_offered(&ws, "r"));
    assert!(!add_users_offered(&ws, "r"));
    perm(&mut ws, ids::ADD_USER_TO_JOINED_ROOM, &["owner"]);
    assert!(add_users_offered(&ws, "r"));
    perm(&mut ws, ids::CREATE_INVITE_LINKS, &["admin"]);
    assert!(invite_offered(&ws, "r") && !invite_link_offered(&ws, "r"));
    let mut dm = room_ws("d", json!({}), &["owner"]);
    perm(&mut dm, ids::CREATE_INVITE_LINKS, &["owner"]);
    perm(&mut dm, ids::ADD_USER_TO_JOINED_ROOM, &["owner"]);
    assert!(!invite_offered(&dm, "r"));
    assert!(!invite_link_offered(&dm, "r") && !add_users_offered(&dm, "r"));
    assert!(!invite_offered(&ws, "nowhere") && !invite_link_offered(&ws, "nowhere"));
}

/// The form as loaded from the workspace and the name rule of a
/// discussion and of a server allowing special characters.
#[test]
fn form_from_the_workspace() {
    let mut ws = room_ws(
        "p",
        json!({"fname": "Dev team", "topic": "t", "ro": true}),
        &["owner"],
    );
    let s = room_settings(&ws, "r").unwrap();
    assert_eq!((s.name.as_str(), s.topic.as_str()), ("bob", "t"));
    assert!(s.private && s.read_only);
    assert!(room_settings(&ws, "nowhere").is_none());
    assert!(!free_form_name(&ws, "r"));
    ws.apply_setting(
        Change::Updated,
        Setting {
            id: "UI_Allow_room_names_with_special_chars".into(),
            value: json!(true),
            ..Default::default()
        },
    );
    assert_eq!(room_settings(&ws, "r").unwrap().name, "Dev team");
    assert!(free_form_name(&ws, "r"));
    let disc = room_ws("p", json!({"prid": "x"}), &["owner"]);
    assert!(free_form_name(&disc, "r"));
}

#[test]
fn invite_record_and_uses_left() {
    let i: Invite = serde_json::from_value(json!({
        "_id": "tok", "url": "https://chat.example/invite/tok", "days": 1, "maxUses": 10,
        "uses": 3, "expires": "2026-12-17T00:00:00.000Z", "rid": "r"
    }))
    .unwrap();
    assert_eq!((i.id.as_str(), i.days, i.uses_left()), ("tok", 1, Some(7)));
    assert!(i.expires.is_some());
    let never: Invite = serde_json::from_value(json!({"_id": "t", "expires": null})).unwrap();
    assert_eq!((never.uses_left(), never.expires), (None, None));
    assert_eq!((INVITE_DAYS, INVITE_MAX_USES), (1, 0));
}

/// A client whose server answers `bodies` in turn, one per connection,
/// and the request line and body it was sent each time.
async fn serve(
    bodies: Vec<String>,
) -> (RestClient, tokio::task::JoinHandle<Vec<(String, String)>>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = tokio::spawn(async move {
        let mut seen = Vec::new();
        for body in bodies {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            let end = loop {
                if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    break p + 4;
                }
                let n = sock.read(&mut chunk).await.unwrap();
                assert!(n > 0);
                buf.extend_from_slice(&chunk[..n]);
            };
            let head = String::from_utf8_lossy(&buf[..end]).into_owned();
            let len = head
                .lines()
                .find_map(|l| {
                    let (k, v) = l.split_once(':')?;
                    k.eq_ignore_ascii_case("content-length")
                        .then(|| v.trim().parse::<usize>().unwrap())
                })
                .unwrap_or(0);
            while buf.len() < end + len {
                let n = sock.read(&mut chunk).await.unwrap();
                assert!(n > 0);
                buf.extend_from_slice(&chunk[..n]);
            }
            let sent = String::from_utf8_lossy(&buf[end..end + len]).into_owned();
            seen.push((head.lines().next().unwrap().to_owned(), sent));
            let answer = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            sock.write_all(answer.as_bytes()).await.unwrap();
        }
        seen
    });
    let tls = rocketchat::TlsConfig::new().build().unwrap();
    let url = rocketchat::ServerUrl::parse(&format!("http://127.0.0.1:{port}")).unwrap();
    let rest = RestClient::new(url, &tls).unwrap();
    (rest, server)
}

fn body_of(sent: &str) -> Value {
    serde_json::from_str(sent).unwrap()
}

/// Every call sends the request the desktop's panels sent: path, method
/// and body (or query); the save sends the settings before the archive
/// state; an invite sends one user a request.
#[tokio::test]
async fn calls_send_the_panels_requests() {
    let ok = || json!({"success": true}).to_string();
    let invite = json!({"_id": "tok", "url": "https://chat.example/invite/tok", "days": 7,
                        "maxUses": 5, "uses": 0, "success": true})
    .to_string();
    let (rest, server) = serve(vec![
        ok(),
        ok(),
        ok(),
        ok(),
        ok(),
        ok(),
        ok(),
        invite,
        ok(),
        ok(),
    ])
    .await;
    run_call(
        rest.clone(),
        user_action_call(
            &UserAction::SetRole(Role::Owner, true),
            RoomType::Channel,
            "R",
            None,
            "U",
            "bob",
        ),
    )
    .await
    .unwrap();
    run_call(
        rest.clone(),
        user_action_call(
            &UserAction::Mute(true),
            RoomType::Private,
            "R",
            None,
            "U",
            "bob",
        ),
    )
    .await
    .unwrap();
    run_call(
        rest.clone(),
        user_action_call(
            &UserAction::Ignore(true),
            RoomType::Channel,
            "R",
            None,
            "U",
            "bob",
        ),
    )
    .await
    .unwrap();
    invite_users(
        rest.clone(),
        RoomType::Private,
        "R".into(),
        vec!["ann".into(), "bob".into()],
    )
    .await
    .unwrap();
    save_settings(
        rest.clone(),
        "R".into(),
        Some(json!({"rid": "R", "roomTopic": "t"})),
        Some(true),
    )
    .await
    .unwrap();
    let l = find_or_create_invite(rest.clone(), "R".into(), 7, 5)
        .await
        .unwrap();
    assert_eq!(
        (l.url.as_str(), l.uses_left()),
        ("https://chat.example/invite/tok", Some(5))
    );
    save_settings(rest.clone(), "R".into(), None, Some(false))
        .await
        .unwrap();
    save_settings(
        rest,
        "R".into(),
        Some(json!({"rid": "R", "readOnly": true})),
        None,
    )
    .await
    .unwrap();
    let seen = server.await.unwrap();
    let lines: Vec<&str> = seen.iter().map(|(l, _)| l.as_str()).collect();
    assert_eq!(
        lines,
        [
            "POST /api/v1/channels.addOwner HTTP/1.1",
            "POST /api/v1/rooms.muteUser HTTP/1.1",
            "GET /api/v1/chat.ignoreUser?rid=R&userId=U&ignore=true HTTP/1.1",
            "POST /api/v1/groups.invite HTTP/1.1",
            "POST /api/v1/groups.invite HTTP/1.1",
            "POST /api/v1/rooms.saveRoomSettings HTTP/1.1",
            "POST /api/v1/rooms.changeArchivationState HTTP/1.1",
            "POST /api/v1/findOrCreateInvite HTTP/1.1",
            "POST /api/v1/rooms.changeArchivationState HTTP/1.1",
            "POST /api/v1/rooms.saveRoomSettings HTTP/1.1",
        ]
    );
    let bodies: Vec<Value> = seen
        .iter()
        .filter(|(l, _)| l.starts_with("POST"))
        .map(|(_, b)| body_of(b))
        .collect();
    assert_eq!(
        bodies,
        [
            json!({"roomId": "R", "userId": "U"}),
            json!({"roomId": "R", "username": "bob"}),
            json!({"roomId": "R", "username": "ann"}),
            json!({"roomId": "R", "username": "bob"}),
            json!({"rid": "R", "roomTopic": "t"}),
            json!({"rid": "R", "action": "archive"}),
            json!({"rid": "R", "days": 7, "maxUses": 5}),
            json!({"rid": "R", "action": "unarchive"}),
            json!({"rid": "R", "readOnly": true}),
        ]
    );
}

/// The first refusal ends an invite of several users and a save: nothing
/// after it is asked.
#[tokio::test]
async fn first_refusal_ends_the_call() {
    let refused = json!({"success": false, "error": "error-not-allowed"}).to_string();
    let (rest, server) = serve(vec![refused.clone(), refused]).await;
    assert!(
        invite_users(
            rest.clone(),
            RoomType::Channel,
            "R".into(),
            vec!["ann".into(), "bob".into()],
        )
        .await
        .is_err()
    );
    assert!(
        save_settings(
            rest,
            "R".into(),
            Some(json!({"rid": "R", "roomTopic": "t"})),
            Some(true),
        )
        .await
        .is_err()
    );
    let lines: Vec<String> = server.await.unwrap().into_iter().map(|(l, _)| l).collect();
    assert_eq!(
        lines,
        [
            "POST /api/v1/channels.invite HTTP/1.1",
            "POST /api/v1/rooms.saveRoomSettings HTTP/1.1",
        ]
    );
}

//! `Room.suggest`: what the composer suggests while the user types, as the
//! desktop's composer does (`crates/rustket/src/room/composer/popup.rs`,
//! `cache.rs`; the rules are the core's `compose::suggest`).
//!
//! A read: nothing on the server changes and nothing a snapshot shows, so
//! it publishes nothing. Two passes. Without `ask_server` the call answers
//! at once from what the account holds: the room's members kept here (its
//! first [`MEMBERS_COUNT`], loaded in the background the first time a `@`
//! asks for them and kept [`MEMBERS_TTL`], for at most
//! [`MEMBERS_MAX_ROOMS`] rooms; a failed load is tried again after
//! [`COMMANDS_RETRY`]), the workspace's rooms and emoji, and the
//! server's commands kept here (loaded the first time a `/` asks, kept
//! [`COMMANDS_TTL`], tried again not before [`COMMANDS_RETRY`] after a
//! failure); `pending` says whether the server may add to it. With
//! `ask_server` (the host's second call after the pause) the call waits for
//! the loads its trigger needs and, for `@` and `#`, asks the server for
//! the query, then answers the merged list.
//!
//! The loads run in tasks of their own and post back; they go on when the
//! caller stops waiting and fill what is kept. The query runs in a task that
//! holds the caller's reply: a caller that stops waiting (Kotlin) closes it,
//! which drops the query at once; so do a sign-out (`NotSignedIn`), a
//! suspension (`NotConnected`) and the account's end. A call that waits for
//! a load is parked here and answered once: when the load ends (with what
//! there is, also after a failure), at a sign-out (`NotSignedIn`), at a
//! suspension (`NotConnected`); dropped with the actor (`AccountStopped`).
//!
//! The query and the names reach no log line and no error text: the
//! commands and ends that carry them have no `Debug`.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Instant;

use rocketchat::models::{RoomSummary, RoomType, SlashCommand, UserSummary};
use rocketchat::rest::RoomMembersOptions;
use rustket_core::compose::suggest::{
    self as core, COMMANDS_RETRY, COMMANDS_TTL, Item, MEMBERS_COUNT, MEMBERS_MAX_ROOMS,
    MEMBERS_TTL, TriggerKind,
};

use super::*;
use crate::account::lifecycle;
use crate::dto::suggest::{self as dto, Asked, Suggestions};

/// The account's kept lists and the calls that wait for them.
#[derive(Default)]
pub(in crate::account) struct Suggest {
    /// The members kept per room.
    members: HashMap<String, Kept<UserSummary>>,
    /// The members' loads running, by room: the number of the load.
    loading: HashMap<String, u64>,
    /// The server's commands kept, all of them (`Room.run_command` tells
    /// an unknown command from one it does not run).
    commands: Option<Kept<SlashCommand>>,
    /// The kept commands `Room.run_command` runs (no app's): what a `/`
    /// suggests.
    runnable: Arc<Vec<SlashCommand>>,
    /// When the last load of the commands failed.
    commands_failed: Option<Instant>,
    /// When the last load of a room's members failed: tried again after
    /// [`COMMANDS_RETRY`].
    members_failed: HashMap<String, Instant>,
    /// The number of the commands' load running.
    commands_loading: Option<u64>,
    /// Numbers the loads.
    next: u64,
    /// The calls with `ask_server` waiting for a load.
    parked: Vec<Parked>,
}

/// A list as kept, and when it came.
struct Kept<T> {
    at: Instant,
    list: Arc<Vec<T>>,
}

/// A call waiting for a load, with what the server already added.
struct Parked {
    rid: String,
    asked: Asked,
    remote: Remote,
    reply: Reply<Option<Suggestions>>,
}

/// What the server answered to a query, bounded (`dto::suggest::kept_*`).
#[derive(Default)]
pub(crate) enum Remote {
    #[default]
    None,
    Users(Vec<UserSummary>),
    Rooms(Vec<RoomSummary>),
}

/// The ends of this area's requests. No `Debug`: they carry names and the
/// query.
pub(crate) enum SuggestDone {
    Members {
        epoch: u64,
        rid: String,
        load: u64,
        /// `None`: the account signed out or ended meanwhile.
        result: Option<rocketchat::Result<Vec<UserSummary>>>,
    },
    Commands {
        epoch: u64,
        load: u64,
        result: Option<rocketchat::Result<Vec<SlashCommand>>>,
    },
    Query {
        epoch: u64,
        rid: String,
        asked: Asked,
        end: QueryEnd,
        reply: Reply<Option<Suggestions>>,
    },
}

/// How a query ended.
pub(crate) enum QueryEnd {
    Answer(rocketchat::Result<Remote>),
    /// The caller stopped waiting.
    Left,
    SignedOut,
    Suspended,
}

/// `RoomCmd::Suggest`: `asked` on handle `handle`.
pub(super) fn start(
    actor: &mut Actor,
    handle: u64,
    asked: Asked,
    ask_server: bool,
    reply: Reply<Option<Suggestions>>,
) {
    if !actor.is_signed_in() {
        let _ = reply.send(Err(FfiError::NotSignedIn));
        return;
    }
    let (rid, kind) = match handle_of(actor, handle) {
        Ok(v) => v,
        Err(e) => {
            let _ = reply.send(Err(e));
            return;
        }
    };
    // `may_write` asks `send`'s rule; commands also `run_command`'s, which
    // refuses every end-to-end encrypted room (where slash commands are
    // blocked, or not built).
    if !may_write(actor, &rid, &kind, asked.kind == TriggerKind::Command) {
        let _ = reply.send(Ok(None));
        return;
    }
    let client = client(actor);
    if let Some(rest) = &client {
        start_loads(actor, rest, &rid, asked.kind);
    }
    if !ask_server {
        let pending = client.is_some()
            && (core::wants_remote(asked.kind) || loading(actor, &rid, asked.kind));
        let answer = build(actor, &rid, &asked, &Remote::None, pending);
        let _ = reply.send(Ok(answer));
        return;
    }
    let rest = match asking_client(actor) {
        Ok(rest) => rest,
        Err(e) => {
            let _ = reply.send(Err(e));
            return;
        }
    };
    if core::wants_remote(asked.kind) {
        query(actor, rest, rid, asked, reply);
    } else {
        answer_or_park(actor, rid, asked, Remote::None, reply);
    }
}

/// Whether the composer of a handle of `rid` (of thread `kind`) may send:
/// the rules of `Room.send`, and for a `command` those of `run_command`.
fn may_write(actor: &Actor, rid: &str, kind: &HandleKind, command: bool) -> bool {
    if let Some(tmid) = kind.tmid()
        && threads::accepts_reply(actor, rid, tmid).is_err()
    {
        return false;
    }
    if command {
        room_accepts(actor, rid).is_ok()
    } else {
        send_how(actor, rid).is_ok()
    }
}

/// The client a load may use now: none while suspended, without a client,
/// or for a cleartext server the host does not allow.
fn client(actor: &Actor) -> Option<RestClient> {
    if lifecycle::is_suspended(actor) || actor.check_cleartext().is_err() {
        return None;
    }
    actor.rest.clone()
}

/// The client of an `ask_server` call, or its refusal.
fn asking_client(actor: &Actor) -> Result<RestClient, FfiError> {
    if lifecycle::is_suspended(actor) {
        return Err(FfiError::NotConnected);
    }
    actor.check_cleartext()?;
    actor.rest.clone().ok_or(FfiError::NotConnected)
}

/// The members of `rid` kept and not too old.
fn kept_members(actor: &Actor, rid: &str) -> Option<Arc<Vec<UserSummary>>> {
    let now = now(actor);
    actor
        .rooms
        .suggest
        .members
        .get(rid)
        .filter(|k| now.duration_since(k.at) < MEMBERS_TTL)
        .map(|k| k.list.clone())
}

/// Whether the last load of `rid`'s members failed within the retry pause.
fn members_failed(actor: &Actor, rid: &str) -> bool {
    actor
        .rooms
        .suggest
        .members_failed
        .get(rid)
        .is_some_and(|at| now(actor).duration_since(*at) < COMMANDS_RETRY)
}

/// The commands kept and not too old.
pub(super) fn kept_commands(actor: &Actor) -> Option<Arc<Vec<SlashCommand>>> {
    let now = now(actor);
    actor
        .rooms
        .suggest
        .commands
        .as_ref()
        .filter(|k| now.duration_since(k.at) < COMMANDS_TTL)
        .map(|k| k.list.clone())
}

/// Whether a load that a trigger of `kind` in `rid` needs is running.
fn loading(actor: &Actor, rid: &str, kind: TriggerKind) -> bool {
    let s = &actor.rooms.suggest;
    match kind {
        TriggerKind::User => s.loading.contains_key(rid),
        TriggerKind::Command => s.commands_loading.is_some(),
        _ => false,
    }
}

/// Starts the load a trigger of `kind` in `rid` needs, unless its list is
/// kept, it runs already, or (the commands) it failed a moment ago.
fn start_loads(actor: &mut Actor, rest: &RestClient, rid: &str, kind: TriggerKind) {
    match kind {
        TriggerKind::User
            if kept_members(actor, rid).is_none()
                && !actor.rooms.suggest.loading.contains_key(rid)
                && !members_failed(actor, rid) =>
        {
            let load = next_load(actor);
            actor.rooms.suggest.loading.insert(rid.to_owned(), load);
            let t = actor.ws.room(rid).map(|e| e.room_type());
            let (rest, rid, back) = (rest.clone(), rid.to_owned(), rid.to_owned());
            let wrap = move |epoch, result| SuggestDone::Members {
                epoch,
                rid: back,
                load,
                result,
            };
            spawn_load(actor, wrap, async move {
                // `rooms.membersOrderedByRole` refuses direct rooms.
                let page = if t == Some(RoomType::Direct) {
                    rest.room_members_by_type(&rid, RoomType::Direct, 0, MEMBERS_COUNT)
                        .await
                } else {
                    let opts = RoomMembersOptions {
                        count: Some(MEMBERS_COUNT),
                        ..Default::default()
                    };
                    rest.room_members(&rid, &opts).await
                };
                page.map(|p| dto::kept_users(&p.items, MEMBERS_COUNT as usize))
            });
        }
        TriggerKind::Command => {
            let failed = actor
                .rooms
                .suggest
                .commands_failed
                .is_some_and(|at| now(actor).duration_since(at) < COMMANDS_RETRY);
            if failed || kept_commands(actor).is_some() {
                return;
            }
            load_commands(actor, rest);
        }
        _ => {}
    }
}

/// Starts the load of the server's commands unless it runs already: also
/// in the retry pause (`Room.run_command`: a user's command tries again at
/// once).
pub(super) fn load_commands(actor: &mut Actor, rest: &RestClient) {
    if commands_loading(actor) {
        return;
    }
    let load = next_load(actor);
    actor.rooms.suggest.commands_loading = Some(load);
    let rest = rest.clone();
    spawn_load(
        actor,
        move |epoch, result| SuggestDone::Commands {
            epoch,
            load,
            result,
        },
        async move { rest.commands_list().await.map(|l| dto::kept_commands(&l)) },
    );
}

/// Whether the load of the server's commands runs.
pub(super) fn commands_loading(actor: &Actor) -> bool {
    actor.rooms.suggest.commands_loading.is_some()
}

fn next_load(actor: &mut Actor) -> u64 {
    actor.rooms.suggest.next += 1;
    actor.rooms.suggest.next
}

/// Runs a load in a task of its own that stops at a sign-out or with the
/// actor, and posts its end (`wrap`) back.
fn spawn_load<T: Send + 'static>(
    actor: &Actor,
    wrap: impl FnOnce(u64, Option<rocketchat::Result<T>>) -> SuggestDone + Send + 'static,
    request: impl std::future::Future<Output = rocketchat::Result<T>> + Send + 'static,
) {
    let (tx, epoch) = (actor.done_tx.clone(), actor.epoch);
    let mut signed_out = actor.find.signed_out();
    tokio::spawn(async move {
        let result = tokio::select! {
            r = request => Some(r),
            _ = signed_out.changed() => None,
        };
        let _ = tx.send(Done::Room(RoomDone::Suggest(Box::new(wrap(epoch, result)))));
    });
}

/// Asks the server for `asked`'s query (`users.autocomplete`,
/// `rooms.autocomplete.channelAndPrivate`) in a task that holds the reply.
fn query(
    actor: &Actor,
    rest: RestClient,
    rid: String,
    asked: Asked,
    mut reply: Reply<Option<Suggestions>>,
) {
    let (tx, epoch) = (actor.done_tx.clone(), actor.epoch);
    let mut signed_out = actor.find.signed_out();
    let mut suspended = actor.find.suspended_watch();
    let (kind, q) = (asked.kind, asked.query.clone());
    tokio::spawn(async move {
        let request = async move {
            match kind {
                TriggerKind::User => rest
                    .users_autocomplete(&q)
                    .await
                    .map(|l| Remote::Users(dto::kept_users(&l, dto::MAX_REMOTE))),
                TriggerKind::Room => rest
                    .rooms_autocomplete_channel_and_private(&q)
                    .await
                    .map(|l| Remote::Rooms(dto::kept_rooms(&l))),
                _ => Ok(Remote::None),
            }
        };
        let end = tokio::select! {
            r = request => QueryEnd::Answer(r),
            () = reply.closed() => QueryEnd::Left,
            _ = signed_out.changed() => QueryEnd::SignedOut,
            _ = suspended.changed() => QueryEnd::Suspended,
        };
        let _ = tx.send(Done::Room(RoomDone::Suggest(Box::new(
            SuggestDone::Query {
                epoch,
                rid,
                asked,
                end,
                reply,
            },
        ))));
    });
}

/// A request of this area ended.
pub(super) fn done(actor: &mut Actor, done: SuggestDone) {
    match done {
        SuggestDone::Members {
            epoch,
            rid,
            load,
            result,
        } => {
            if epoch != actor.epoch || actor.rooms.suggest.loading.get(&rid) != Some(&load) {
                return;
            }
            actor.rooms.suggest.loading.remove(&rid);
            match result {
                Some(Ok(list)) => store_members(actor, rid, list),
                Some(Err(e)) => {
                    // Not every keystroke asks again: tried again after
                    // the retry pause (a phone's load fails at a network
                    // switch; the desktop keeps it empty for the members'
                    // time to live).
                    log_failure(actor, &e, "room members for suggestions failed");
                    let at = now(actor);
                    let s = &mut actor.rooms.suggest;
                    s.members.remove(&rid);
                    s.members_failed
                        .retain(|_, t| at.duration_since(*t) < COMMANDS_RETRY);
                    s.members_failed.insert(rid, at);
                }
                None => return,
            }
            answer_parked(actor);
        }
        SuggestDone::Commands {
            epoch,
            load,
            result,
        } => {
            if epoch != actor.epoch || actor.rooms.suggest.commands_loading != Some(load) {
                return;
            }
            actor.rooms.suggest.commands_loading = None;
            let at = now(actor);
            let outcome = match result {
                // The server answers an empty list while its Apps-Engine
                // is still loading: a failure, as on the desktop.
                Some(Ok(list)) if !list.is_empty() => {
                    let runnable = list.iter().filter(|c| runs(c)).cloned().collect();
                    actor.rooms.suggest.runnable = Arc::new(runnable);
                    actor.rooms.suggest.commands = Some(Kept {
                        at,
                        list: Arc::new(list),
                    });
                    actor.rooms.suggest.commands_failed = None;
                    Ok(())
                }
                Some(Ok(_)) => {
                    actor.rooms.suggest.commands_failed = Some(at);
                    Err(FfiError::Server {
                        reason: "the server listed no commands yet".into(),
                    })
                }
                Some(Err(e)) => {
                    log_failure(actor, &e, "commands for suggestions failed");
                    actor.rooms.suggest.commands_failed = Some(at);
                    Err(FfiError::of_action(&e))
                }
                None => return,
            };
            answer_parked(actor);
            super::commands::list_loaded(actor, outcome);
        }
        SuggestDone::Query {
            epoch,
            rid,
            asked,
            end,
            reply,
        } => {
            let current = epoch == actor.epoch && actor.is_signed_in();
            let remote = match end {
                QueryEnd::Left => return,
                _ if !current => {
                    let _ = reply.send(Err(FfiError::NotSignedIn));
                    return;
                }
                QueryEnd::SignedOut => {
                    let _ = reply.send(Err(FfiError::NotSignedIn));
                    return;
                }
                QueryEnd::Suspended => {
                    let _ = reply.send(Err(FfiError::NotConnected));
                    return;
                }
                QueryEnd::Answer(Ok(remote)) => remote,
                QueryEnd::Answer(Err(e)) => {
                    // What the account holds, as the desktop keeps its
                    // local list when the server's part fails.
                    log_failure(actor, &e, "query for suggestions failed");
                    Remote::None
                }
            };
            answer_or_park(actor, rid, asked, remote, reply);
        }
    }
}

/// Whether `Room.run_command` runs `c`: a built-in command of the server,
/// not an app's (which may answer with a dialog this facade cannot show).
pub(super) fn runs(c: &SlashCommand) -> bool {
    c.app_id.is_none()
}

/// Never the query or a name: the kind of the error only.
fn log_failure(actor: &Actor, e: &rocketchat::Error, what: &'static str) {
    let kind = ErrorInfo::from(&FfiError::of_action(e)).kind;
    tracing::debug!(server = %actor.sid, kind = ?kind, "{what}");
}

/// Keeps `list` as the members of `rid`: lists too old go, and at the
/// bound of rooms the oldest.
fn store_members(actor: &mut Actor, rid: String, list: Vec<UserSummary>) {
    let now = now(actor);
    actor.rooms.suggest.members_failed.remove(&rid);
    let members = &mut actor.rooms.suggest.members;
    members.retain(|_, k| now.duration_since(k.at) < MEMBERS_TTL);
    if !members.contains_key(&rid)
        && members.len() >= MEMBERS_MAX_ROOMS
        && let Some(oldest) = members
            .iter()
            .min_by_key(|(_, k)| k.at)
            .map(|(r, _)| r.clone())
    {
        members.remove(&oldest);
    }
    members.insert(
        rid,
        Kept {
            at: now,
            list: Arc::new(list),
        },
    );
}

/// Answers a call with `ask_server` now, or parks it while a load its
/// trigger needs runs.
fn answer_or_park(
    actor: &mut Actor,
    rid: String,
    asked: Asked,
    remote: Remote,
    reply: Reply<Option<Suggestions>>,
) {
    if loading(actor, &rid, asked.kind) {
        actor.rooms.suggest.parked.retain(|p| !p.reply.is_closed());
        actor.rooms.suggest.parked.push(Parked {
            rid,
            asked,
            remote,
            reply,
        });
        return;
    }
    let answer = build(actor, &rid, &asked, &remote, false);
    let _ = reply.send(Ok(answer));
}

/// Answers the parked calls whose load ended.
fn answer_parked(actor: &mut Actor) {
    let parked = std::mem::take(&mut actor.rooms.suggest.parked);
    for p in parked {
        if p.reply.is_closed() {
            continue;
        }
        if loading(actor, &p.rid, p.asked.kind) {
            actor.rooms.suggest.parked.push(p);
            continue;
        }
        let answer = build(actor, &p.rid, &p.asked, &p.remote, false);
        let _ = p.reply.send(Ok(answer));
    }
}

/// The workspace is about to be replaced (sign-out, sign-in): what is kept
/// goes, the parked calls answer `NotSignedIn`, the loads' ends are dropped
/// (their epoch is old).
pub(super) fn workspace_replaced(actor: &mut Actor) {
    let s = std::mem::take(&mut actor.rooms.suggest);
    for p in s.parked {
        let _ = p.reply.send(Err(FfiError::NotSignedIn));
    }
}

/// The app is suspended: the parked calls answer `NotConnected` (the
/// queries in flight stop by themselves); the loads go on.
pub(super) fn suspended(actor: &mut Actor) {
    for p in std::mem::take(&mut actor.rooms.suggest.parked) {
        let _ = p.reply.send(Err(FfiError::NotConnected));
    }
}

/// The answer to `asked` in `rid`: the core's local matches against the
/// workspace now and what is kept, then `remote`'s entries not listed yet,
/// at most `MAX_ITEMS`, as rows.
fn build(
    actor: &mut Actor,
    rid: &str,
    asked: &Asked,
    remote: &Remote,
    pending: bool,
) -> Option<Suggestions> {
    let kind = dto::kind_of(asked.kind)?;
    let pref = real_names(actor);
    let real_names = actor.ws.use_real_names(pref);
    let members = kept_members(actor, rid);
    let commands = kept_commands(actor).map(|_| actor.rooms.suggest.runnable.clone());
    let (ws, url) = (&actor.ws, &actor.url);
    let q = asked.query.as_str();
    let local = match asked.kind {
        // No mention groups (the facade's `send` does not expand them),
        // left out before the list is cut.
        TriggerKind::User => {
            core::match_people(ws, rid, members.as_deref().map_or(&[], |m| m), q, false)
        }
        // A longer name is not shown: it takes none of the places, and is
        // not lower-cased or ranked.
        TriggerKind::Room => core::match_rooms_within(ws, q, MAX_ID_LEN),
        TriggerKind::Emoji => core::match_emoji(ws, q),
        TriggerKind::Command => {
            core::match_commands(ws, rid, commands.as_deref().map_or(&[], |c| c), q)
        }
        TriggerKind::Canned => return None,
    };
    let remote_items = match remote {
        Remote::None => Vec::new(),
        Remote::Users(l) => core::remote_users(ws, l.clone()),
        Remote::Rooms(l) => core::remote_rooms(l.clone()),
    };
    let shown = |items: Vec<Item>| -> Vec<Item> {
        items.into_iter().filter(|i| dto::shown(i, url)).collect()
    };
    let items = core::merge_items(shown(local), &shown(remote_items));
    let rids = room_ids(ws, &items, remote);
    let lookup = |name: &str| rids.get(name).cloned();
    let cx = dto::Cx {
        url,
        real_names,
        rids: &lookup,
    };
    Some(Suggestions {
        kind,
        start: asked.start,
        end: asked.end,
        items: items.iter().filter_map(|i| dto::record(i, &cx)).collect(),
        pending,
    })
}

/// The ids of the rooms `items` name: from the server's answer, else from
/// the workspace (one pass over its rooms).
fn room_ids(
    ws: &rustket_core::Workspace,
    items: &[Item],
    remote: &Remote,
) -> HashMap<String, String> {
    let names: HashSet<&str> = items
        .iter()
        .filter_map(|i| match i {
            Item::Room { name, .. } => Some(name.as_str()),
            _ => None,
        })
        .collect();
    let mut ids = HashMap::new();
    if names.is_empty() {
        return ids;
    }
    if let Remote::Rooms(list) = remote {
        for r in list {
            if let Some(n) = r.name.as_deref().filter(|n| names.contains(n)) {
                ids.entry(n.to_owned()).or_insert_with(|| r.id.clone());
            }
        }
    }
    for (rid, e) in ws.rooms() {
        let n = e.name();
        // The names are at most `MAX_ID_LEN` bytes: a longer one is not
        // hashed.
        if n.len() <= MAX_ID_LEN
            && names.contains(n)
            && matches!(e.room_type(), RoomType::Channel | RoomType::Private)
        {
            ids.entry(n.to_owned()).or_insert_with(|| rid.clone());
        }
    }
    ids
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::account::actor::tests::{app, bare_actor};
    use rustket_core::ServerId;
    use rustket_core::mention_groups::{MentionGroupBlob, MentionGroupEdit};

    /// The mention groups are left out before the list is cut to ten: a
    /// people list is not shorter because groups matched. Only the
    /// commands the facade runs are suggested.
    #[test]
    fn groups_go_before_the_cut_and_commands_that_do_not_run() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _rt = rt.enter();
        let (_rk, app, _listener) = app();
        let (mut actor, _cmd_tx) = bare_actor(&app, ServerId("s1".into()), "http://127.0.0.1:1");
        let mut groups = MentionGroupBlob::default();
        for (i, name) in ["aa", "ab", "ac"].into_iter().enumerate() {
            let edit = MentionGroupEdit::Upsert {
                id: format!("g{i}"),
                name: name.into(),
                members: vec!["bob".into()],
            };
            groups
                .edit(&MentionGroupBlob::default(), &edit, 1, "dev")
                .unwrap();
        }
        actor.ws.set_mention_group_overlay(groups);
        assert_eq!(actor.ws.mention_groups().matching("a").count(), 3);
        let members = (0..12)
            .map(|i| UserSummary {
                id: format!("u{i}"),
                username: Some(format!("a{i:02}")),
                ..UserSummary::default()
            })
            .collect();
        store_members(&mut actor, "r".into(), members);
        let asked = |kind, query: &str| Asked {
            kind,
            query: query.into(),
            start: 0,
            end: 1,
        };
        let got = build(
            &mut actor,
            "r",
            &asked(TriggerKind::User, "a"),
            &Remote::None,
            false,
        )
        .unwrap();
        let inserts: Vec<&str> = got.items.iter().map(|i| i.insert.as_str()).collect();
        assert_eq!(
            inserts,
            [
                "@a00", "@a01", "@a02", "@a03", "@a04", "@a05", "@a06", "@a07", "@a08", "@a09"
            ]
        );
        let command = |name: &str, client_only: bool, app: bool| SlashCommand {
            command: name.into(),
            client_only,
            app_id: app.then(|| "app-1".into()),
            ..SlashCommand::default()
        };
        let list = vec![
            command("topic", false, false),
            command("status", true, false),
            command("poll", false, true),
        ];
        actor.rooms.suggest.commands_loading = Some(7);
        let epoch = actor.epoch;
        done(
            &mut actor,
            SuggestDone::Commands {
                epoch,
                load: 7,
                result: Some(Ok(list)),
            },
        );
        let got = build(
            &mut actor,
            "r",
            &asked(TriggerKind::Command, ""),
            &Remote::None,
            false,
        )
        .unwrap();
        let inserts: Vec<&str> = got.items.iter().map(|i| i.insert.as_str()).collect();
        assert_eq!(inserts, ["/status", "/topic"]);
    }
}

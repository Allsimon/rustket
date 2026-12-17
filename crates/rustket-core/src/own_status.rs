//! Rules of the user's own status: which statuses and custom statuses the
//! server offers, the status text and its recently used list, and what a
//! `users.setStatus` sends to keep or clear the current status.

use rocketchat::RcDate;
use rocketchat::models::{CustomUserStatus, UserStatus};

use crate::Workspace;

/// Longest status text the server accepts.
pub const MAX_TEXT: usize = 120;
/// Most recent custom status texts kept.
pub const MAX_RECENT: usize = crate::config::MAX_RECENT_STATUS_TEXTS;

/// The server does not clear statuses itself (before Rocket.Chat 8.6, and
/// no server-side expiry seen): "Clear after" is kept by the app.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the server does not clear statuses")]
pub struct NoServerExpiry;

/// Whether `Accounts_AllowInvisibleStatusOption` allows "invisible".
pub fn invisible_allowed(ws: &Workspace) -> bool {
    ws.settings()
        .bool_or("Accounts_AllowInvisibleStatusOption", true)
}

/// Whether `Accounts_AllowUserStatusMessageChange` allows status texts.
pub fn text_allowed(ws: &Workspace) -> bool {
    ws.settings()
        .bool_or("Accounts_AllowUserStatusMessageChange", true)
}

/// Statuses offered on this server, in menu order.
pub fn offered(ws: &Workspace) -> Vec<UserStatus> {
    let mut v = vec![UserStatus::Online, UserStatus::Away, UserStatus::Busy];
    if invisible_allowed(ws) {
        v.push(UserStatus::Offline);
    }
    v
}

/// The server's custom statuses this user may pick: none when status texts
/// are not allowed (a custom status is a text), no invisible ones when
/// invisible is not allowed.
pub fn offered_custom(ws: &Workspace) -> Vec<&CustomUserStatus> {
    if !text_allowed(ws) {
        return Vec::new();
    }
    let invisible = invisible_allowed(ws);
    ws.custom_statuses()
        .filter(|c| invisible || c.status_type != UserStatus::Offline)
        .collect()
}

/// The own status text (empty without one).
pub fn my_text(ws: &Workspace) -> String {
    ws.me()
        .and_then(|m| m.status_text.clone())
        .unwrap_or_default()
}

/// The own status text was cut by the gate: shown, never sent back.
pub fn text_cut(ws: &Workspace) -> bool {
    ws.me()
        .is_some_and(|m| crate::permissions::own_profile_locks(m).status_text)
}

/// `users.setStatus` arguments (status, text; `None`: kept) that set the
/// current status again, which drops its server expiry: the chosen status
/// alone, so the text stays without the text permission
/// (`Accounts_AllowUserStatusMessageChange` refuses any non-empty text);
/// the text alone when the chosen status is not known (the server keeps
/// `statusDefault`).
pub fn keep_status_args(ws: &Workspace) -> (Option<UserStatus>, Option<String>) {
    match ws.my_chosen_status() {
        Some(st) => (Some(st), None),
        None => (None, Some(my_text(ws))),
    }
}

/// Adds `text` to the front of `recent` (deduplicated, bounded).
pub fn remember(recent: &mut Vec<String>, text: &str) {
    let text = text.trim();
    if text.is_empty() {
        return;
    }
    recent.retain(|r| r != text);
    recent.insert(0, text.to_owned());
    recent.truncate(MAX_RECENT);
}

/// The `expiresAt` of a status set now that clears at `at_ms` (UTC ms;
/// `None`: it does not clear), where the server clears statuses
/// ([`Workspace::status_expiry_on_server`]); [`NoServerExpiry`] elsewhere.
pub fn expiry_to_send(
    ws: &Workspace,
    at_ms: Option<i64>,
) -> Result<Option<RcDate>, NoServerExpiry> {
    if ws.status_expiry_on_server() {
        Ok(at_ms.and_then(RcDate::from_millis))
    } else {
        Err(NoServerExpiry)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::workspace::Change;
    use serde_json::json;

    fn ws() -> Workspace {
        let mut ws = Workspace::new();
        ws.apply_me(
            serde_json::from_value(json!({
                "_id": "me", "username": "me", "status": "online", "statusText": "Lunch"
            }))
            .unwrap(),
        );
        ws
    }

    fn set(ws: &mut Workspace, id: &str, value: bool) {
        ws.apply_setting(
            Change::Inserted,
            serde_json::from_value(json!({"_id": id, "value": value})).unwrap(),
        );
    }

    fn customs(ws: &mut Workspace) {
        for (id, ty) in [("c1", "busy"), ("c2", "offline")] {
            ws.apply_custom_status(
                Change::Inserted,
                serde_json::from_value(json!({"_id": id, "name": id, "statusType": ty})).unwrap(),
            );
        }
    }

    fn ids(ws: &Workspace) -> Vec<String> {
        let mut v: Vec<String> = offered_custom(ws).iter().map(|c| c.id.clone()).collect();
        v.sort();
        v
    }

    #[test]
    fn offered_follows_the_invisible_setting() {
        let mut ws = ws();
        assert_eq!(
            offered(&ws),
            [
                UserStatus::Online,
                UserStatus::Away,
                UserStatus::Busy,
                UserStatus::Offline
            ]
        );
        set(&mut ws, "Accounts_AllowInvisibleStatusOption", false);
        assert!(!invisible_allowed(&ws));
        assert_eq!(
            offered(&ws),
            [UserStatus::Online, UserStatus::Away, UserStatus::Busy]
        );
    }

    #[test]
    fn custom_statuses_need_the_text_permission() {
        let mut ws = ws();
        customs(&mut ws);
        assert_eq!(ids(&ws), ["c1", "c2"]);
        set(&mut ws, "Accounts_AllowUserStatusMessageChange", false);
        assert!(!text_allowed(&ws));
        assert!(offered_custom(&ws).is_empty());
    }

    #[test]
    fn offline_custom_statuses_need_invisible() {
        let mut ws = ws();
        customs(&mut ws);
        set(&mut ws, "Accounts_AllowInvisibleStatusOption", false);
        assert_eq!(ids(&ws), ["c1"]);
    }

    #[test]
    fn remember_trims_dedupes_and_keeps_five() {
        let mut r = Vec::new();
        for t in ["a", "b", "a", " ", "c", "d", " e ", "f"] {
            remember(&mut r, t);
        }
        assert_eq!(r, ["f", "e", "d", "c", "a"]);
        assert_eq!(MAX_RECENT, 5);
    }

    #[test]
    fn keep_status_args_sends_the_chosen_status_alone() {
        let mut ws = ws();
        ws.apply_me(
            serde_json::from_value(json!({
                "_id": "me", "username": "me", "status": "busy",
                "statusDefault": "busy", "statusText": "Vacation"
            }))
            .unwrap(),
        );
        assert_eq!(keep_status_args(&ws), (Some(UserStatus::Busy), None));
    }

    #[test]
    fn keep_status_args_without_a_chosen_status_sends_the_text() {
        let mut ws = ws();
        ws.apply_me(
            serde_json::from_value(json!({
                "_id": "me", "username": "me", "status": "offline", "statusText": "Vacation"
            }))
            .unwrap(),
        );
        assert_eq!(keep_status_args(&ws), (None, Some("Vacation".to_owned())));
    }

    #[test]
    fn a_cut_text_is_reported() {
        let mut ws = ws();
        assert!(!text_cut(&ws));
        assert_eq!(my_text(&ws), "Lunch");
        ws.apply_me(
            serde_json::from_value(json!({
                "_id": "me", "username": "me", "status": "online",
                "statusText": "s".repeat(600)
            }))
            .unwrap(),
        );
        assert!(text_cut(&ws));
    }

    #[test]
    fn expiry_is_refused_where_the_server_does_not_clear() {
        let mut ws = ws();
        let at = chrono::Utc::now().timestamp_millis() + 3_600_000;
        assert_eq!(expiry_to_send(&ws, Some(at)), Err(NoServerExpiry));
        assert_eq!(expiry_to_send(&ws, None), Err(NoServerExpiry));
        ws.apply_me(
            serde_json::from_value(json!({
                "_id": "me", "username": "me", "status": "busy",
                "statusExpiresAt": RcDate::from_millis(at).unwrap().to_iso()
            }))
            .unwrap(),
        );
        assert_eq!(
            expiry_to_send(&ws, Some(at))
                .unwrap()
                .map(|d| d.timestamp_millis()),
            Some(at)
        );
        assert_eq!(expiry_to_send(&ws, None), Ok(None));
    }
}

//! When a room's encryption may be switched and its key reset (the web's
//! `useE2EERoomAction` and `canResetRoomKey`, `docs/e2e.md` §7.5, §11.18),
//! and why a reset of the room key failed, as kinds the apps word.

use rocketchat::models::RoomType;

use super::outgoing;
use super::{E2eManagerError, RoomE2eState};
use crate::Workspace;
use crate::permissions::has_permission;

/// The permission behind the switch and the key reset.
pub const TOGGLE_PERMISSION: &str = "toggle-room-e2e-encryption";

fn encrypted(ws: &Workspace, rid: &str) -> bool {
    ws.room(rid).is_some_and(|e| e.is_encrypted())
}

/// The room's encryption may be switched (on when it is off, off when it is
/// on): `E2E_Enable`, a private group or a direct message the user is in,
/// in a group the permissions `edit-room` and
/// [`TOGGLE_PERMISSION`], and the account's keys ready unless the room is
/// encrypted already (switching off needs no keys).
pub fn can_toggle(ws: &Workspace, rid: &str) -> bool {
    let Some(t) = ws.room(rid).map(|e| e.room_type()) else {
        return false;
    };
    let account_ready = ws.e2e().is_some_and(|m| m.account_state().is_ready());
    outgoing::settings(ws).enabled
        && matches!(t, RoomType::Private | RoomType::Direct)
        && ws.subscription(rid).is_some()
        && (t == RoomType::Direct
            || (has_permission(ws, "edit-room", Some(rid))
                && has_permission(ws, TOGGLE_PERMISSION, Some(rid))))
        && (account_ready || encrypted(ws, rid))
}

/// The room is federated (`room.federated`): its encryption is not
/// switched there (the web's `E2E_unavailable_for_federation`; the desktop
/// shows the item disabled).
pub fn federated(ws: &Workspace, rid: &str) -> bool {
    ws.room(rid)
        .and_then(|e| e.room.as_ref())
        .and_then(|r| r.federated)
        == Some(true)
}

/// The switch may be used: [`can_toggle`] in a room that is not
/// [`federated`]. A host that cannot show a disabled item offers exactly
/// this.
pub fn toggle_offered(ws: &Workspace, rid: &str) -> bool {
    can_toggle(ws, rid) && !federated(ws, rid)
}

/// A reset of the room key may be offered: `E2E_Enable`, the account's keys
/// ready, an encrypted room with a key id, [`TOGGLE_PERMISSION`] (in direct
/// messages too: the server asks for it there as well), and the room's key
/// not being set up on this device right now.
pub fn can_reset(ws: &Workspace, rid: &str) -> bool {
    let Some(mgr) = ws.e2e() else {
        return false;
    };
    let has_kid = ws
        .room(rid)
        .and_then(|e| e.room.as_ref())
        .is_some_and(|r| r.e2e_key_id.is_some());
    outgoing::settings(ws).enabled
        && mgr.account_state().is_ready()
        && encrypted(ws, rid)
        && has_kid
        && has_permission(ws, TOGGLE_PERMISSION, Some(rid))
        && matches!(
            mgr.room_state(rid),
            RoomE2eState::NotStarted
                | RoomE2eState::Disabled
                | RoomE2eState::Error(_)
                | RoomE2eState::WaitingKeys
        )
}

/// Why a reset of the room key was refused by the manager, where the apps
/// say more than the error's kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResetRefusal {
    /// The account's keys are not loaded on this device.
    NotReady,
    /// The room has no key yet: nothing to reset.
    NoKey,
}

impl ResetRefusal {
    /// The refusal `e` stands for, if it is one of these.
    pub fn of(e: &E2eManagerError) -> Option<Self> {
        match e {
            E2eManagerError::NoRoomKeyId => Some(Self::NoKey),
            E2eManagerError::NotReady => Some(Self::NotReady),
            _ => None,
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::workspace::Change;
    use rocketchat::models::{Permission, Room, Setting, Subscription};

    fn ws(t: RoomType, encrypted: bool, perms: bool) -> Workspace {
        let mut w = Workspace::new();
        w.apply_setting(
            Change::Updated,
            Setting {
                id: "E2E_Enable".into(),
                value: serde_json::json!(true),
                ..Default::default()
            },
        );
        w.apply_room(
            Change::Inserted,
            Room {
                id: "r".into(),
                t,
                encrypted: Some(encrypted),
                ..Default::default()
            },
        );
        w.apply_subscription(
            Change::Inserted,
            Subscription {
                rid: "r".into(),
                t,
                roles: Some(vec!["owner".into()]),
                ..Default::default()
            },
        );
        if perms {
            for p in ["edit-room", TOGGLE_PERMISSION] {
                w.apply_permission(
                    Change::Inserted,
                    Permission {
                        id: p.into(),
                        roles: vec!["owner".into()],
                        ..Default::default()
                    },
                );
            }
        }
        w
    }

    #[test]
    fn toggle_gating_follows_the_web() {
        // Encrypted private room, owner with the permissions.
        assert!(can_toggle(&ws(RoomType::Private, true, true), "r"));
        // Not encrypted and the account is not ready: hidden.
        assert!(!can_toggle(&ws(RoomType::Private, false, true), "r"));
        // Without permissions in a group: hidden; DMs need none.
        assert!(!can_toggle(&ws(RoomType::Private, true, false), "r"));
        assert!(can_toggle(&ws(RoomType::Direct, true, false), "r"));
        // Public channels cannot be encrypted.
        assert!(!can_toggle(&ws(RoomType::Channel, true, true), "r"));
        // E2E off on the server: hidden.
        let mut off = ws(RoomType::Private, true, true);
        off.apply_setting(
            Change::Updated,
            Setting {
                id: "E2E_Enable".into(),
                value: serde_json::json!(false),
                ..Default::default()
            },
        );
        assert!(!can_toggle(&off, "r"));
        // An unknown room: hidden.
        assert!(!can_toggle(&ws(RoomType::Private, true, true), "other"));
        // No reset without a running manager.
        assert!(!can_reset(&ws(RoomType::Private, true, true), "r"));
    }

    #[test]
    fn a_federated_room_is_not_switched() {
        let mut w = ws(RoomType::Private, true, true);
        assert!(toggle_offered(&w, "r") && !federated(&w, "r"));
        let mut r = w.room("r").unwrap().room.clone().unwrap();
        r.federated = Some(true);
        w.apply_room(Change::Updated, r);
        assert!(federated(&w, "r"));
        // Still listed (the desktop shows it disabled), not offered.
        assert!(can_toggle(&w, "r"));
        assert!(!toggle_offered(&w, "r"));
    }

    #[test]
    fn reset_refusals_are_kinds() {
        assert_eq!(
            ResetRefusal::of(&E2eManagerError::NoRoomKeyId),
            Some(ResetRefusal::NoKey)
        );
        assert_eq!(
            ResetRefusal::of(&E2eManagerError::NotReady),
            Some(ResetRefusal::NotReady)
        );
        assert_eq!(ResetRefusal::of(&E2eManagerError::Disabled), None);
    }
}

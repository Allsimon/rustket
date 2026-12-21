//! What a person does with the encryption keys themselves (`docs/mobile.md`,
//! "Changing the keys"): the rules of a new passphrase, its change, the
//! reset of the own keys, a reset of a room's key, and the room's switch
//! (`room_actions` runs that one; its state rules are here).
//!
//! Each call is a command to the actor, checked there and answered once the
//! state that shows its outcome is published; its key operation runs in a
//! task of its own, so a caller that stops waiting never stops it halfway.
//!
//! The change (`E2eManager::change_passphrase`) is offered while the keys are
//! loaded (`Ready`, `PassphraseToSave`: the desktop's and the web's rule).
//! The new passphrase is a `Zeroizing` value from the call on and dropped at
//! the end of its task; it goes into the key backup only.
//!
//! The reset (`E2eManager::reset_own_keys`, `users.resetE2EKey`) carries the
//! second factor as `change_password` does. Once the server said yes it has
//! revoked every login token of the user: the core's manager deletes the
//! cached key and a pending passphrase right then (not once the account
//! signed out since: `GuardedStore`), and the account signs out
//! on this device as an explicit sign-out does, without a request that needs
//! the dead token (`signout::keys_reset`): the token, the private key and the
//! pending passphrase are marked for deletion and purged (under
//! `secret_writes`), the kept-passphrase list does not keep it. When the
//! server's own end of the session (its connections close with the reset)
//! signed the account out first, which keeps a pending passphrase, that
//! passphrase is marked and purged then.

use std::sync::atomic::Ordering;

use rocketchat::TwoFactorMethod;
use rocketchat::auth::TwoFactorCode;
use rocketchat::e2e::Zeroizing;
use rocketchat::models::User;
use rustket_core::Change;
use rustket_core::Workspace;
use rustket_core::accounts::account_e2e_pending_key;
use rustket_core::e2e::outgoing;
use rustket_core::e2e::passphrase::{PassphraseRule, passphrase_acceptable, passphrase_rules};
use rustket_core::e2e::room_menu::{self, ResetRefusal};
use rustket_core::e2e::{E2eFailureKind, E2eManager, E2eManagerError};

use super::super::Account;
use super::super::actor::{Actor, Cmd, Done, Reply};
use super::super::credentials::{MAX_SECRET, ME_READ_BOUND};
use super::super::rooms::{answer, handle_of};
use super::super::signout;
use super::{E2eCmd, E2eDone, KeyError};
use crate::FfiError;
use crate::dto::account::Encryption;
use crate::dto::encryption::{PassphraseRuleCheck, PassphraseRuleKind, PassphraseRules};
use crate::dto::own::CredentialFactor;
use crate::error::Refusal;

/// The key calls. No `Debug`: they carry a passphrase or a second factor.
pub(crate) enum KeysCmd {
    /// `Account.encryption_change_passphrase`.
    Change {
        passphrase: Zeroizing<String>,
        reply: Reply<()>,
    },
    /// `Account.encryption_reset_keys`.
    Reset {
        factor: CredentialFactor,
        proof: Option<Zeroizing<String>>,
        reply: Reply<()>,
    },
}

/// The ends of the key operations' tasks.
pub(crate) enum KeysDone {
    /// A change ended (`generation`: the manager's it ran on).
    Changed {
        generation: u64,
        result: Result<(), KeyError>,
        reply: Reply<()>,
    },
    /// A reset of the own keys ended for user `uid`; `signouts`: the
    /// account's sign-out count when it started.
    Reset {
        uid: String,
        signouts: u64,
        result: Result<(), ResetFailure>,
        /// The factor's method sent with it.
        sent: Option<TwoFactorMethod>,
        /// The own record read again when the server asked for another
        /// factor.
        fresh: Option<Box<User>>,
        reply: Reply<()>,
    },
    /// A reset of room `rid`'s key ended.
    RoomKeyReset {
        rid: String,
        result: Result<(), RoomKeyFailure>,
        reply: Reply<()>,
    },
}

/// How a reset of the own keys failed.
pub(crate) enum ResetFailure {
    /// The server's answer (its words are never shown).
    Rest(rocketchat::Error),
    Other(E2eFailureKind),
}

/// How a reset of a room key failed.
pub(crate) enum RoomKeyFailure {
    Refused(ResetRefusal),
    Rest(rocketchat::Error),
    Other(E2eFailureKind),
}

/// The key operations running (one of each at a time, a room key's reset
/// one per room).
#[derive(Default)]
pub(crate) struct KeysState {
    changing: bool,
    resetting: bool,
    resetting_rooms: std::collections::HashSet<String>,
}

fn refused(refusal: Refusal) -> FfiError {
    FfiError::Refused { refusal }
}

/// The rules of `candidate` as the record shows them.
pub(crate) fn rules_of(candidate: &str) -> PassphraseRules {
    let rules: Vec<PassphraseRuleCheck> = passphrase_rules(candidate)
        .iter()
        .map(|(rule, met)| PassphraseRuleCheck {
            rule: match rule {
                PassphraseRule::Length => PassphraseRuleKind::Length,
                PassphraseRule::Lowercase => PassphraseRuleKind::Lowercase,
                PassphraseRule::Uppercase => PassphraseRuleKind::Uppercase,
                PassphraseRule::Digit => PassphraseRuleKind::Digit,
                PassphraseRule::Special => PassphraseRuleKind::Special,
                PassphraseRule::Ascii => PassphraseRuleKind::Ascii,
            },
            met: *met,
        })
        .collect();
    let all_met = rules.iter().all(|r| r.met);
    PassphraseRules { rules, all_met }
}

pub(super) fn handle(actor: &mut Actor, cmd: KeysCmd) {
    match cmd {
        KeysCmd::Change { passphrase, reply } => change(actor, passphrase, reply),
        KeysCmd::Reset {
            factor,
            proof,
            reply,
        } => reset(actor, factor, proof, reply),
    }
}

pub(super) fn done(actor: &mut Actor, done: KeysDone) {
    match done {
        KeysDone::Changed {
            generation,
            result,
            reply,
        } => changed(actor, generation, result, reply),
        KeysDone::Reset {
            uid,
            signouts,
            result,
            sent,
            fresh,
            reply,
        } => reset_ended(actor, (&uid, signouts), result, sent.as_ref(), fresh, reply),
        KeysDone::RoomKeyReset { rid, result, reply } => {
            actor.e2e.keys.resetting_rooms.remove(&rid);
            actor.e2e.rev += 1;
            let r = result.map_err(|f| match f {
                RoomKeyFailure::Refused(r) => room_key_refusal(r),
                RoomKeyFailure::Rest(e) => FfiError::of_action(&e),
                RoomKeyFailure::Other(kind) => super::failure_error(kind),
            });
            answer(actor, reply, r);
        }
    }
}

// --- the change of the passphrase ---------------------------------------------

/// `encryption_change_passphrase`: refused unless the keys are loaded, while
/// another change runs, and when the candidate misses a rule (nothing sent);
/// otherwise the core's change in a task of its own.
fn change(actor: &mut Actor, passphrase: Zeroizing<String>, reply: Reply<()>) {
    let mgr = match super::manager_in(actor, |e| {
        matches!(e, Encryption::Ready | Encryption::PassphraseToSave)
    }) {
        Ok(m) => m,
        Err(e) => return answer(actor, reply, Err(e)),
    };
    if actor.e2e.keys.changing {
        return answer(actor, reply, Err(super::not_waiting()));
    }
    if !passphrase_acceptable(&passphrase) {
        return answer(
            actor,
            reply,
            Err(refused(Refusal::EncryptionPassphraseWeak)),
        );
    }
    actor.e2e.keys.changing = true;
    let (tx, generation) = (actor.done_tx.clone(), actor.e2e.generation);
    // Not aborted at a stop: the core ends it at its checks, and a backup
    // the server took is never left with a stale passphrase waiting.
    tokio::spawn(async move {
        let result = mgr.change_passphrase(&passphrase).await;
        drop(passphrase);
        let result = result.map_err(KeyError::from);
        let _ = tx.send(Done::E2e(E2eDone::Keys(KeysDone::Changed {
            generation,
            result,
            reply,
        })));
    });
}

/// A change ended: the user's passphrase is no longer kept apart, and a
/// pending one is marked for deletion and purged (the core deleted it, a
/// failed delete is retried by the purge; after the server took the new
/// backup it opens nothing); the caller answered after the publish. A
/// manager stopped meanwhile answers as an unlock does (`NotConnected`, or
/// `NotSignedIn`), and a manager that started since starts again: it may
/// have read the pending passphrase before the change deleted it and would
/// offer one that no longer opens the backup. A change that failed with its
/// outcome unknown (`Network`, `Server`) while a passphrase waits to be saved
/// starts the manager again too: the upload may have reached the server, and
/// the start offers the passphrase only while it opens the backup there.
fn changed(actor: &mut Actor, generation: u64, result: Result<(), KeyError>, reply: Reply<()>) {
    actor.e2e.keys.changing = false;
    actor.e2e.rev += 1;
    let r = if generation != actor.e2e.generation {
        let _ = super::queue_start(actor);
        Err(super::gone(actor))
    } else {
        if matches!(
            result,
            Err(KeyError::Failed(
                E2eFailureKind::Network | E2eFailureKind::Server
            ))
        ) && super::encryption(actor) == Encryption::PassphraseToSave
        {
            let _ = super::queue_start(actor);
        }
        super::key_result(result)
    };
    if r.is_ok()
        && let Some(uid) = actor.credentials.as_ref().map(|c| c.user_id.clone())
    {
        let sid = actor.sid.clone();
        let key = account_e2e_pending_key(&sid, &uid);
        let edited = actor.with_app(|app| {
            app.config.edit(|c| {
                c.mark_secret_deletion(&key);
                signout::unkeep_passphrase(c, &sid, &uid);
            })
        });
        if let Some(Err(e)) = edited {
            tracing::warn!(server = %sid, error = %e, "the old passphrase was not marked for deletion");
        }
        actor.with_app(|app| signout::request_purge(app, None));
    }
    answer(actor, reply, r);
}

// --- the reset of the own keys -------------------------------------------------

/// The second factor of `factor` from `proof`, as `change_password` sends
/// it: the current password as its SHA-256, a code trimmed; `None` for
/// `CredentialFactor::None` (a proof is ignored).
fn factor_code(
    factor: CredentialFactor,
    proof: Option<&str>,
) -> Result<Option<TwoFactorCode>, FfiError> {
    let method = match factor {
        CredentialFactor::None => return Ok(None),
        CredentialFactor::Password => None,
        CredentialFactor::Totp => Some(TwoFactorMethod::Totp),
        CredentialFactor::Email => Some(TwoFactorMethod::Email),
    };
    let given = match (method.is_some(), proof) {
        (_, None) => "",
        (false, Some(p)) => p,
        (true, Some(p)) => p.trim(),
    };
    if given.is_empty() || given.len() > MAX_SECRET {
        return Err(FfiError::invalid_argument(
            "the reset needs its second factor (at most 1024 bytes)",
        ));
    }
    Ok(Some(match method {
        None => TwoFactorCode::password(given),
        Some(m) => TwoFactorCode::new(given, m),
    }))
}

/// `encryption_reset_keys`: while a session runs and encryption is on (any
/// state of it, a forgotten passphrase included); one at a time.
fn reset(
    actor: &mut Actor,
    factor: CredentialFactor,
    proof: Option<Zeroizing<String>>,
    reply: Reply<()>,
) {
    let prepared = (|| {
        let mgr = super::manager(actor)?;
        let uid = actor
            .credentials
            .as_ref()
            .map(|c| c.user_id.clone())
            .ok_or(FfiError::NotSignedIn)?;
        let on = outgoing::settings_loaded(&actor.ws) && outgoing::settings(&actor.ws).enabled;
        if !on
            || matches!(
                super::encryption(actor),
                Encryption::Off | Encryption::ReadOnly
            )
            || actor.e2e.keys.resetting
        {
            return Err(super::not_waiting());
        }
        actor.check_cleartext()?;
        let code = factor_code(factor, proof.as_deref().map(|p| p.as_str()))?;
        Ok((mgr, uid, code))
    })();
    drop(proof);
    let (mgr, uid, code) = match prepared {
        Ok(p) => p,
        Err(e) => return answer(actor, reply, Err(e)),
    };
    actor.e2e.keys.resetting = true;
    let tx = actor.done_tx.clone();
    let signouts = actor.shared.signouts.load(Ordering::SeqCst);
    tokio::spawn(run_reset(mgr, (uid, signouts), code, tx, reply));
}

async fn run_reset(
    mgr: E2eManager,
    (uid, signouts): (String, u64),
    code: Option<TwoFactorCode>,
    tx: tokio::sync::mpsc::UnboundedSender<Done>,
    reply: Reply<()>,
) {
    let sent = code.as_ref().map(|c| c.method.clone());
    let result = mgr.reset_own_keys(code.as_ref()).await;
    drop(code);
    let (result, fresh) = match result {
        Ok(()) => (Ok(()), None),
        Err(E2eManagerError::Rest(e)) => {
            // Another factor wanted: the own record is read again (bounded),
            // so that `profile()` names it.
            let fresh = if FfiError::factor_moved(&e, sent.as_ref()) {
                tokio::time::timeout(ME_READ_BOUND, mgr.api().me())
                    .await
                    .ok()
                    .and_then(Result::ok)
                    .map(Box::new)
            } else {
                None
            };
            (Err(ResetFailure::Rest(e)), fresh)
        }
        Err(e) => (Err(ResetFailure::Other(e.failure_kind())), None),
    };
    let _ = tx.send(Done::E2e(E2eDone::Keys(KeysDone::Reset {
        uid,
        signouts,
        result,
        sent,
        fresh,
        reply,
    })));
}

fn reset_ended(
    actor: &mut Actor,
    (uid, signouts): (&str, u64),
    result: Result<(), ResetFailure>,
    sent: Option<&TwoFactorMethod>,
    fresh: Option<Box<User>>,
    reply: Reply<()>,
) {
    actor.e2e.keys.resetting = false;
    actor.e2e.rev += 1;
    match result {
        Ok(()) => {
            tracing::info!(server = %actor.sid, "the own encryption keys were reset");
            signout::keys_reset(actor, uid, signouts, reply);
        }
        Err(ResetFailure::Rest(e)) => {
            let e = FfiError::of_credentials(&e, sent);
            if e == refused(Refusal::SecondFactorRequired)
                && let Some(me) = fresh
                && actor.ws.user_id() == Some(me.id.as_str())
            {
                actor.ws.apply_me(*me);
            }
            tracing::debug!(
                server = %actor.sid,
                kind = ?crate::error::ErrorInfo::from(&e).kind,
                "the reset of the own encryption keys failed"
            );
            answer(actor, reply, Err(e));
        }
        Err(ResetFailure::Other(kind)) => answer(actor, reply, Err(super::failure_error(kind))),
    }
}

// --- a room's key -----------------------------------------------------------

fn room_key_refusal(r: ResetRefusal) -> FfiError {
    match r {
        ResetRefusal::NotReady => super::not_waiting(),
        ResetRefusal::NoKey => refused(Refusal::EncryptionRoomNoKey),
    }
}

/// Why a reset of `rid`'s key is not offered now, by the core's rule: the
/// account's keys not loaded (`EncryptionNotWaiting`), the room without a
/// key yet (`EncryptionRoomNoKey`), anything else (`NotAllowed`).
fn room_key_blocked(ws: &Workspace, rid: &str) -> Option<FfiError> {
    if room_menu::can_reset(ws, rid) {
        return None;
    }
    let ready = ws.e2e().is_some_and(|m| m.account_state().is_ready());
    let kid = ws
        .room(rid)
        .and_then(|e| e.room.as_ref())
        .is_some_and(|r| r.e2e_key_id.is_some());
    let encrypted = ws.room(rid).is_some_and(|e| e.is_encrypted());
    Some(if !ready {
        room_key_refusal(ResetRefusal::NotReady)
    } else if encrypted && !kid {
        room_key_refusal(ResetRefusal::NoKey)
    } else {
        refused(Refusal::NotAllowed)
    })
}

/// `Room.reset_encryption_key`: where `RoomEncryption.can_reset_key` offers
/// it, the core's `reset_room_key` in a task of its own; one per room at a
/// time (a second call while one runs is refused `EncryptionNotWaiting`, as
/// a second change or reset of the own keys is: the first one's new key
/// would be replaced at once).
pub(in crate::account) fn reset_room_key(actor: &mut Actor, handle: u64, reply: Reply<()>) {
    let prepared = (|| {
        if !actor.is_signed_in() {
            return Err(FfiError::NotSignedIn);
        }
        let (rid, _) = handle_of(actor, handle)?;
        if actor.ws.room(&rid).is_none() {
            return Err(FfiError::UnknownRoom);
        }
        let mgr = super::manager(actor)?;
        if let Some(e) = room_key_blocked(&actor.ws, &rid) {
            return Err(e);
        }
        if actor.e2e.keys.resetting_rooms.contains(&rid) {
            return Err(super::not_waiting());
        }
        Ok((mgr, rid))
    })();
    let (mgr, rid) = match prepared {
        Ok(p) => p,
        Err(e) => return answer(actor, reply, Err(e)),
    };
    actor.e2e.keys.resetting_rooms.insert(rid.clone());
    let tx = actor.done_tx.clone();
    tokio::spawn(async move {
        let result = mgr.reset_room_key(&rid).await.map_err(|e| {
            if let Some(r) = ResetRefusal::of(&e) {
                return RoomKeyFailure::Refused(r);
            }
            match e {
                E2eManagerError::Rest(e) => RoomKeyFailure::Rest(e),
                other => RoomKeyFailure::Other(other.failure_kind()),
            }
        });
        let _ = tx.send(Done::E2e(E2eDone::Keys(KeysDone::RoomKeyReset {
            rid,
            result,
            reply,
        })));
    });
}

// --- a room's switch (run by `room_actions`) ----------------------------------

/// Whether `Room.set_encrypted(on)` may run on `rid`: the core's
/// `toggle_offered` (`can_toggle`, not federated: the desktop shows the item
/// disabled there), and a manager running (the desktop's precondition).
pub(in crate::account) fn toggle_refusal(actor: &Actor, rid: &str) -> Option<FfiError> {
    if !room_menu::toggle_offered(&actor.ws, rid) {
        return Some(refused(Refusal::NotAllowed));
    }
    if actor.ws.e2e().is_none() {
        return Some(FfiError::NotConnected);
    }
    None
}

/// What the state says of switching `rid` to `on`, as `settings::shows`.
pub(in crate::account) fn encrypted_shows(
    ws: &Workspace,
    rid: &str,
    on: bool,
) -> Option<Result<(), FfiError>> {
    let Some(entry) = ws.room(rid) else {
        return Some(Err(FfiError::UnknownRoom));
    };
    entry.room.as_ref()?;
    (entry.is_encrypted() == on).then_some(Ok(()))
}

/// The server switched `rid` to `on` and its change did not come: applied to
/// the account's copy of the room's record when that is still the copy the
/// request started from (`updated_at`).
pub(in crate::account) fn encrypted_settle(
    ws: &mut Workspace,
    rid: &str,
    on: bool,
    before: Option<rocketchat::RcDate>,
) {
    let Some(mut r) = ws
        .room(rid)
        .and_then(|e| e.room.clone())
        .filter(|r| r.updated_at == before)
    else {
        return;
    };
    r.encrypted = Some(on);
    ws.apply_room(Change::Updated, r);
}

// --- the exported calls -------------------------------------------------------

#[uniffi::export]
impl Account {
    /// The rules a new encryption passphrase must meet, for `candidate`:
    /// each rule (in the order to list them) with whether it is met, and
    /// whether all are (exactly the passphrases
    /// `encryption_change_passphrase` accepts). Synchronous and quick: call
    /// it as the person types. The candidate is neither kept nor logged.
    pub fn encryption_passphrase_rules(&self, candidate: String) -> PassphraseRules {
        let candidate = Zeroizing::new(candidate);
        rules_of(&candidate)
    }

    /// Changes the encryption passphrase to `new_passphrase`, while
    /// `AccountSnapshot.encryption` is `Ready` or `PassphraseToSave` (the
    /// keys are loaded): the key backup on the server is encrypted again
    /// with it (`e2e.setUserPublicAndPrivateKeys` with `force`). Returns once
    /// `state()` shows `Ready`; a generated passphrase that waited to be
    /// saved is gone (`encryption_passphrase` refuses it from now on). The
    /// other devices keep their keys; a new device unlocks with the new
    /// passphrase. Refused with nothing sent: `NotSignedIn`;
    /// `NotConnected` while no session runs; `Refused
    /// { EncryptionNotWaiting }` in another state or while a change runs;
    /// `Refused { EncryptionPassphraseWeak }` when it misses a rule of
    /// `encryption_passphrase_rules`. A session that stops while it runs
    /// (suspension, sign-out) answers `NotConnected` (`NotSignedIn`);
    /// `Network`, `Server` or `Internal` (fixed texts) when it failed
    /// otherwise. After `NotConnected`, `Network` or `Server` the server may
    /// hold the new backup all the same (its answer was lost): with a
    /// generated passphrase pending the keys start again (`Loading`), and
    /// it is offered afterwards only if it still opens the server's backup
    /// (`PassphraseToSave`), otherwise deleted (`Ready`); until that start
    /// ends (normally under a second) it is still offered. Runs to its end
    /// when the caller stops waiting. The passphrase is never stored, logged
    /// or shown.
    pub async fn encryption_change_passphrase(
        &self,
        new_passphrase: String,
    ) -> Result<(), FfiError> {
        let passphrase = Zeroizing::new(new_passphrase);
        self.ask(|reply| Cmd::E2e(E2eCmd::Keys(KeysCmd::Change { passphrase, reply })))
            .await
    }

    /// Resets the own encryption keys (`users.resetE2EKey`): for a
    /// forgotten passphrase. Every message encrypted before stays
    /// unreadable for the person until other members share the rooms' keys
    /// again, and the server signs the person out on every device. Ask
    /// first, with that warning. Allowed while a session runs and
    /// encryption is on (any `AccountSnapshot.encryption` but `Off` and
    /// `ReadOnly`, `PassphraseNeeded` included).
    ///
    /// The second factor travels as for `change_password`: `factor` names
    /// the one the host asked for (`profile().credentials.factor`), `proof`
    /// answers it (the current password for `Password`, sent only as its
    /// SHA-256; the code for `Totp` and `Email`, trimmed; `request_profile_code`
    /// mails an `Email` code); for `None` a proof is ignored. The server
    /// decides whether it wants one (also none at all, e.g. shortly after
    /// the account was made).
    ///
    /// On success the account is signed out on this device with its token,
    /// the cached key and a generated passphrase deleted; returns once
    /// `state()` shows it: `SignedOut` without a reason, or, when the
    /// server's end of the session (it closes the person's connections with
    /// the reset) came first, `SignedOut` with that reason (`SessionExpired`,
    /// `ForceLogout` or `Rejected`) after an `AccountNotice::SignedOut`; take
    /// either as the reset's end. Signed in again meanwhile (a new token,
    /// new keys) nothing of the new session is touched. Refused with
    /// nothing sent: `NotSignedIn`; `NotConnected` while no session runs;
    /// `CleartextNotAllowed`; `Refused { EncryptionNotWaiting }` when
    /// encryption is off or a reset runs; `InvalidArgument` for a missing,
    /// empty or over-1024-byte proof. From the server, with nothing changed:
    /// `TwoFactorInvalid` (a wrong code or password: keep the prompt),
    /// `Unauthorized { TwoFactorAttemptsExceeded }`, `Refused
    /// { SecondFactorRequired }` (the server wants a factor, or another one:
    /// read `profile()` again and ask for the factor it names). `Network`,
    /// `Timeout`, `Server`: the outcome is not known (a reset that happened
    /// ends the session soon). Runs to its end when the caller stops
    /// waiting; once the server said yes the sign-out always completes.
    pub async fn encryption_reset_keys(
        &self,
        factor: CredentialFactor,
        proof: Option<String>,
    ) -> Result<(), FfiError> {
        let proof = proof.map(Zeroizing::new);
        self.ask(|reply| {
            Cmd::E2e(E2eCmd::Keys(KeysCmd::Reset {
                factor,
                proof,
                reply,
            }))
        })
        .await
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn the_rules_agree_with_the_core() {
        let ok = "Correct-Horse-Battery-Staple-42-xx";
        for p in [
            ok,
            "",
            "short-A1",
            "Ключ-очень-длинный-ABC-123-abcdef-ghijk",
        ] {
            let r = rules_of(p);
            assert_eq!(r.rules.len(), 6);
            assert_eq!(r.all_met, passphrase_acceptable(p), "{p}");
        }
        assert!(rules_of(ok).all_met);
    }

    #[test]
    fn a_factor_travels_as_for_a_password_change() {
        assert!(
            factor_code(CredentialFactor::None, Some("x"))
                .unwrap()
                .is_none()
        );
        let p = factor_code(CredentialFactor::Password, Some(" pw "))
            .unwrap()
            .unwrap();
        assert_eq!(p, TwoFactorCode::password(" pw "));
        let t = factor_code(CredentialFactor::Totp, Some(" 123 456 "))
            .unwrap()
            .unwrap();
        assert_eq!(t, TwoFactorCode::new("123456", TwoFactorMethod::Totp));
        let e = factor_code(CredentialFactor::Email, Some("111-222"))
            .unwrap()
            .unwrap();
        assert_eq!(e.method, TwoFactorMethod::Email);
        for f in [
            CredentialFactor::Password,
            CredentialFactor::Totp,
            CredentialFactor::Email,
        ] {
            assert!(factor_code(f, None).is_err());
            assert!(factor_code(f, Some("")).is_err());
            assert!(factor_code(f, Some(&"x".repeat(1025))).is_err());
        }
        assert!(factor_code(CredentialFactor::Totp, Some("   ")).is_err());
    }
}

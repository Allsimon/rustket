//! The deletion of the own account: `Account.delete_own_account`
//! (`users.deleteOwnAccount`), by the desktop's rules
//! (`crates/rustket/src/screens/account/delete.rs`): offered by the server's
//! setting, confirmed by the current password, or by the user name of a user
//! without one (`rustket_core::profile::has_local_password`).
//!
//! It is no write of the own-write queue: it waits for none of them and holds
//! none back; those still running or waiting when the account is gone answer
//! `NotSignedIn`, as at any sign-out. The request runs in a task of its own
//! and to its end whatever the caller does. A deletion the server confirmed
//! signs the account out here without a request (`signout::account_deleted`);
//! after any other answer nothing changes here, but one that leaves the
//! outcome open, or says the token is refused, starts a sync, whose own
//! answer ends a session whose user is gone.
//!
//! The typed text is a `Zeroizing` value from the call on, dropped when its
//! one request ended (which carries only its SHA-256) or when the call is
//! refused: nothing here keeps it for a retry, logs it, puts it in an error
//! text or prints it in a `Debug` output.

use std::sync::atomic::Ordering;

use rocketchat::RestClient;
use rocketchat::e2e::Zeroizing;
use rustket_core::{Workspace, profile};

use super::Account;
use super::actor::{Actor, Cmd, Done, Reply};
use super::credentials::MAX_SECRET;
use super::own::{self, OwnCmd, OwnDone};
use super::rooms::answer;
use super::{session, signout};
use crate::FfiError;
use crate::dto::own::{DeletionConfirm, DeletionOutcome};
use crate::error::{ErrorInfo, Refusal};

/// A deletion as the host asked it. No `Debug`: it carries the typed text.
pub(crate) struct Asked {
    secret: Zeroizing<String>,
    relinquish: bool,
    reply: Reply<DeletionOutcome>,
}

/// How a deletion's request for user `uid` ended; `signouts`: the account's
/// sign-out count when it started.
pub(crate) struct Ended {
    uid: String,
    signouts: u64,
    result: rocketchat::Result<()>,
    reply: Reply<DeletionOutcome>,
}

/// What the user types to confirm a deletion; the password while it is not
/// known whether there is one, as on the desktop.
pub(super) fn confirm(ws: &Workspace) -> DeletionConfirm {
    if profile::has_local_password(ws).unwrap_or(true) {
        DeletionConfirm::Password
    } else {
        DeletionConfirm::Username
    }
}

/// What a deletion that passed its checks is sent with: the client, the
/// user's id, the text to send.
type Checked = (RestClient, String, Zeroizing<String>);

/// The checks of a deletion, in their order, all before anything is sent.
fn check(actor: &Actor, typed: Zeroizing<String>, signouts: u64) -> Result<Checked, FfiError> {
    let rest = own::sendable(actor)?;
    let uid = actor
        .credentials
        .as_ref()
        .map(|c| c.user_id.clone())
        .ok_or(FfiError::NotSignedIn)?;
    if !actor.ws.settings().allow_delete_own_account() {
        return Err(FfiError::Refused {
            refusal: Refusal::NotAllowed,
        });
    }
    if actor.own.deleting == Some(signouts) {
        return Err(FfiError::Refused {
            refusal: Refusal::Other,
        });
    }
    let secret = match confirm(&actor.ws) {
        DeletionConfirm::Password => typed,
        DeletionConfirm::Username => Zeroizing::new(typed.trim().to_owned()),
    };
    if secret.is_empty() || secret.len() > MAX_SECRET {
        return Err(FfiError::invalid_argument(
            "the deletion needs its confirmation (at most 1024 bytes)",
        ));
    }
    Ok((rest, uid, secret))
}

pub(super) fn ask(actor: &mut Actor, asked: Asked) {
    let Asked {
        secret,
        relinquish,
        reply,
    } = asked;
    let signouts = actor.shared.signouts.load(Ordering::SeqCst);
    let (rest, uid, secret) = match check(actor, secret, signouts) {
        Ok(c) => c,
        Err(e) => return answer(actor, reply, Err(e)),
    };
    actor.own.deleting = Some(signouts);
    let tx = actor.done_tx.clone();
    tokio::spawn(async move {
        let result = rest.users_delete_own_account(&secret, relinquish).await;
        drop(secret);
        let _ = tx.send(Done::Own(OwnDone::Deleted(Box::new(Ended {
            uid,
            signouts,
            result,
            reply,
        }))));
    });
}

/// The end of a deletion: deleted, the account signed out here; the user a
/// last owner of rooms, or any other error, nothing changed here. When the
/// account may be gone all the same a sync of its session asks the server
/// (none runs while suspended): the hint of the server's `userData` event may
/// have been lost or never sent. A 401 counts only as the server's own: that
/// of a gateway says nothing about the token, and the sync would get it too
/// and sign the living account out.
pub(super) fn ended(actor: &mut Actor, ended: Ended) {
    let Ended {
        uid,
        signouts,
        result,
        reply,
    } = ended;
    if actor.own.deleting == Some(signouts) {
        actor.own.deleting = None;
    }
    let e = match result {
        Ok(()) => {
            tracing::info!(server = %actor.sid, "the user's account was deleted");
            return signout::account_deleted(actor, &uid, reply);
        }
        Err(e) => e,
    };
    if let Some(rooms) = DeletionOutcome::last_owner(&e) {
        return answer(actor, reply, Ok(rooms));
    }
    let token_dead = e.is_not_logged_in();
    let e = FfiError::of_deletion(&e);
    tracing::debug!(
        server = %actor.sid,
        kind = ?ErrorInfo::from(&e).kind,
        "the deletion of the user's account failed"
    );
    let may_be_gone = match e {
        FfiError::Unauthorized { .. } => token_dead,
        FfiError::Network { .. }
        | FfiError::Timeout
        | FfiError::Tls { .. }
        | FfiError::Server { .. }
        | FfiError::Internal { .. } => true,
        _ => false,
    };
    if may_be_gone && actor.shared.signouts.load(Ordering::SeqCst) == signouts {
        session::resync(actor);
    }
    answer(actor, reply, Err(e));
}

#[uniffi::export]
impl Account {
    /// Deletes the user's own account on the server
    /// (`users.deleteOwnAccount`). It cannot be undone: ask first.
    /// `secret` is what `profile().deletion.confirm` asks for: the current
    /// password (as typed) or the user name (trimmed); it is sent only as
    /// its SHA-256, in one request, and kept nowhere. `relinquish` false on
    /// the first call; true only once the person agreed to the rooms of a
    /// `LastOwner` answer.
    ///
    /// `LastOwner`: nothing was deleted, the user is the last owner of
    /// rooms; show them and call again with `relinquish` true and the secret
    /// (the host asks for it again or still holds its field).
    ///
    /// `Deleted`: the account is gone on the server and signed out on this
    /// device, with its token, the encryption key, a generated passphrase,
    /// the downloads and the saved data deleted; the server stays in the
    /// list. Returns once `state()` shows it: `SignedOut` without a reason,
    /// or, when the server's end of the session came first, `SignedOut` with
    /// that reason (`SessionExpired`, `ForceLogout` or `Rejected`) after an
    /// `AccountNotice::SignedOut`; take either as the deletion's end. Signed
    /// in again meanwhile as the same user, that session is signed out too
    /// (its token is as dead); as another user, it is not touched. The
    /// answer is `Deleted` in every case.
    ///
    /// Refused with nothing sent, in this order: `NotSignedIn`;
    /// `NotConnected` while suspended or before the first load;
    /// `CleartextNotAllowed`; `Refused { NotAllowed }` when
    /// `deletion.allowed` is false; `Refused { Other }` while another
    /// deletion of this account runs (disable the button while the call
    /// runs); `InvalidArgument` for an empty secret or one over 1024 bytes.
    /// Nothing was sent either with `NotConnected` when no connection could
    /// be made (an attempt nobody answers ends after 20 s), and with
    /// `Certificate` (the server's was not accepted).
    /// `deletion.confirm` can change while a prompt is open: open one only
    /// while `profile().can_send`.
    ///
    /// From the server, with nothing changed: `TwoFactorInvalid` (a wrong
    /// password or user name: keep the prompt, read `profile()` again and
    /// ask for what `deletion.confirm` names now), `Refused { NotAllowed }`
    /// (the setting went off, or the server deletes no such user),
    /// `RateLimited` with its wait, `Refused { Other }` (a gateway in front
    /// of the server refused the request).
    ///
    /// `Network`, `Timeout`, `Tls`, `Server` and `Internal`: the outcome is
    /// not known; `Server` also when the server failed on the way (rooms may
    /// be gone, or have new owners, and the account still there).
    /// `Unauthorized`: the session's token is no longer valid, perhaps
    /// because an earlier deletion of unknown outcome happened, or a gateway
    /// in front of the server asked for a sign-in of its own. After any of
    /// these nothing is signed out by the answer itself and nothing is sent
    /// again; a deletion that happened ends the session, with a reason:
    /// normally within seconds while connected, at the latest at the next
    /// reconnect, resume or sync.
    /// `AccountStopped`, when the server was removed or the app ended while
    /// it ran, leaves the outcome unknown too.
    ///
    /// Runs to its end when the caller stops waiting; once the server said
    /// yes the sign-out always completes. The own writes in flight are not
    /// waited for; they answer `NotSignedIn` when the account is gone.
    pub async fn delete_own_account(
        &self,
        secret: String,
        relinquish: bool,
    ) -> Result<DeletionOutcome, FfiError> {
        let secret = Zeroizing::new(secret);
        self.ask(|reply| {
            Cmd::Own(OwnCmd::Delete(Asked {
                secret,
                relinquish,
                reply,
            }))
        })
        .await
    }
}

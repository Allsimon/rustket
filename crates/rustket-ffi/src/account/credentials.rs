//! The change of the own e-mail address and password:
//! `Account.password_policy`, `check_password`, `request_profile_code` and
//! `change_credentials`, by the desktop's rules (`rustket_core::profile`:
//! `Allowed`, `valid_email`, `changes`, `factor`, `saved`, `PasswordPolicy`;
//! the account screen's `save_profile` of `crates/rustket/src/screens/account.rs`).
//!
//! The password policy (`pw.getPolicy`) is read once per sign-in and kept
//! by the actor (`OwnState`) and in `AccountShared` for the synchronous
//! `check_password`; the workspace's replacement (a sign-in, a sign-out)
//! drops it, a failed read is not kept.
//!
//! A change is a write of the own-write queue (`own`): checked when it is
//! asked and again at its turn, then sent as one `users.updateOwnBasicInfo`
//! with only the changed fields and the second factor the core's `factor`
//! names for exactly that change, never repeated. The new password, the
//! proof (the current password or a code) and the typed address live in
//! the queued write until its request is built, and go into that request
//! only: nothing here keeps them for a retry, logs them, puts them in an
//! error text or prints them in a `Debug` output.

use std::sync::Arc;

use rocketchat::auth::TwoFactorCode;
use rocketchat::models::User;
use rocketchat::{RestClient, TwoFactorMethod};
use rustket_core::profile::{self, Factor, Fields, PasswordPolicy};

use super::actor::{Actor, Cmd, Done, Reply};
use super::own::{self, Job, Outcome, OwnCmd, OwnDone, OwnWrite};
use super::profile::{self as own_profile, ProfileBase};
use super::rooms::answer;
use crate::FfiError;
use crate::dto::own::{
    CredentialChange, FieldState, OwnProfile, PasswordCheck, PasswordPolicy as PolicyRecord,
};
use crate::dto::text::MAX_ID_LEN;
use crate::error::{ErrorInfo, Refusal};

use super::Account;

/// The longest new password and proof the facade sends, in bytes.
pub(crate) const MAX_SECRET: usize = 1024;

/// A change as the host asked it, waiting in the queue. No `Debug`: it
/// carries the new password, the proof and the typed address; dropped with
/// it when it is answered without being sent.
pub(crate) struct Pending {
    pub(super) change: CredentialChange,
    pub(super) proof: Option<String>,
    pub(super) reply: Reply<OwnProfile>,
}

impl Pending {
    pub(super) fn fail(self, actor: &mut Actor, e: FfiError) {
        answer(actor, self.reply, Err(e));
    }
}

/// What a change that passed its checks sends: the new address (trimmed),
/// whether a new password goes, the factor. Holds no secret but the
/// address.
struct Checked {
    email: Option<String>,
    password: bool,
    factor: Factor,
}

fn not_allowed() -> FfiError {
    FfiError::Refused {
        refusal: Refusal::NotAllowed,
    }
}

/// The checks of a change, in their order, all before anything is sent:
/// signed in and able to send (`own::sendable`), the own record, at least
/// one field, no `Locked` field, the address, the new password (against the
/// kept policy), the proof the factor needs.
fn check(
    actor: &Actor,
    change: &CredentialChange,
    proof: Option<&str>,
) -> Result<(RestClient, ProfileBase, Checked), FfiError> {
    let rest = own::sendable(actor)?;
    let base = ProfileBase::of(&actor.ws).ok_or(FfiError::NotConnected)?;
    if change.email.is_none() && change.new_password.is_none() {
        return Err(FfiError::invalid_argument("nothing to change"));
    }
    let rights = base.view.credentials;
    if (change.email.is_some() && rights.email == FieldState::Locked)
        || (change.new_password.is_some() && rights.password == FieldState::Locked)
    {
        return Err(not_allowed());
    }
    let email = match change.email.as_deref().map(str::trim) {
        None => None,
        Some(e) if e.len() > MAX_ID_LEN || !profile::valid_email(e) => {
            return Err(FfiError::invalid_argument(
                "the e-mail address is not valid",
            ));
        }
        // The current address, as the core's `changes` compares it.
        Some(e) if e == base.original.email.trim() => None,
        Some(e) => Some(e.to_owned()),
    };
    if let Some(p) = change.new_password.as_deref() {
        if p.is_empty() {
            return Err(FfiError::invalid_argument("the new password is empty"));
        }
        if p.len() > MAX_SECRET {
            return Err(FfiError::invalid_argument(
                "the new password is longer than 1024 bytes",
            ));
        }
        if actor
            .own
            .policy
            .as_ref()
            .is_some_and(|policy| !policy.unmet(p).is_empty())
        {
            return Err(FfiError::invalid_argument(
                "the new password does not meet the password policy",
            ));
        }
    }
    let password = change.new_password.is_some();
    if email.is_none() && !password {
        return Err(FfiError::invalid_argument(
            "nothing to change: the e-mail address is the current one",
        ));
    }
    // The factor of exactly the fields that will be sent: the core's
    // `changes` with a stand-in for the password, whose value it does not
    // read.
    let keys = profile::changes(
        &form(&base.original, email.as_deref()),
        &base.original,
        base.allowed,
        &base.locks,
        if password { "-" } else { "" },
    );
    let factor = profile::factor(&actor.ws, &keys);
    if factor != Factor::None {
        let given = match (factor, proof) {
            (_, None) => "",
            (Factor::Password, Some(p)) => p,
            (_, Some(p)) => p.trim(),
        };
        if given.is_empty() || given.len() > MAX_SECRET {
            return Err(FfiError::invalid_argument(
                "the change needs its second factor (at most 1024 bytes)",
            ));
        }
    }
    Ok((
        rest,
        base,
        Checked {
            email,
            password,
            factor,
        },
    ))
}

/// The form of a change: the stored fields with the new address.
fn form(original: &Fields, email: Option<&str>) -> Fields {
    let mut form = original.clone();
    if let Some(e) = email {
        e.clone_into(&mut form.email);
    }
    form
}

/// The second factor of `factor` from `proof`: the current password as its
/// SHA-256 (`TwoFactorCode::password`), a code trimmed.
fn code(factor: Factor, proof: &str) -> Option<TwoFactorCode> {
    match factor {
        Factor::None => None,
        Factor::Password => Some(TwoFactorCode::password(proof)),
        Factor::Totp => Some(TwoFactorCode::new(proof.trim(), TwoFactorMethod::Totp)),
        Factor::Email => Some(TwoFactorCode::new(proof.trim(), TwoFactorMethod::Email)),
    }
}

/// A change asked by the host: refused at once when its checks fail now,
/// else queued (and checked again at its turn).
pub(super) fn ask(actor: &mut Actor, pending: Pending) {
    match check(actor, &pending.change, pending.proof.as_deref()) {
        Ok(_) => {
            actor
                .own
                .queued
                .push_back(OwnWrite::Credentials(Box::new(pending)));
        }
        Err(e) => pending.fail(actor, e),
    }
}

/// The change at its turn in the queue: checked again, then its one
/// request is built, the secrets of the queued write are dropped, and the
/// request is sent in a task of its own.
pub(super) fn start(actor: &mut Actor, pending: Pending) {
    let Pending {
        change,
        proof,
        reply,
    } = pending;
    let (rest, base, checked) = match check(actor, &change, proof.as_deref()) {
        Ok(c) => c,
        Err(e) => return answer(actor, reply, Err(e)),
    };
    let code = code(checked.factor, proof.as_deref().unwrap_or_default());
    drop(proof);
    let new_password = if checked.password {
        change.new_password.as_deref().unwrap_or_default()
    } else {
        ""
    };
    let body = profile::changes(
        &form(&base.original, checked.email.as_deref()),
        &base.original,
        base.allowed,
        &base.locks,
        new_password,
    );
    drop(change);
    drop(checked);
    let ticket = own::begin(actor, Job::Credentials { reply });
    tokio::spawn(async move {
        let result = rest.update_own_basic_info(body.into(), code).await;
        ticket.send(Outcome::Credentials(Box::new(result)));
    });
}

/// The end of a change: the answer applied as a profile save's, the state
/// published, then the new profile.
pub(super) fn done(actor: &mut Actor, result: rocketchat::Result<User>, reply: Reply<OwnProfile>) {
    match result {
        Ok(user) => {
            profile::saved(&mut actor.ws, &user);
            let r = own_profile::current(actor);
            answer(actor, reply, r);
        }
        Err(e) => {
            let e = FfiError::of_credentials(&e);
            tracing::debug!(
                server = %actor.sid,
                kind = ?ErrorInfo::from(&e).kind,
                "a credential change failed"
            );
            answer(actor, reply, Err(e));
        }
    }
}

// --- the password policy ---------------------------------------------------------

/// `Account.password_policy`: the kept one, else read (one read at a time;
/// the callers meanwhile wait for it).
pub(super) fn policy(actor: &mut Actor, reply: Reply<PolicyRecord>) {
    if !actor.is_signed_in() {
        return answer(actor, reply, Err(FfiError::NotSignedIn));
    }
    if let Some(p) = &actor.own.policy {
        let r = PolicyRecord::from(&**p);
        return answer(actor, reply, Ok(r));
    }
    let rest = match own::sendable(actor) {
        Ok(rest) => rest,
        Err(e) => return answer(actor, reply, Err(e)),
    };
    actor.own.policy_waiters.push(reply);
    if actor.own.policy_reading == Some(actor.epoch) {
        return;
    }
    actor.own.policy_reading = Some(actor.epoch);
    let (epoch, tx) = (actor.epoch, actor.done_tx.clone());
    tokio::spawn(async move {
        let result = rest
            .password_policy()
            .await
            .map(|v| PasswordPolicy::parse(&v));
        let _ = tx.send(Done::Own(OwnDone::Policy { epoch, result }));
    });
}

/// The end of a policy read: kept when it succeeded and the sign-in is the
/// same; every waiting caller gets the answer.
pub(super) fn policy_read(
    actor: &mut Actor,
    epoch: u64,
    result: rocketchat::Result<PasswordPolicy>,
) {
    if epoch != actor.epoch {
        return;
    }
    actor.own.policy_reading = None;
    let r = match result {
        Ok(p) => {
            let p = Arc::new(p);
            actor.own.policy = Some(p.clone());
            actor.shared.set_password_policy(Some(p.clone()));
            Ok(PolicyRecord::from(&*p))
        }
        Err(e) => {
            let e = FfiError::from(&e);
            tracing::debug!(
                server = %actor.sid,
                kind = ?ErrorInfo::from(&e).kind,
                "the password policy read failed"
            );
            Err(e)
        }
    };
    for w in std::mem::take(&mut actor.own.policy_waiters) {
        answer(actor, w, r.clone());
    }
}

/// The workspace is about to be replaced: the kept policy goes, a read's
/// waiting callers answer `NotSignedIn`.
pub(super) fn workspace_replaced(actor: &mut Actor) {
    actor.own.policy = None;
    actor.own.policy_reading = None;
    actor.shared.set_password_policy(None);
    for w in std::mem::take(&mut actor.own.policy_waiters) {
        answer(actor, w, Err(FfiError::NotSignedIn));
    }
}

// --- the e-mailed code -----------------------------------------------------------

/// `Account.request_profile_code`: the server mails the user a code, when
/// a change's factor is `Email`.
pub(super) fn request_code(actor: &mut Actor, reply: Reply<()>) {
    let prepared = own::sendable(actor).and_then(|rest| {
        let base = ProfileBase::of(&actor.ws).ok_or(FfiError::NotConnected)?;
        if base.view.credentials.factor != crate::dto::own::CredentialFactor::Email {
            return Err(FfiError::invalid_argument(
                "a change of this user needs no e-mailed code",
            ));
        }
        let who = actor
            .ws
            .username()
            .filter(|u| !u.is_empty() && u.len() <= MAX_ID_LEN)
            .ok_or(FfiError::NotConnected)?
            .to_owned();
        Ok((rest, who))
    });
    let (rest, who) = match prepared {
        Ok(p) => p,
        Err(e) => return answer(actor, reply, Err(e)),
    };
    let (epoch, tx) = (actor.epoch, actor.done_tx.clone());
    tokio::spawn(async move {
        let result = rest
            .send_email_2fa_code(&who)
            .await
            .map_err(|e| FfiError::of_action(&e));
        let _ = tx.send(Done::Own(OwnDone::Code {
            epoch,
            result,
            reply,
        }));
    });
}

/// The end of a code request; `NotSignedIn` when the sign-in changed
/// meanwhile.
pub(super) fn code_sent(
    actor: &mut Actor,
    epoch: u64,
    result: Result<(), FfiError>,
    reply: Reply<()>,
) {
    let r = if epoch == actor.epoch {
        result
    } else {
        Err(FfiError::NotSignedIn)
    };
    if let Err(e) = &r {
        tracing::debug!(
            server = %actor.sid,
            kind = ?ErrorInfo::from(e).kind,
            "a profile code request failed"
        );
    }
    answer(actor, reply, r);
}

#[uniffi::export]
impl Account {
    /// The server's password policy (`pw.getPolicy`): the rules a new
    /// password must meet (none when the policy is off). Read once per
    /// sign-in and kept until the sign-out or another user's sign-in; a
    /// failed read is not kept (call it again). Once kept, `check_password`
    /// and `change_credentials` check its rules. `NotSignedIn`;
    /// `NotConnected` while suspended or before the first load.
    pub async fn password_policy(&self) -> Result<PolicyRecord, FfiError> {
        self.ask(|reply| Cmd::Own(OwnCmd::Policy { reply })).await
    }

    /// Checks a new password and its confirmation for a form, without
    /// asking the server: the rules of the kept policy it does not meet
    /// (`policy_known` false and no rule before `password_policy` kept
    /// one), whether `confirm` differs, whether it is empty or longer than
    /// 1024 bytes. Synchronous and quick: call it as the user types.
    /// Neither text is kept or logged.
    pub fn check_password(&self, new: String, confirm: String) -> PasswordCheck {
        let policy = self.shared.password_policy();
        let unmet = policy.as_ref().map_or_else(Vec::new, |p| {
            p.unmet(&new).into_iter().map(Into::into).collect()
        });
        PasswordCheck {
            policy_known: policy.is_some(),
            unmet,
            mismatch: new != confirm,
            empty: new.is_empty(),
            too_long: new.len() > MAX_SECRET,
        }
    }

    /// Has the server mail the user a code for `change_credentials`, when
    /// `OwnProfile.credentials.factor` is `Email`; `InvalidArgument` with
    /// nothing sent for any other factor. A new request mails a new code.
    /// `NotSignedIn`; `NotConnected` while suspended or before the first
    /// load; `RateLimited` with its wait.
    pub async fn request_profile_code(&self) -> Result<(), FfiError> {
        self.ask(|reply| Cmd::Own(OwnCmd::RequestCode { reply }))
            .await
    }

    /// Changes the own e-mail address, password or both, carrying the
    /// second factor `OwnProfile.credentials.factor` names: `proof` is the
    /// current password for `Password` (sent only as its SHA-256), the code
    /// for `Totp` and `Email` (trimmed); ignored and not sent for `None`.
    /// Refused with nothing sent, in this order: `NotSignedIn`,
    /// `NotConnected`, `CleartextNotAllowed`; `InvalidArgument` when both
    /// fields are `None`; `Refused { NotAllowed }` for a field that is
    /// `Locked`; `InvalidArgument` for an address that is not valid or over
    /// 255 bytes (trimmed), an empty new password or one over 1024 bytes,
    /// one that misses a rule of the kept policy, nothing left to change
    /// (the address is the current one), a missing or empty proof or one
    /// over 1024 bytes. One write of the own-write queue: checked again at
    /// its turn, sent once as one `users.updateOwnBasicInfo`, never
    /// repeated (also not after a timeout or a rate limit); a cancelled
    /// caller does not stop it. On success the answer is applied, the state
    /// published and the new profile returned (a new address shows as not
    /// verified). A wrong code or current password is `TwoFactorInvalid`
    /// (keep the prompt); too many wrong codes `Unauthorized
    /// { TwoFactorAttemptsExceeded }`; a challenge although the factor was
    /// sent `Refused { SecondFactorRequired }` (read `profile()` again);
    /// the server's refusal of the password `Refused { PasswordRejected }`;
    /// the server takes one change a minute: `RateLimited` with its wait.
    /// `Network`, `Timeout`, `Server` and `Internal` mean the answer is not
    /// known. A password change signs the user's other sessions out.
    pub async fn change_credentials(
        &self,
        change: CredentialChange,
        proof: Option<String>,
    ) -> Result<OwnProfile, FfiError> {
        self.ask(|reply| {
            Cmd::Own(OwnCmd::Write(OwnWrite::Credentials(Box::new(Pending {
                change,
                proof,
                reply,
            }))))
        })
        .await
    }
}

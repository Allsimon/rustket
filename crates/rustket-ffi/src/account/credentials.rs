//! The change of the own e-mail address and password:
//! `Account.password_policy`, `check_password`, `request_profile_code`,
//! `change_password` and `change_email`, by the desktop's rules
//! (`rustket_core::profile`: `Allowed`, `valid_email`, `changes`, `factor`,
//! `saved`, `PasswordPolicy`; the account screen's `save_profile` of
//! `crates/rustket/src/screens/account.rs`).
//!
//! The password policy (`pw.getPolicy`) is read once per sign-in and kept
//! by the actor (`OwnState`) and in `AccountShared` for the synchronous
//! `check_password`; the workspace's replacement (a sign-in, a sign-out)
//! and a change the server refused as `PasswordRejected` drop it, a failed
//! read is not kept.
//!
//! A change sets one field: the password or the address (the server saves
//! the address before it checks the password, so a request with both could
//! change the one and refuse the other). It is a write of the own-write
//! queue (`own`): checked when it is asked and again at its turn, then sent
//! as one `users.updateOwnBasicInfo` with the field and the second factor
//! the core's `factor` names for it, never repeated. The host says which
//! factor its proof answers; a different factor now is refused with nothing
//! sent, so a current password never travels as a code. The new password,
//! the proof and the typed address live in the queued write until its
//! request is built, and go into that request only: nothing here keeps them
//! for a retry, logs them, puts them in an error text or prints them in a
//! `Debug` output.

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
    CredentialFactor, FieldState, OwnProfile, PasswordCheck, PasswordPolicy as PolicyRecord,
};
use crate::dto::text::MAX_ID_LEN;
use crate::error::{ErrorInfo, Refusal};

use super::Account;

/// The longest new password and proof the facade sends, in bytes.
pub(crate) const MAX_SECRET: usize = 1024;

/// How long a change that the server answered with another factor waits
/// for its read of the own user before it answers without it: the answer
/// and the own-write queue wait for that read.
pub(crate) const ME_READ_BOUND: std::time::Duration = std::time::Duration::from_secs(10);

/// What a change sets. No `Debug`: it carries the new password or the typed
/// address.
pub(crate) enum Change {
    Password(String),
    Email(String),
}

/// A change as the host asked it, waiting in the queue. No `Debug`: it
/// carries the new password or address and the proof; dropped with it when
/// it is answered without being sent.
pub(crate) struct Pending {
    pub(super) change: Change,
    /// The factor the host's proof answers.
    pub(super) factor: CredentialFactor,
    pub(super) proof: Option<String>,
    pub(super) reply: Reply<OwnProfile>,
}

impl Pending {
    pub(super) fn fail(self, actor: &mut Actor, e: FfiError) {
        answer(actor, self.reply, Err(e));
    }
}

/// What a change that passed its checks sends: the new address (trimmed)
/// or none (a password change), and the factor.
struct Checked {
    email: Option<String>,
    factor: Factor,
}

fn not_allowed() -> FfiError {
    FfiError::Refused {
        refusal: Refusal::NotAllowed,
    }
}

fn factor_moved() -> FfiError {
    FfiError::Refused {
        refusal: Refusal::SecondFactorRequired,
    }
}

/// A character an address must not hold beyond what `valid_email` refuses:
/// the C0 controls, DEL and the line and paragraph separators.
fn forbidden(c: char) -> bool {
    matches!(c, '\u{0}'..='\u{1f}' | '\u{7f}' | '\u{2028}' | '\u{2029}')
}

/// The checks of a change, in their order, all before anything is sent:
/// signed in and able to send (`own::sendable`), the own record, the field
/// not `Locked`, the address or the new password (against the kept policy),
/// the factor the host's proof answers against the one the change needs
/// now, the proof.
fn check(
    actor: &Actor,
    change: &Change,
    given: CredentialFactor,
    proof: Option<&str>,
) -> Result<(RestClient, ProfileBase, Checked), FfiError> {
    let rest = own::sendable(actor)?;
    let base = ProfileBase::of(&actor.ws).ok_or(FfiError::NotConnected)?;
    let rights = base.view.credentials;
    let locked = match change {
        Change::Password(_) => rights.password,
        Change::Email(_) => rights.email,
    };
    if locked == FieldState::Locked {
        return Err(not_allowed());
    }
    let email = match change {
        Change::Email(a) => {
            let e = a.trim();
            if e.len() > MAX_ID_LEN || e.chars().any(forbidden) || !profile::valid_email(e) {
                return Err(FfiError::invalid_argument(
                    "the e-mail address is not valid",
                ));
            }
            // The current address, as the core's `changes` compares it.
            if e == base.original.email.trim() {
                return Err(FfiError::invalid_argument(
                    "nothing to change: the e-mail address is the current one",
                ));
            }
            Some(e.to_owned())
        }
        Change::Password(p) => {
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
            None
        }
    };
    // The factor of exactly the field that will be sent: the core's
    // `changes` with a stand-in for the password, whose value it does not
    // read.
    let keys = profile::changes(
        &form(&base.original, email.as_deref()),
        &base.original,
        base.allowed,
        &base.locks,
        if email.is_none() { "-" } else { "" },
    );
    let factor = profile::factor(&actor.ws, &keys);
    if CredentialFactor::from(factor) != given {
        return Err(factor_moved());
    }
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
    Ok((rest, base, Checked { email, factor }))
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
    match check(
        actor,
        &pending.change,
        pending.factor,
        pending.proof.as_deref(),
    ) {
        Ok(_) => {
            actor
                .own
                .queued
                .push_back(OwnWrite::Credentials(Box::new(pending)));
        }
        Err(e) => pending.fail(actor, e),
    }
}

/// How a change's request ended: the server's answer, and the own record
/// read again when the server asked for another factor (`None` otherwise
/// or when that read failed).
pub(crate) struct Ended {
    pub(super) result: rocketchat::Result<User>,
    pub(super) fresh: Option<User>,
}

/// The change at its turn in the queue: checked again, then its one
/// request is built, the secrets of the queued write are dropped, and the
/// request is sent in a task of its own. When the server asks for another
/// factor than the one sent, the task reads the own record again (`/me`,
/// never a second update; given up after `ME_READ_BOUND`), so that the
/// answer's `profile()` names it.
pub(super) fn start(actor: &mut Actor, pending: Pending) {
    let Pending {
        change,
        factor,
        proof,
        reply,
    } = pending;
    let (rest, base, checked) = match check(actor, &change, factor, proof.as_deref()) {
        Ok(c) => c,
        Err(e) => return answer(actor, reply, Err(e)),
    };
    let code = code(checked.factor, proof.as_deref().unwrap_or_default());
    drop(proof);
    let sent = code.as_ref().map(|c| c.method.clone());
    let new_password = match &change {
        Change::Password(p) => p.as_str(),
        Change::Email(_) => "",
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
    let ticket = own::begin(
        actor,
        Job::Credentials {
            reply,
            sent: sent.clone(),
        },
    );
    let bound = actor.own.me_read_bound.unwrap_or(ME_READ_BOUND);
    tokio::spawn(async move {
        let result = rest.update_own_basic_info(body.into(), code).await;
        // A read past the bound is dropped: the answer goes without it and
        // its late result is never applied.
        let fresh = match &result {
            Err(e) if FfiError::factor_moved(e, sent.as_ref()) => {
                tokio::time::timeout(bound, rest.me())
                    .await
                    .ok()
                    .and_then(Result::ok)
            }
            _ => None,
        };
        ticket.send(Outcome::Credentials(Box::new(Ended { result, fresh })));
    });
}

/// The end of a change: the answer applied as a profile save's, the state
/// published, then the new profile. Another factor asked by the server:
/// the own record read again is applied first. A password the server
/// refused drops the kept policy (it may have changed).
pub(super) fn done(
    actor: &mut Actor,
    ended: Ended,
    sent: Option<TwoFactorMethod>,
    reply: Reply<OwnProfile>,
) {
    let Ended { result, fresh } = ended;
    match result {
        Ok(user) => {
            profile::saved(&mut actor.ws, &user);
            let r = own_profile::current(actor);
            answer(actor, reply, r);
        }
        Err(e) => {
            let e = FfiError::of_credentials(&e, sent.as_ref());
            match &e {
                FfiError::Refused {
                    refusal: Refusal::SecondFactorRequired,
                } => {
                    if let Some(me) = fresh
                        && actor.ws.user_id() == Some(me.id.as_str())
                    {
                        actor.ws.apply_me(me);
                    }
                }
                FfiError::Refused {
                    refusal: Refusal::PasswordRejected,
                } => {
                    actor.own.policy = None;
                    actor.shared.set_password_policy(None);
                }
                _ => {}
            }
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

/// For the facade's own tests (Rust only, not exported to the apps).
impl Account {
    /// Sets how long a credential change waits for its read of the own
    /// user after the server asked for another factor (`ME_READ_BOUND`, ten
    /// seconds, by default).
    #[doc(hidden)]
    pub fn set_own_read_bound_for_tests(&self, bound: std::time::Duration) {
        let _ = self.send(Cmd::Own(OwnCmd::TestMeBound(bound)));
    }
}

#[uniffi::export]
impl Account {
    /// The server's password policy (`pw.getPolicy`): the rules a new
    /// password must meet (none when the policy is off). Read once per
    /// sign-in and kept until the sign-out or another user's sign-in; a
    /// failed read is not kept (call it again), and a change answered
    /// `PasswordRejected` drops it. Once kept, `check_password` and
    /// `change_password` check its rules. `NotSignedIn`;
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

    /// Has the server mail the user a code for `change_password` and
    /// `change_email`, when
    /// `OwnProfile.credentials.factor` is `Email` (the server's e-mail codes
    /// on, e-mail codes on for the user, a verified address); `InvalidArgument` with
    /// nothing sent for any other factor. A new request mails a new code.
    /// `NotSignedIn`; `NotConnected` while suspended or before the first
    /// load; `RateLimited` with its wait.
    pub async fn request_profile_code(&self) -> Result<(), FfiError> {
        self.ask(|reply| Cmd::Own(OwnCmd::RequestCode { reply }))
            .await
    }

    /// Changes the own password to `new_password` (sent as typed).
    /// `factor` is the factor the host's prompt asked for, as
    /// `profile().credentials.factor` named it; `proof` answers it: the
    /// current password for `Password` (sent only as its SHA-256), the code
    /// for `Totp` and `Email` (trimmed); for `None` a proof is ignored and
    /// not sent. Refused with nothing sent, in this order: `NotSignedIn`,
    /// `NotConnected`, `CleartextNotAllowed`; `Refused { NotAllowed }` when
    /// the password is `Locked`; `InvalidArgument` for an empty password,
    /// one over 1024 bytes or one that misses a rule of the kept policy;
    /// `Refused { SecondFactorRequired }` when the change needs another
    /// factor than `factor` now (read `profile()` again and ask for that
    /// one); `InvalidArgument` for a missing or empty proof or one over 1024
    /// bytes. One write of the own-write queue: checked again at its turn,
    /// sent once as one `users.updateOwnBasicInfo`, never repeated (also not
    /// after a timeout or a rate limit); a cancelled caller does not stop
    /// it. On success the answer is applied, the state published and the
    /// new profile returned. A wrong code or current password is
    /// `TwoFactorInvalid` (keep the prompt); too many wrong codes
    /// `Unauthorized { TwoFactorAttemptsExceeded }`; the server asking for
    /// another factor `Refused { SecondFactorRequired }` (the own record is
    /// read again first, so `profile()` names it); the server's refusal of
    /// the password `Refused { PasswordRejected }` (the kept policy is
    /// dropped: read it again); the server takes one change a minute:
    /// `RateLimited` with its wait. `Network`, `Timeout`, `Server` and
    /// `Internal` mean the answer is not known. A sign-out while it runs is
    /// `NotSignedIn`, its outcome unknown. The server signs the user's other
    /// sessions out.
    pub async fn change_password(
        &self,
        new_password: String,
        factor: CredentialFactor,
        proof: Option<String>,
    ) -> Result<OwnProfile, FfiError> {
        self.change(Change::Password(new_password), factor, proof)
            .await
    }

    /// Changes the own e-mail address to `address` (trimmed). `factor` and
    /// `proof` as for `change_password`. Refused with nothing sent, in
    /// this order: `NotSignedIn`, `NotConnected`, `CleartextNotAllowed`;
    /// `Refused { NotAllowed }` when the address is `Locked`;
    /// `InvalidArgument` for an address over 255 bytes, with a control
    /// character or a line or paragraph separator, not valid, or the
    /// current one; then the factor and the proof as for `change_password`.
    /// On success the new profile shows the address not verified (the
    /// server mails a link to it). The errors are those of
    /// `change_password` without `PasswordRejected`; an address the server
    /// refuses (in use, a domain it does not take) is `Refused { Other }`.
    pub async fn change_email(
        &self,
        address: String,
        factor: CredentialFactor,
        proof: Option<String>,
    ) -> Result<OwnProfile, FfiError> {
        self.change(Change::Email(address), factor, proof).await
    }
}

impl Account {
    async fn change(
        &self,
        change: Change,
        factor: CredentialFactor,
        proof: Option<String>,
    ) -> Result<OwnProfile, FfiError> {
        self.ask(|reply| {
            Cmd::Own(OwnCmd::Write(OwnWrite::Credentials(Box::new(Pending {
                change,
                factor,
                proof,
                reply,
            }))))
        })
        .await
    }
}

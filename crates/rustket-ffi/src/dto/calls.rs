//! Video calls: the card of a call's row (`MessageRow.call`), whether a room
//! offers one (`RoomHeader.video_call`) and what the calls of `Account`
//! answer.
//!
//! Anyone can post a message that names a call: only the call id is taken
//! from a message, everything a card shows is the server's own answer about
//! that call (`account::calls::cards`), and a call of another room is not
//! shown.

use std::fmt;

use rocketchat::ServerUrl;
use rocketchat::models::Message;
use rustket_core::Workspace;
use rustket_core::permissions::{self, PostBlock};
use rustket_core::teams::{CallButton, video_call_button};
use rustket_core::videoconf::{CallAgain, CallCard, CallState, call_again, call_id_among};

use super::room_list::AVATAR_PX;
use crate::account::calls::cards::{CallCards, CardState};

/// Blocks of a message looked at for a call (a forged one can hold very
/// many, and a row is built at every publish).
const CALL_BLOCKS: usize = 16;

/// The video call a row announces (`MessageRow.call`): drawn as a card
/// under the row's system line.
#[derive(Debug, Clone, PartialEq, Eq, Hash, uniffi::Record)]
pub struct VideoCallCard {
    /// The call, for `Account.join_video_call`; at most 64 bytes. It comes
    /// from a message anybody can write: never log or show it.
    pub call_id: String,
    pub state: VideoCallState,
    /// Offer "Join" (`videoconf.join`): the call goes on, or somebody else's
    /// direct call rings (joining answers it).
    pub can_join: bool,
    /// Offer to start a call in this room again (`Account.start_video_call`
    /// with the row's room), under a direct call that ended. `None` also
    /// while the room takes no call (`RoomHeader.video_call`).
    pub again: Option<VideoCallAgain>,
    /// The first of the people `joined` counts, at most 3; for `Ongoing` and
    /// for an ended call that was not a direct one, empty elsewhere.
    pub faces: Vec<VideoCallFace>,
    /// How many of the call's newest 1,000 members (the most this client
    /// reads) joined, where `faces` is filled ("%{count} joined",
    /// `videoconf.joined_one`/`_few`/`_many`; past the faces "+%{count}
    /// joined", `videoconf.joined_more`). 0 when the server names nobody
    /// (without the licence it records no joins itself, only the provider's
    /// app may name people): show nothing then, never "0 joined".
    pub joined: u32,
}

/// The state of a call as its card shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum VideoCallState {
    /// The server has not answered yet, also while there is no connection
    /// and while a question that failed for a passing reason is repeated.
    /// The question is asked once the row is reported on screen
    /// (`Room.message_shown`). Sentence: "Loading call…"
    /// (`videoconf.loading`).
    Loading,
    /// The server does not know the call or does not show it to the user,
    /// the call belongs to another room (a forged message), or it could not
    /// be asked after some repetitions. Sentence: "Call details unavailable"
    /// (`videoconf.unavailable`).
    Unavailable,
    /// A direct call that rings. Sentences: "Calling" (`videoconf.calling`),
    /// under the user's own "Waiting for answer" (`videoconf.waiting`).
    Calling,
    /// The call goes on; one that everybody left can stand so for up to
    /// about 27 hours. Sentence: "Call ongoing" (`videoconf.ongoing`).
    Ongoing,
    /// The call is over. Sentence: "Call ended" (`videoconf.ended`).
    Ended {
        /// A direct call nobody answered or that was declined: "Call was
        /// not answered" (`videoconf.not_answered`). Never for another
        /// call.
        not_answered: bool,
    },
}

/// The button under a direct call that ended (`VideoCallCard.again`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum VideoCallAgain {
    /// The user started the call: "Call again" (`videoconf.call_again`).
    Again,
    /// Somebody else did: "Call back" (`videoconf.call_back`).
    Back,
}

/// Somebody who joined a call.
#[derive(Debug, Clone, PartialEq, Eq, Hash, uniffi::Record)]
pub struct VideoCallFace {
    /// The display name, or the user name without one: on one line, at most
    /// 300 characters.
    pub name: String,
    /// Same-origin; needs the account's credentials (`Account.fetch_asset`).
    /// `None`: draw initials of `name`.
    pub avatar_url: Option<String>,
}

/// Whether a video call can be started in a room (`RoomHeader.video_call`):
/// the button "Video call" (`videoconf.call`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum VideoCallOffer {
    /// A call can be started. Whether the server has a usable call app is
    /// asked by `Account.video_call_options`.
    Available,
    /// The room has video calls but takes none now (federated, archived,
    /// read-only for the user, a direct room in which one of the two blocked
    /// the other): show the button disabled, "Video call unavailable for
    /// this type of room" (`videoconf.call_unavailable`).
    Unavailable,
}

/// What a call started now can be joined with (`Account.video_call_options`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct VideoCallOptions {
    /// The provider takes "microphone on or off" (`videoconf.mic`): offer
    /// the switch and pass it to `Account.join_video_call`.
    pub mic: bool,
    /// The same of the camera (`videoconf.cam`).
    pub cam: bool,
    /// The call opens on the server's own page, which may ask the user to
    /// sign in to the workspace: "The call opens in your browser"
    /// (`videoconf.embedded_hint_title`), "Sign in to this workspace in the
    /// browser if it asks you to." (`videoconf.embedded_hint_body`).
    pub embedded: bool,
}

/// Where the user joins a call (`Account.join_video_call`). `url` is made
/// for this user: whoever has it may be let into the call as them. Open it
/// at once in the browser or the provider's app; never show, save, share or
/// log it, and ask for a new one for every join. No Rust `Debug` prints it,
/// but the text forms the Kotlin and Swift bindings generate (`toString`,
/// `description`) do: never print this record.
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct VideoCallLink {
    /// An `https://` address (`http://` only when the account's server is
    /// itself `http://`), at most 8 KiB, without white space.
    pub url: String,
    /// The server's own conference page (`VideoCallOptions.embedded`).
    pub embedded: bool,
}

impl fmt::Debug for VideoCallLink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VideoCallLink")
            .field("embedded", &self.embedded)
            .finish_non_exhaustive()
    }
}

/// Whether room `rid` offers a video call: the one decision for the header,
/// a card's `again` and the calls of `Account`. The desktop's button
/// (`video_call_button`), and none in a direct room in which one of the two
/// blocked the other (the server refuses a start there).
pub(crate) fn offer(ws: &Workspace, rid: &str) -> Option<VideoCallOffer> {
    let blocked = || {
        matches!(
            permissions::room_state_block(ws, rid),
            Some(PostBlock::Blocker | PostBlock::Blocked)
        )
    };
    match video_call_button(ws, rid) {
        CallButton::Hidden => None,
        CallButton::Disabled => Some(VideoCallOffer::Unavailable),
        CallButton::Enabled if blocked() => Some(VideoCallOffer::Unavailable),
        CallButton::Enabled => Some(VideoCallOffer::Available),
    }
}

/// The call a system message names (`docs/teams-videoconf.md` §7.7); `None`
/// for any other message, whatever blocks it has.
pub(crate) fn call_of(m: &Message) -> Option<&str> {
    if !m.is_system() || m.t.as_deref() == Some("rm") {
        return None;
    }
    call_id_among(m, CALL_BLOCKS)
}

/// The card of row `m` (see [`VideoCallCard`]).
pub(crate) fn card(
    m: &Message,
    ws: &Workspace,
    url: &ServerUrl,
    calls: &CallCards,
) -> Option<VideoCallCard> {
    let call_id = call_of(m)?;
    let mut card = VideoCallCard {
        call_id: call_id.to_owned(),
        state: VideoCallState::Unavailable,
        can_join: false,
        again: None,
        faces: Vec::new(),
        joined: 0,
    };
    let call = match calls.state(call_id) {
        CardState::Loading => {
            card.state = VideoCallState::Loading;
            return Some(card);
        }
        CardState::Card(call) if call.rid == m.rid => call,
        CardState::Card(_) | CardState::Unavailable => return Some(card),
    };
    let mut people = false;
    match call.state {
        CallState::Calling => {
            card.state = VideoCallState::Calling;
            card.can_join = call.creator.as_deref() != ws.user_id();
        }
        CallState::Ongoing => {
            card.state = VideoCallState::Ongoing;
            card.can_join = true;
            people = true;
        }
        CallState::Ended {
            not_answered,
            direct,
        } => {
            card.state = VideoCallState::Ended {
                not_answered: not_answered && direct,
            };
            people = !direct;
            if direct && offer(ws, &m.rid) == Some(VideoCallOffer::Available) {
                card.again = call_again(ws, &m.rid, call).map(VideoCallAgain::from);
            }
        }
    }
    if people {
        card.faces = faces(call, url);
        card.joined = u32::try_from(call.joined).unwrap_or(u32::MAX);
    }
    Some(card)
}

/// The people of `call`, whose texts are bounded (`cards::bounded`).
fn faces(call: &CallCard, url: &ServerUrl) -> Vec<VideoCallFace> {
    call.faces
        .iter()
        .map(|f| VideoCallFace {
            name: f.name.clone(),
            avatar_url: (!f.username.is_empty())
                .then(|| url.avatar_user(&f.username, Some(AVATAR_PX))),
        })
        .collect()
}

impl From<CallAgain> for VideoCallAgain {
    fn from(a: CallAgain) -> Self {
        match a {
            CallAgain::Again => Self::Again,
            CallAgain::Back => Self::Back,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The address of a join is in no `Debug` output.
    #[test]
    fn no_join_address_in_debug() {
        let link = VideoCallLink {
            url: "https://meet.example.com/x?jwt=SECRET".into(),
            embedded: false,
        };
        assert_eq!(format!("{link:?}"), "VideoCallLink { embedded: false, .. }");
    }
}

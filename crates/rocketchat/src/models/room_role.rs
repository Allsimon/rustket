use serde::{Deserialize, Serialize};

use super::{UserRef, lenient};

/// A holder of room roles (`channels.roles` / `groups.roles`), gated under
/// `bound::ROOM_ROLE`: a holder whose `u._id` breaks its bound keeps an
/// empty reference (no user is found by it), an over-long user name is
/// absent.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(remote = "Self", default)]
pub struct RoomRole {
    pub u: UserRef,
    #[serde(deserialize_with = "lenient::vec")]
    pub roles: Vec<String>,
}

gated_model!(RoomRole, crate::bound::ROOM_ROLE);

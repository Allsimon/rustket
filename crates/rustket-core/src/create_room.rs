//! Creating a channel, private group, team, direct message (1:1 or group) or
//! discussion (`channels.create`, `groups.create`, `teams.create`,
//! `im.create`, `rooms.createDiscussion`): the kinds, the permission each
//! needs, the request and the call that makes the room and fetches it for
//! the workspace ([`crate::open::apply`]). Room names: [`names`].

pub mod names;

use rocketchat::RestClient;
use rocketchat::rest::CreateRoom as CreateParams;
use serde_json::Value;

use crate::Workspace;
use crate::open::{self, Opened, Target};
use crate::permissions;

/// What to create.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub enum Kind {
    #[default]
    Channel,
    Group,
    Team,
    DirectMessage,
    Discussion,
}

/// Whether the user may create `kind`.
pub fn allowed(ws: &Workspace, kind: Kind) -> bool {
    match kind {
        Kind::Channel => permissions::can_create_channel(ws),
        Kind::Group => permissions::can_create_group(ws),
        Kind::Team => permissions::can_create_team(ws),
        Kind::DirectMessage => permissions::can_create_dm(ws),
        Kind::Discussion => permissions::can_create_discussion(ws, None),
    }
}

/// `extraData` of a new channel, group or team room: the topic (when
/// given) and the broadcast flag (when on).
pub fn extra_data(topic: Option<String>, broadcast: bool) -> Value {
    let mut m = serde_json::Map::new();
    if let Some(t) = topic {
        m.insert("topic".into(), Value::String(t));
    }
    if broadcast {
        m.insert("broadcast".into(), Value::Bool(true));
    }
    Value::Object(m)
}

/// A creation request (pure data; see [`create`]).
#[derive(Debug, Clone)]
pub enum Request {
    Room {
        private: bool,
        params: CreateParams,
    },
    Team(Value),
    Direct(Vec<String>),
    Discussion {
        prid: String,
        name: String,
        reply: Option<String>,
        users: Vec<String>,
        /// Parent message (`pmid`).
        pmid: Option<String>,
    },
}

/// Creates the room and fetches it (with the subscription) for the workspace.
pub async fn create(rest: RestClient, req: Request) -> rocketchat::Result<Opened> {
    let rid = match req {
        Request::Room { private, params } => {
            let room = if private {
                rest.groups_create(&params).await?
            } else {
                rest.channels_create(&params).await?
            };
            room.id
        }
        Request::Team(body) => {
            let v: Value = rest.post("teams.create", &body).await?;
            v.pointer("/team/roomId")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .ok_or_else(|| rocketchat::Error::Protocol("missing team.roomId".into()))?
        }
        Request::Direct(users) => return open::resolve(rest, Target::Users(users)).await,
        Request::Discussion {
            prid,
            name,
            reply,
            users,
            pmid,
        } => {
            let refs: Vec<&str> = users.iter().map(String::as_str).collect();
            rest.rooms_create_discussion_from(
                &prid,
                pmid.as_deref(),
                &name,
                reply.as_deref(),
                &refs,
            )
            .await?
            .id
        }
    };
    open::resolve(rest, Target::Room(rid)).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn extra_data_carries_topic_and_broadcast() {
        assert_eq!(extra_data(None, false), json!({}));
        assert_eq!(
            extra_data(Some("Topic".into()), true),
            json!({"topic": "Topic", "broadcast": true})
        );
    }
}

//! The server's directory (`directory`): a typed query and its rows.

use serde_json::{Map, Value, json};

use super::{Query, RestClient};
use crate::RcDate;
use crate::error::Result;
use crate::models::DirectoryEntry;

/// Rows of one directory page, as the desktop asks for them.
pub const DIRECTORY_PAGE_SIZE: u64 = 25;

/// What the directory lists (its `type`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub enum DirectoryType {
    #[default]
    Channels,
    Users,
    Teams,
}

impl DirectoryType {
    pub const ALL: [DirectoryType; 3] = [
        DirectoryType::Channels,
        DirectoryType::Users,
        DirectoryType::Teams,
    ];

    pub fn api_type(self) -> &'static str {
        match self {
            DirectoryType::Channels => "channels",
            DirectoryType::Users => "users",
            DirectoryType::Teams => "teams",
        }
    }

    /// Sort keys the server accepts for this type.
    pub fn sorts(self) -> &'static [DirectorySort] {
        match self {
            DirectoryType::Users => &[
                DirectorySort::Name,
                DirectorySort::Username,
                DirectorySort::Created,
            ],
            _ => &[
                DirectorySort::Name,
                DirectorySort::Members,
                DirectorySort::Created,
            ],
        }
    }
}

/// The one key a directory page is sorted by.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DirectorySort {
    Name,
    Username,
    Members,
    Created,
}

impl DirectorySort {
    pub fn field(self) -> &'static str {
        match self {
            DirectorySort::Name => "name",
            DirectorySort::Username => "username",
            DirectorySort::Members => "usersCount",
            DirectorySort::Created => "createdAt",
        }
    }
}

/// One page of the directory: `type`, `text` (trimmed, left out when
/// blank), one sort key, `count` and `offset`.
#[derive(Clone, PartialEq, Eq)]
pub struct DirectoryQuery {
    pub kind: DirectoryType,
    pub text: String,
    pub sort: DirectorySort,
    pub ascending: bool,
    pub offset: u64,
    pub count: u64,
}

impl DirectoryQuery {
    pub fn query(&self) -> Query {
        let mut sort = Map::new();
        sort.insert(
            self.sort.field().to_owned(),
            json!(if self.ascending { 1 } else { -1 }),
        );
        Query::new()
            .push("type", self.kind.api_type())
            .opt("text", Some(self.text.trim()).filter(|t| !t.is_empty()))
            .push("sort", Value::Object(sort))
            .push("count", self.count)
            .push("offset", self.offset)
    }
}

/// What a directory row is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DirectoryItemKind {
    Channel { private: bool },
    Team { private: bool },
    User,
}

/// One directory row (channel, team or user) as a client shows it. A
/// user's e-mail is never read ([`DirectoryEntry`] has no field for it).
#[derive(Debug, Clone, PartialEq)]
pub struct DirectoryItem {
    pub id: String,
    pub kind: DirectoryItemKind,
    /// The room's name, else the username, else the id.
    pub name: String,
    pub fname: Option<String>,
    pub username: Option<String>,
    /// A non-empty topic.
    pub topic: Option<String>,
    pub users_count: Option<u64>,
    pub rooms_count: Option<u64>,
    pub created: Option<RcDate>,
    pub avatar_etag: Option<String>,
}

impl DirectoryItem {
    /// The row of a gated `directory` row of a page of `kind`.
    pub fn from_row(kind: DirectoryType, r: DirectoryEntry) -> Self {
        let private = r.t.as_deref() == Some("p");
        let kind = match kind {
            DirectoryType::Users => DirectoryItemKind::User,
            DirectoryType::Teams => DirectoryItemKind::Team { private },
            DirectoryType::Channels if r.team_main == Some(true) => {
                DirectoryItemKind::Team { private }
            }
            DirectoryType::Channels => DirectoryItemKind::Channel { private },
        };
        Self {
            name: r
                .name
                .or_else(|| r.username.clone())
                .unwrap_or_else(|| r.id.clone()),
            id: r.id,
            kind,
            fname: r.fname,
            username: r.username,
            topic: r.topic.filter(|t| !t.is_empty()),
            users_count: r.users_count,
            rooms_count: r.rooms_count,
            created: r.created_at.or(r.ts),
            avatar_etag: r.avatar_etag,
        }
    }

    /// The title a row shows: a user's display name, a room's non-empty
    /// display name, else [`Self::name`].
    pub fn title(&self) -> &str {
        match self.kind {
            DirectoryItemKind::User => self.fname.as_deref().unwrap_or(&self.name),
            _ => self
                .fname
                .as_deref()
                .filter(|f| !f.is_empty())
                .unwrap_or(&self.name),
        }
    }
}

/// One page of the directory.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DirectoryPage {
    pub rows: Vec<DirectoryItem>,
    pub offset: u64,
    pub total: u64,
}

impl RestClient {
    /// One page of [`RestClient::directory`] for `q`, its rows read by
    /// [`DirectoryItem::from_row`] (a refused row drops only itself).
    pub async fn directory_page(&self, q: &DirectoryQuery) -> Result<DirectoryPage> {
        let p = self.directory(&q.query()).await?;
        Ok(DirectoryPage {
            rows: p
                .items
                .into_iter()
                .map(|r| DirectoryItem::from_row(q.kind, r))
                .collect(),
            offset: p.offset,
            total: p.total,
        })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn query_has_type_text_sort_and_paging() {
        let q = DirectoryQuery {
            kind: DirectoryType::Users,
            text: " ali ".into(),
            sort: DirectorySort::Created,
            ascending: false,
            offset: 25,
            count: DIRECTORY_PAGE_SIZE,
        };
        let s = q.query().apply("directory");
        assert!(s.contains("type=users"), "{s}");
        assert!(s.contains("text=ali"), "{s}");
        assert!(s.contains("sort=%7B%22createdAt%22%3A-1%7D"), "{s}");
        assert!(s.contains("count=25") && s.contains("offset=25"), "{s}");
        let q = DirectoryQuery {
            text: "  ".into(),
            ..q
        };
        assert!(!q.query().apply("d").contains("text="));
    }

    /// An e-mail in the payload is not read; a channel that is a team's
    /// main room is a team.
    #[test]
    fn rows_drop_emails_and_take_their_kind() {
        let v = json!({"_id": "u1", "name": "Alice", "username": "alice",
            "emails": [{"address": "alice@example.com", "verified": true}]});
        let e: DirectoryEntry = serde_json::from_value(v).unwrap();
        let item = DirectoryItem::from_row(DirectoryType::Users, e);
        assert_eq!(item.kind, DirectoryItemKind::User);
        assert!(!format!("{item:?}").contains("example.com"));
        let v = json!({"_id": "r1", "name": "t", "t": "p", "teamMain": true, "topic": ""});
        let e: DirectoryEntry = serde_json::from_value(v).unwrap();
        let item = DirectoryItem::from_row(DirectoryType::Channels, e);
        assert_eq!(item.kind, DirectoryItemKind::Team { private: true });
        assert_eq!(item.topic, None);
        assert_eq!(item.title(), "t");
    }
}

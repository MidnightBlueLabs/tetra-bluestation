//! Identity of nodes and of their connections.

use serde::Serialize;

/// Stable key of a node: its declared username, or `anonymous@<peer>` in anonymous mode.
pub type NodeKey = String;

/// One connection of a node. Fresh per accepted WebSocket session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SessionId(uuid::Uuid);

impl SessionId {
    pub fn new() -> Self {
        Self(uuid::Uuid::new_v4())
    }
}

impl std::fmt::Display for SessionId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl Serialize for SessionId {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

/// Why the control service knows about a node.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum NodeOrigin {
    /// Listed in the clients file
    Declared,
    /// Known from the database, but no longer in the clients file; shown read-only
    Retired,
    /// Connected without credentials in anonymous mode; forgotten on disconnect
    Anonymous,
}

pub fn anonymous_key(peer: &str) -> NodeKey {
    format!("anonymous@{peer}")
}

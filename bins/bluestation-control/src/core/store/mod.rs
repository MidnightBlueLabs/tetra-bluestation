//! Persistence of telemetry, lifecycle and command history.
//!
//! The core talks to a [`Store`] in domain terms only. Writes are queued and batched by the
//! implementation; [`Store::submit`] never blocks the caller, and drops (and counts) writes the
//! queue has no room for. Command intents go through [`Store::begin_command`] instead, which
//! returns only once the record is committed, so no command reaches the wire unlogged.

mod sqlite;

use serde::Serialize;
use tetra_netcom::protocols::netcom::node::NodeType;
use tetra_netcom::protocols::netcom::telemetry::EndpointKind;
use tetra_netcom::protocols::netcom::telemetry::SystemState;

pub use sqlite::SqliteStore;

use crate::core::event::CommandStatus;
use crate::core::identity::{NodeKey, SessionId};

/// A node as remembered from earlier runs.
#[derive(Debug, Clone, PartialEq)]
pub struct StoredNode {
    pub key: NodeKey,
    pub declared_type: Option<NodeType>,
    pub label: String,
    pub first_seen_ms: Option<u64>,
    pub last_seen_ms: Option<u64>,
    pub last_boot_id: Option<u64>,
    pub last_version: Option<String>,
}

/// Category of command rows in the history; their kind is the command status.
pub const COMMAND_CATEGORY: &str = "command";

/// A read of the stored history: events and commands, newest first.
#[derive(Debug, Clone, PartialEq)]
pub struct HistoryQuery {
    /// Only these nodes; None for every node.
    pub nodes: Option<NodeFilter>,
    /// Only these (category, kind) pairs; None for every type.
    pub types: Option<Vec<(String, String)>>,
    pub limit: usize,
    pub offset: usize,
    /// Only rows up to this mark, so pages stay put while new rows arrive; None for all rows.
    pub upto: Option<HistoryMark>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct NodeFilter {
    pub keys: Vec<NodeKey>,
    /// Also rows without a node, e.g. dashboard sign-ins.
    pub without_node: bool,
}

/// Position in the history: the newest event `seq` and command row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
pub struct HistoryMark {
    pub event_seq: u64,
    pub command_row: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct HistoryRow {
    /// "event" or "command"
    pub source: &'static str,
    /// Event `seq`, or command row number
    pub id: u64,
    pub ts_ms: u64,
    pub node: Option<NodeKey>,
    pub category: String,
    pub kind: String,
    pub payload: serde_json::Value,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct HistoryPage {
    pub rows: Vec<HistoryRow>,
    /// Rows matching the query, on all pages
    pub total: u64,
    /// Newest rows stored now, whatever `upto` was
    pub head: HistoryMark,
}

/// What the history holds, to filter it by.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct HistoryFacets {
    /// Nodes with history
    pub nodes: Vec<NodeKey>,
    /// Some rows have no node
    pub without_node: bool,
    /// (category, kind) pairs present, sorted
    pub types: Vec<(String, String)>,
}

/// A remembered match of a link's two ends; see `core::topology`.
#[derive(Debug, Clone, PartialEq)]
pub struct StoredLink {
    pub source: NodeKey,
    pub kind: EndpointKind,
    pub address: String,
    pub username: String,
    pub target: NodeKey,
    pub matched_ms: u64,
}

#[derive(Debug, Clone)]
pub struct CommandRecord {
    pub cmd_id: String,
    pub requested_ms: u64,
    pub origin: &'static str,
    pub operator: Option<String>,
    pub node_key: NodeKey,
    pub session_id: Option<SessionId>,
    /// The action as JSON
    pub action: String,
    pub request_type: String,
    pub status: CommandStatus,
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
pub enum WriteOp {
    /// The nodes of the clients file. Only declared nodes get a row in `nodes`.
    SyncDeclared {
        nodes: Vec<(NodeKey, NodeType, String)>,
    },
    NodeIdentified {
        key: NodeKey,
        ts_ms: u64,
        boot_id: u64,
        version: String,
        capabilities: String,
    },
    NodeSeen {
        key: NodeKey,
        ts_ms: u64,
    },
    SessionOpened {
        session_id: SessionId,
        key: NodeKey,
        peer: String,
        ts_ms: u64,
    },
    SessionIdentified {
        session_id: SessionId,
        ts_ms: u64,
        boot_id: u64,
        version: String,
    },
    SessionClosed {
        session_id: SessionId,
        ts_ms: u64,
        reason: String,
    },
    /// At startup: sessions an earlier run left open (it did not stop cleanly) ended by now.
    CloseDanglingSessions {
        ts_ms: u64,
    },
    Event {
        seq: u64,
        ts_ms: u64,
        key: Option<NodeKey>,
        session_id: Option<SessionId>,
        category: &'static str,
        kind: &'static str,
        payload: String,
    },
    SystemSample {
        key: NodeKey,
        session_id: SessionId,
        sample: SystemState,
    },
    /// A command record written in one go, e.g. a rejected command
    Command(CommandRecord),
    LinkMatched(StoredLink),
    CommandCompleted {
        cmd_id: String,
        ts_ms: u64,
        status: CommandStatus,
        handle: Option<u32>,
        result: Option<String>,
        error: Option<String>,
    },
}

impl WriteOp {
    /// Event sequence number carried by the write, used to describe gaps.
    pub fn seq(&self) -> Option<u64> {
        match self {
            WriteOp::Event { seq, .. } => Some(*seq),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct StoreHealth {
    /// Writes waiting to be committed
    pub queued: usize,
    /// Writes dropped since start because the queue was full or a write failed
    pub dropped_total: u64,
    pub last_error: Option<String>,
}

pub trait Store: Send + Sync {
    fn load_nodes(&self) -> Result<Vec<StoredNode>, String>;
    /// The most recent remembered link matches, at most `limit`.
    fn load_links(&self, limit: usize) -> Result<Vec<StoredLink>, String>;
    /// Highest event `seq` stored, or 0.
    fn last_seq(&self) -> Result<u64, String>;
    /// Queue a write. Never blocks; a write that does not fit is dropped and counted.
    fn submit(&self, op: WriteOp);
    /// Commit a command intent before it is sent. An error means the command must not be sent.
    fn begin_command(&self, record: CommandRecord) -> Result<(), String>;
    fn health(&self) -> StoreHealth;
    /// A page of committed history. Writes still queued are not included.
    fn history(&self, query: &HistoryQuery) -> Result<HistoryPage, String>;
    fn history_facets(&self) -> Result<HistoryFacets, String>;
    /// Commit everything queued and stop accepting writes.
    fn close(&self);
}

#[cfg(test)]
pub mod testing {
    use std::sync::Mutex;

    use super::*;

    /// Records writes in memory; can be told to refuse command intents.
    #[derive(Default)]
    pub struct RecordingStore {
        pub ops: Mutex<Vec<WriteOp>>,
        pub commands: Mutex<Vec<CommandRecord>>,
        pub refuse_commands: std::sync::atomic::AtomicBool,
        pub nodes: Vec<StoredNode>,
        pub links: Vec<StoredLink>,
        pub last_seq: u64,
        /// History queries received, answered with `history_page`.
        pub history_queries: Mutex<Vec<HistoryQuery>>,
        pub history_page: HistoryPage,
    }

    impl Store for RecordingStore {
        fn load_nodes(&self) -> Result<Vec<StoredNode>, String> {
            Ok(self.nodes.clone())
        }

        fn load_links(&self, limit: usize) -> Result<Vec<StoredLink>, String> {
            Ok(self.links.iter().take(limit).cloned().collect())
        }

        fn last_seq(&self) -> Result<u64, String> {
            Ok(self.last_seq)
        }

        fn submit(&self, op: WriteOp) {
            self.ops.lock().unwrap().push(op);
        }

        fn begin_command(&self, record: CommandRecord) -> Result<(), String> {
            if self.refuse_commands.load(std::sync::atomic::Ordering::Relaxed) {
                return Err("disk full".to_string());
            }
            self.commands.lock().unwrap().push(record);
            Ok(())
        }

        fn health(&self) -> StoreHealth {
            StoreHealth::default()
        }

        fn history(&self, query: &HistoryQuery) -> Result<HistoryPage, String> {
            self.history_queries.lock().unwrap().push(query.clone());
            Ok(self.history_page.clone())
        }

        fn history_facets(&self) -> Result<HistoryFacets, String> {
            Ok(HistoryFacets::default())
        }

        fn close(&self) {}
    }
}

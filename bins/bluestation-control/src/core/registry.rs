//! Every node the control service knows about, and the session it is connected through.

use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use serde::Serialize;
use tetra_netcom::protocols::netcom::node::NodeType;
use tetra_netcom::protocols::netcom::telemetry::TelemetryEventType;

use crate::core::identity::{NodeKey, NodeOrigin, SessionId};
use crate::core::link::Link;
use crate::core::state::{AspectKind, NodeState, SYSTEM_STALE_INTERVALS};
use crate::core::topology::LinkMemory;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionPhase {
    /// Connected, capabilities not yet reported
    Connecting,
    /// Identified; subscriptions and snapshots in progress
    Syncing,
    Live,
}

/// Connection state of a node.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum NodeStatus {
    /// Not connected during this run of the service
    Unknown,
    Online {
        phase: SessionPhase,
    },
    /// Was connected during this run; its last known state is kept
    Stale,
}

/// How current the data of one aspect is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Freshness {
    Unknown,
    Live,
    Stale,
}

pub struct ActiveSession {
    pub id: SessionId,
    pub peer: String,
    pub connected_ms: u64,
    pub link: Link,
    pub phase: SessionPhase,
    /// Telemetry kinds the node confirmed we are subscribed to
    pub subscribed: HashSet<TelemetryEventType>,
    /// Set to make the session close itself
    pub close: Arc<AtomicBool>,
}

/// What earlier sessions (possibly in earlier runs) revealed about a node.
#[derive(Debug, Clone, Default)]
pub struct NodeHistory {
    pub first_seen_ms: Option<u64>,
    pub last_seen_ms: Option<u64>,
    pub last_boot_id: Option<u64>,
    pub last_version: Option<String>,
}

pub struct NodeRecord {
    pub key: NodeKey,
    pub label: String,
    pub origin: NodeOrigin,
    pub declared_type: Option<NodeType>,
    pub history: NodeHistory,
    pub active: Option<ActiveSession>,
    /// Connected at some point during this run
    pub seen_this_run: bool,
    pub state: NodeState,
}

impl NodeRecord {
    pub fn new(key: NodeKey, label: String, origin: NodeOrigin, declared_type: Option<NodeType>) -> Self {
        Self {
            key,
            label,
            origin,
            declared_type,
            history: NodeHistory::default(),
            active: None,
            seen_this_run: false,
            state: NodeState::default(),
        }
    }

    pub fn status(&self) -> NodeStatus {
        match (&self.active, self.seen_this_run) {
            (Some(active), _) => NodeStatus::Online { phase: active.phase },
            (None, true) => NodeStatus::Stale,
            (None, false) => NodeStatus::Unknown,
        }
    }

    /// The node's type: as reported, else as declared.
    pub fn node_type(&self) -> Option<NodeType> {
        self.state.capabilities.as_ref().map(|c| c.node_type).or(self.declared_type)
    }

    pub fn is_current(&self, session: SessionId) -> bool {
        self.active.as_ref().is_some_and(|a| a.id == session)
    }

    /// Live: established in the current session and kept current by an active subscription
    /// (and, for `SystemState`, recently sampled). Stale: data from an earlier session, a lost
    /// subscription, or an overdue sample. Unknown: no data during this run.
    pub fn freshness(&self, aspect: AspectKind, now_ms: u64) -> Freshness {
        let Some(meta) = self.state.meta(aspect) else {
            return Freshness::Unknown;
        };
        let Some(as_of) = meta.as_of_ms else {
            return Freshness::Unknown;
        };
        let Some(active) = &self.active else {
            return Freshness::Stale;
        };
        if meta.session != Some(active.id) {
            return Freshness::Stale;
        }
        if let Some(kind) = aspect.telemetry()
            && !active.subscribed.contains(&kind)
        {
            return Freshness::Stale;
        }
        if aspect == AspectKind::System {
            let interval = self.state.system.latest().map_or(5000, |s| s.interval_ms.max(1));
            if now_ms.saturating_sub(as_of) > interval * SYSTEM_STALE_INTERVALS {
                return Freshness::Stale;
            }
        }
        Freshness::Live
    }
}

pub struct Network {
    /// Sequence number of the last event
    pub seq: u64,
    pub nodes: BTreeMap<NodeKey, NodeRecord>,
    /// Which node is at the far end of each link, as learned so far
    pub links: LinkMemory,
}

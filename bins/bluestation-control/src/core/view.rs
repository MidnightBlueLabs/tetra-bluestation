//! Read models handed to frontends. Built under the state lock, and stamped with the `seq`
//! of the last event they include, so a frontend can apply later events on top.

use serde::Serialize;
use tetra_netcom::protocols::netcom::node::{NodeCapabilities, NodeType};
use tetra_netcom::protocols::netcom::subscriber_provisioning::SubscriberProvisioningVersion;
use tetra_netcom::protocols::netcom::telemetry::{CallInfo, EndpointStatus, InboundSession, MsInfo, SystemState};

use crate::core::identity::{NodeKey, NodeOrigin};
use crate::core::provisioning::{ProvisioningSync, sync_of};
use crate::core::registry::{Freshness, NodeRecord, NodeStatus};
use crate::core::state::{AspectKind, KindState};
use crate::core::store::StoreHealth;
use crate::core::topology::Topology;

#[derive(Debug, Clone, Serialize)]
pub struct NodeSummary {
    pub key: NodeKey,
    pub label: String,
    pub origin: NodeOrigin,
    pub declared_type: Option<NodeType>,
    /// Type as reported in the capabilities, else as declared
    pub node_type: Option<NodeType>,
    pub status: NodeStatus,
    pub peer: Option<String>,
    pub connected_ms: Option<u64>,
    /// Last time the node was connected, possibly in an earlier run
    pub last_seen_ms: Option<u64>,
    pub version: Option<String>,
    /// Registered MSes, for a base station
    pub ms_count: Option<AspectView<usize>>,
    /// How far a base station applied the subscriber provisioning
    pub provisioning: Option<ProvisioningSync>,
}

#[derive(Debug, Clone, Serialize)]
pub struct NetworkOverview {
    pub seq: u64,
    pub nodes: Vec<NodeSummary>,
    pub topology: Topology,
    pub store: StoreHealth,
}

#[derive(Debug, Clone, Serialize)]
pub struct AspectView<T> {
    pub freshness: Freshness,
    pub as_of_ms: Option<u64>,
    pub data: T,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum KindView {
    Unknown,
    BaseStation {
        mses: AspectView<Vec<MsInfo>>,
        calls: AspectView<Vec<CallInfo>>,
    },
    SubscriberService {
        /// Version of the provisioning mirrored from the service, once retrieved
        #[serde(serialize_with = "crate::core::provisioning::serialize_version")]
        provisioning: Option<SubscriberProvisioningVersion>,
        ms_count: Option<usize>,
        cck_count: Option<usize>,
    },
    NetworkCore,
}

#[derive(Debug, Clone, Serialize)]
pub struct ConnectivityView {
    /// Endpoints the node connects to (for a base station also its Brew link)
    pub outbound: Vec<EndpointStatus>,
    /// Peers connected to the node's own servers
    pub inbound: Vec<InboundSession>,
}

#[derive(Debug, Clone, Serialize)]
pub struct NodeDetail {
    pub seq: u64,
    pub summary: NodeSummary,
    pub capabilities: AspectView<Option<NodeCapabilities>>,
    pub system: AspectView<Option<SystemState>>,
    pub connectivity: AspectView<ConnectivityView>,
    pub kind: KindView,
}

/// `mirrored`: version of the subscriber provisioning shown, to compare base stations with.
pub fn summary(node: &NodeRecord, now_ms: u64, mirrored: Option<SubscriberProvisioningVersion>) -> NodeSummary {
    NodeSummary {
        key: node.key.clone(),
        label: node.label.clone(),
        origin: node.origin,
        declared_type: node.declared_type,
        node_type: node.node_type(),
        status: node.status(),
        peer: node.active.as_ref().map(|a| a.peer.clone()),
        connected_ms: node.active.as_ref().map(|a| a.connected_ms),
        last_seen_ms: node.history.last_seen_ms,
        version: node
            .state
            .capabilities
            .as_ref()
            .map(|c| c.version.clone())
            .or_else(|| node.history.last_version.clone()),
        ms_count: match &node.state.kind {
            KindState::BaseStation(bs) => Some(aspect(node, AspectKind::Mses, now_ms, bs.mses.len())),
            _ => None,
        },
        provisioning: (node.node_type() == Some(NodeType::BaseStation)).then(|| sync_of(node, mirrored, now_ms)),
    }
}

fn aspect<T>(node: &NodeRecord, aspect: AspectKind, now_ms: u64, data: T) -> AspectView<T> {
    AspectView {
        freshness: node.freshness(aspect, now_ms),
        as_of_ms: node.state.meta(aspect).and_then(|m| m.as_of_ms),
        data,
    }
}

pub fn detail(node: &NodeRecord, seq: u64, now_ms: u64, mirrored: Option<SubscriberProvisioningVersion>) -> NodeDetail {
    let kind = match &node.state.kind {
        KindState::Unknown => KindView::Unknown,
        KindState::SubscriberService(s) => KindView::SubscriberService {
            provisioning: s.provisioning.version(),
            ms_count: s.provisioning.get().map(|p| p.mses().count()),
            cck_count: s.ccks.as_ref().map(Vec::len),
        },
        KindState::NetworkCore => KindView::NetworkCore,
        KindState::BaseStation(bs) => KindView::BaseStation {
            mses: aspect(node, AspectKind::Mses, now_ms, bs.mses.mses()),
            calls: aspect(node, AspectKind::Calls, now_ms, bs.calls.calls()),
        },
    };
    NodeDetail {
        seq,
        summary: summary(node, now_ms, mirrored),
        capabilities: aspect(node, AspectKind::Capabilities, now_ms, node.state.capabilities.clone()),
        system: aspect(node, AspectKind::System, now_ms, node.state.system.latest().cloned()),
        connectivity: aspect(
            node,
            AspectKind::Connectivity,
            now_ms,
            ConnectivityView {
                outbound: node.state.connectivity.endpoints(),
                inbound: node.state.connectivity.inbound(),
            },
        ),
        kind,
    }
}

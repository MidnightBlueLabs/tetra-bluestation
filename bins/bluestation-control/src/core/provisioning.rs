//! The subscriber provisioning as frontends see it: managed at exactly one subscriber service,
//! mirrored from it (see [`state::provisioning`](crate::core::state::provisioning)), and
//! applied by the base stations.

use serde::{Serialize, Serializer};
use tetra_netcom::protocols::netcom::node::NodeType;
use tetra_netcom::protocols::netcom::request::NetcomRequestType;
use tetra_netcom::protocols::netcom::subscriber_provisioning::{DefaultTgProfile, MsProfile, SubscriberProvisioningVersion, TgProfile};
use tetra_netcom::protocols::netcom::subscriber_service::CckInfo;
use tetra_netcom::protocols::netcom::tetra::AieAlg;

use crate::core::error::ControlError;
use crate::core::identity::NodeKey;
use crate::core::registry::{Freshness, Network, NodeRecord, NodeStatus, SessionPhase};
use crate::core::state::AspectKind;

/// Serializes a version for browsers: the random 64-bit generation as 16 hex digits, which a
/// JavaScript number could not hold.
pub fn serialize_version<S: Serializer>(version: &Option<SubscriberProvisioningVersion>, s: S) -> Result<S::Ok, S::Error> {
    #[derive(Serialize)]
    struct Shown {
        generation: String,
        revision: u64,
    }
    version
        .map(|v| Shown {
            generation: format!("{:016x}", v.generation),
            revision: v.revision,
        })
        .serialize(s)
}

/// How the provisioning a base station applied compares with the mirrored one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncState {
    InSync,
    /// Applied another generation, or an older revision
    Behind,
    /// No live `SystemState` from the base station, or no provisioning to compare with
    Unknown,
    /// The base station uses no subscriber provisioning
    NotProvisioned,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ProvisioningSync {
    pub state: SyncState,
    /// Version the base station reports to have applied
    #[serde(serialize_with = "serialize_version")]
    pub applied: Option<SubscriberProvisioningVersion>,
}

/// Compare the version in the base station's latest live `SystemState` with `mirrored`.
pub fn sync_of(node: &NodeRecord, mirrored: Option<SubscriberProvisioningVersion>, now_ms: u64) -> ProvisioningSync {
    let sample = node
        .state
        .system
        .latest()
        .filter(|_| node.freshness(AspectKind::System, now_ms) == Freshness::Live);
    let Some(sample) = sample else {
        return ProvisioningSync {
            state: SyncState::Unknown,
            applied: None,
        };
    };
    let Some(applied) = sample.subscriber_provisioning else {
        return ProvisioningSync {
            state: SyncState::NotProvisioned,
            applied: None,
        };
    };
    let state = match mirrored {
        Some(m) if m == applied => SyncState::InSync,
        Some(m) if m.generation != applied.generation || applied.revision < m.revision => SyncState::Behind,
        // The mirror has yet to follow a change the base station already applied
        _ => SyncState::Unknown,
    };
    ProvisioningSync {
        state,
        applied: Some(applied),
    }
}

/// The identified subscriber services that allow `request`.
fn candidates(net: &Network, request: NetcomRequestType) -> Vec<&NodeRecord> {
    net.nodes
        .values()
        .filter(|n| {
            n.node_type() == Some(NodeType::SubscriberService)
                && n.active.as_ref().is_some_and(|a| a.phase != SessionPhase::Connecting)
                && n.state.capabilities.as_ref().is_some_and(|c| c.allowed_requests.contains(&request))
        })
        .collect()
}

/// The one identified subscriber service that allows `request`. More than one is refused:
/// the provisioning must have a single authority.
fn single(net: &Network, request: NetcomRequestType) -> Result<&NodeRecord, ControlError> {
    match candidates(net, request).as_slice() {
        [one] => Ok(*one),
        [] => Err(ControlError::NoProvisioningAuthority(format!(
            "no connected subscriber service allows {request:?}"
        ))),
        many => Err(ControlError::NoProvisioningAuthority(format!(
            "{} connected subscriber services allow {request:?} ({}), but the subscriber provisioning must be \
             managed at exactly one; refusing",
            many.len(),
            many.iter().map(|n| n.key.as_str()).collect::<Vec<_>>().join(", ")
        ))),
    }
}

/// The subscriber service provisioning edits and CCK generation go to.
pub(crate) fn authority(net: &Network) -> Result<&NodeRecord, ControlError> {
    single(net, NetcomRequestType::EditSubscriberProvisioning)
}

/// Nodes a provisioning action refused before it had a target is logged against: the
/// connected subscriber services that allow editing, else every known subscriber service.
pub(crate) fn refusal_keys(net: &Network) -> Vec<NodeKey> {
    let contenders = candidates(net, NetcomRequestType::EditSubscriberProvisioning);
    let nodes = match contenders.is_empty() {
        false => contenders,
        true => net
            .nodes
            .values()
            .filter(|n| n.node_type() == Some(NodeType::SubscriberService))
            .collect(),
    };
    nodes.into_iter().map(|n| n.key.clone()).collect()
}

/// The subscriber service whose provisioning is shown.
pub(crate) fn source(net: &Network) -> Result<&NodeRecord, ControlError> {
    single(net, NetcomRequestType::GetSubscriberProvisioning)
}

/// Version of the provisioning shown, if there is one.
pub(crate) fn mirrored_version(net: &Network) -> Option<SubscriberProvisioningVersion> {
    source(net).ok()?.state.subscriber_service()?.provisioning.version()
}

/// An MS as shown to frontends. The TEI, 60 bits, is a decimal string so browsers keep every
/// digit.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MsView {
    pub issi: u32,
    pub label: Option<String>,
    pub tei: Option<String>,
    pub enabled: bool,
    pub has_key: bool,
    pub profiles: Vec<u32>,
    /// Air interface encryption algorithm the MS supports, None for a clear-only MS
    pub aie_alg: Option<AieAlg>,
}

/// What a subscriber service is to the provisioning shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ServiceRole {
    /// The provisioning shown is mirrored from it
    Source,
    /// One of several connected subscriber services offering the provisioning, so none is shown
    Conflict,
    /// Not connected, or does not offer the provisioning to this control service
    Unavailable,
}

/// A node holding or applying the provisioning, by type.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ProvisioningNodeKind {
    SubscriberService {
        role: ServiceRole,
        /// Version of the provisioning mirrored from it
        #[serde(serialize_with = "serialize_version")]
        version: Option<SubscriberProvisioningVersion>,
    },
    BaseStation {
        sync: ProvisioningSync,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ProvisioningNode {
    pub key: NodeKey,
    pub label: String,
    pub status: NodeStatus,
    #[serde(flatten)]
    pub kind: ProvisioningNodeKind,
}

/// The subscriber provisioning, its CCKs, the subscriber services holding it and how far the
/// base stations applied it.
#[derive(Debug, Clone, Serialize)]
pub struct ProvisioningView {
    pub seq: u64,
    /// Subscriber service the provisioning is mirrored from
    pub source: Option<NodeKey>,
    /// Why no provisioning is shown
    pub error: Option<String>,
    /// Why the provisioning can't be edited now
    pub edit_error: Option<String>,
    #[serde(serialize_with = "serialize_version")]
    pub version: Option<SubscriberProvisioningVersion>,
    pub unknown_ms_profile: Option<u32>,
    /// Air interface encryption algorithms talkgroups may require. None: encryption is disabled,
    /// so talkgroups can't require air interface or end-to-end encryption.
    pub aie_algs: Vec<AieAlg>,
    pub default_tg_profile: Option<DefaultTgProfile>,
    pub tg_profiles: Vec<TgProfile>,
    pub ms_profiles: Vec<MsProfile>,
    pub mses: Vec<MsView>,
    /// CCK identifiers, oldest first, without keys; None if not listed
    pub ccks: Option<Vec<CckInfo>>,
    pub can_generate_cck: bool,
    /// Subscriber services, then base stations
    pub nodes: Vec<ProvisioningNode>,
}

pub fn view(net: &Network, now_ms: u64) -> ProvisioningView {
    let source = source(net);
    let authority = authority(net);
    let service = source.as_ref().ok().and_then(|n| n.state.subscriber_service());
    let mirror = service.and_then(|s| s.provisioning.get());
    let error = match (&source, mirror) {
        (Err(e), _) => Some(e.to_string()),
        (Ok(_), None) => Some("the subscriber provisioning has not been retrieved yet".to_string()),
        (Ok(_), Some(_)) => None,
    };
    let mirrored = mirror.map(|m| m.version());
    ProvisioningView {
        seq: net.seq,
        source: source.as_ref().ok().map(|n| n.key.clone()),
        error,
        edit_error: authority.as_ref().err().map(ToString::to_string),
        version: mirrored,
        unknown_ms_profile: mirror.and_then(|m| m.unknown_ms_profile()),
        aie_algs: service.map(|s| s.aie_algs.clone()).unwrap_or_default(),
        default_tg_profile: mirror.and_then(|m| m.default_tg_profile().cloned()),
        tg_profiles: mirror.map(|m| m.tg_profiles().cloned().collect()).unwrap_or_default(),
        ms_profiles: mirror.map(|m| m.ms_profiles().cloned().collect()).unwrap_or_default(),
        mses: mirror
            .map(|m| {
                m.mses()
                    .map(|ms| MsView {
                        issi: ms.issi,
                        label: ms.label.clone(),
                        tei: ms.tei.map(|t| t.to_string()),
                        enabled: ms.enabled,
                        has_key: ms.has_key,
                        profiles: ms.profiles.clone(),
                        aie_alg: ms.aie_alg,
                    })
                    .collect()
            })
            .unwrap_or_default(),
        ccks: service.and_then(|s| s.ccks.clone()),
        can_generate_cck: authority
            .as_ref()
            .ok()
            .and_then(|n| n.state.capabilities.as_ref())
            .is_some_and(|c| c.allowed_requests.contains(&NetcomRequestType::GenerateCck)),
        nodes: provisioning_nodes(net, source.as_ref().ok().map(|n| &n.key), mirrored, now_ms),
    }
}

fn provisioning_nodes(
    net: &Network,
    source: Option<&NodeKey>,
    mirrored: Option<SubscriberProvisioningVersion>,
    now_ms: u64,
) -> Vec<ProvisioningNode> {
    let offering = candidates(net, NetcomRequestType::GetSubscriberProvisioning);
    let role = |n: &NodeRecord| match source == Some(&n.key) {
        true => ServiceRole::Source,
        false if offering.len() > 1 && offering.iter().any(|o| o.key == n.key) => ServiceRole::Conflict,
        false => ServiceRole::Unavailable,
    };
    let mut nodes: Vec<_> = net
        .nodes
        .values()
        .filter_map(|n| {
            let kind = match n.node_type()? {
                NodeType::SubscriberService => ProvisioningNodeKind::SubscriberService {
                    role: role(n),
                    version: n.state.subscriber_service().and_then(|s| s.provisioning.version()),
                },
                NodeType::BaseStation => ProvisioningNodeKind::BaseStation {
                    sync: sync_of(n, mirrored, now_ms),
                },
                _ => return None,
            };
            Some(ProvisioningNode {
                key: n.key.clone(),
                label: n.label.clone(),
                status: n.status(),
                kind,
            })
        })
        .collect();
    // Subscriber services first; the stable sort keeps each type in key order
    nodes.sort_by_key(|n| matches!(n.kind, ProvisioningNodeKind::BaseStation { .. }));
    nodes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_shown_without_losing_digits() {
        let sync = ProvisioningSync {
            state: SyncState::InSync,
            applied: Some(SubscriberProvisioningVersion {
                generation: u64::MAX - 1,
                revision: 3,
            }),
        };
        assert_eq!(
            serde_json::to_string(&sync).unwrap(),
            r#"{"state":"in_sync","applied":{"generation":"fffffffffffffffe","revision":3}}"#
        );
    }
}

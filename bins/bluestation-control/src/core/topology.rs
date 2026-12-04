//! The links between nodes, for the network overview.
//!
//! Every node has a link to this control service, in the state of its session. Links between
//! other nodes are found by matching the two ends: a node B reports each endpoint it connects
//! to with the username it logs in with, and a node C reports the peers connected to its own
//! servers with the username they logged in with. An endpoint of B and an inbound session of C
//! with the same kind and username are the same link.
//!
//! A successful match is remembered per (B, kind, address), so a link that is down still points
//! at C, and a session at C still identifies B when B is not connected to this service.
//! Endpoints and sessions that match nothing are drawn to an external node.

use std::collections::{HashMap, HashSet};

use serde::Serialize;
use tetra_netcom::protocols::netcom::telemetry::{EndpointKind, EndpointState};

use crate::core::identity::{NodeKey, NodeOrigin};
use crate::core::registry::{Freshness, Network, NodeRecord, NodeStatus};
use crate::core::state::AspectKind;

/// Most remembered matches kept in memory; the oldest are forgotten beyond this.
pub const LINK_MEMORY_MAX: usize = 4096;

pub const CONTROL_ID: &str = "control";

pub fn node_id(key: &str) -> String {
    format!("node:{key}")
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct LinkKey {
    pub source: NodeKey,
    pub kind: EndpointKind,
    pub address: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Remembered {
    pub username: String,
    pub target: NodeKey,
    pub matched_ms: u64,
}

/// Matches learned from earlier observations, bounded by [`LINK_MEMORY_MAX`].
#[derive(Debug, Default)]
pub struct LinkMemory {
    entries: HashMap<LinkKey, Remembered>,
}

impl LinkMemory {
    pub fn get(&self, key: &LinkKey) -> Option<&Remembered> {
        self.entries.get(key)
    }

    /// Record a match. Returns true if it is new or changed (and should be stored).
    pub fn learn(&mut self, key: LinkKey, remembered: Remembered) -> bool {
        let changed = self
            .entries
            .get(&key)
            .is_none_or(|r| r.username != remembered.username || r.target != remembered.target);
        self.entries.insert(key, remembered);
        if self.entries.len() > LINK_MEMORY_MAX
            && let Some(oldest) = self.entries.iter().min_by_key(|(_, r)| r.matched_ms).map(|(k, _)| k.clone())
        {
            self.entries.remove(&oldest);
        }
        changed
    }

    pub fn iter(&self) -> impl Iterator<Item = (&LinkKey, &Remembered)> {
        self.entries.iter()
    }

    fn by_session(&self, target: &str, kind: EndpointKind, username: &str) -> Option<&LinkKey> {
        self.entries
            .iter()
            .filter(|(k, r)| k.kind == kind && r.target == target && r.username == username)
            .max_by_key(|(_, r)| r.matched_ms)
            .map(|(k, _)| k)
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.entries.len()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LinkKind {
    /// A node's netcom session with this control service
    Control,
    Brew,
    Netcom,
}

impl From<EndpointKind> for LinkKind {
    fn from(kind: EndpointKind) -> Self {
        match kind {
            EndpointKind::Brew => LinkKind::Brew,
            EndpointKind::Netcom => LinkKind::Netcom,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LinkState {
    Connected,
    Disconnected,
    /// A Brew link closed because the base station was put into local site trunking
    Suspended,
    /// Refused: the two nodes run different Netcom protocol versions
    ProtocolMismatch,
    /// Never connected (to this control service: not since it was first started)
    Never,
    /// Not known: the link is remembered, but neither end reported it since this service started
    Unknown,
}

impl From<EndpointState> for LinkState {
    fn from(state: EndpointState) -> Self {
        match state {
            EndpointState::Connected => LinkState::Connected,
            EndpointState::Disconnected => LinkState::Disconnected,
            EndpointState::Suspended => LinkState::Suspended,
            EndpointState::ProtocolMismatch => LinkState::ProtocolMismatch,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Link {
    pub id: String,
    /// Initiating side
    pub from: String,
    /// Serving side
    pub to: String,
    pub kind: LinkKind,
    pub state: LinkState,
    /// Reported in data that is not live (the reporting node is offline)
    pub stale: bool,
    /// The far end comes from a remembered match, not from the current data of both ends
    pub remembered: bool,
    /// Address and username, for display
    pub detail: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ExternalRole {
    /// Something nodes connect to, e.g. a TetraPack Brew server
    Server,
    /// Something connecting to a node, e.g. an undeclared base station
    Client,
}

#[derive(Debug, Clone, Serialize)]
pub struct ExternalNode {
    pub id: String,
    pub role: ExternalRole,
    pub kind: LinkKind,
    pub label: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Topology {
    pub externals: Vec<ExternalNode>,
    pub links: Vec<Link>,
}

/// A match the topology made from the current data of both ends.
#[derive(Debug, Clone, PartialEq)]
pub struct Learned {
    pub key: LinkKey,
    pub username: String,
    pub target: NodeKey,
}

fn ip_of(address: &str) -> &str {
    address.rsplit_once(':').map_or(address, |(host, _)| host).trim_matches(['[', ']'])
}

fn kind_name(kind: EndpointKind) -> &'static str {
    match kind {
        EndpointKind::Brew => "Brew",
        EndpointKind::Netcom => "Netcom",
    }
}

struct Session<'a> {
    target: &'a NodeRecord,
    kind: EndpointKind,
    username: Option<&'a str>,
    peer: &'a str,
    consumed: bool,
}

/// Where the data of a link comes from.
#[derive(Clone, Copy)]
struct Provenance {
    /// Reported by a node whose data is not live
    stale: bool,
    /// The far end comes from a remembered match
    remembered: bool,
}

#[derive(Default)]
struct Builder {
    topology: Topology,
    externals: HashSet<String>,
}

impl Builder {
    fn external(&mut self, id: String, role: ExternalRole, kind: EndpointKind, label: String) -> String {
        if self.externals.insert(id.clone()) {
            self.topology.externals.push(ExternalNode {
                id: id.clone(),
                role,
                kind: kind.into(),
                label,
            });
        }
        id
    }

    fn link(&mut self, from: String, to: String, kind: LinkKind, state: LinkState, source: Provenance, detail: String) -> usize {
        let Provenance { stale, remembered } = source;
        self.topology.links.push(Link {
            id: format!("{from}>{to}>{kind:?}>{detail}"),
            from,
            to,
            kind,
            state,
            stale,
            remembered,
            detail,
        });
        self.topology.links.len() - 1
    }
}

fn connectivity_live(node: &NodeRecord, now_ms: u64) -> bool {
    node.freshness(AspectKind::Connectivity, now_ms) == Freshness::Live
}

fn control_link_state(node: &NodeRecord) -> LinkState {
    match node.status() {
        NodeStatus::Online { .. } => LinkState::Connected,
        NodeStatus::Stale => LinkState::Disconnected,
        NodeStatus::Unknown if node.history.last_seen_ms.is_some() => LinkState::Disconnected,
        NodeStatus::Unknown => LinkState::Never,
    }
}

/// The links of the network, and the matches made from current data on both ends.
pub fn compute(net: &Network, now_ms: u64) -> (Topology, Vec<Learned>) {
    let mut b = Builder::default();
    let mut learned = Vec::new();

    for node in net.nodes.values().filter(|n| n.origin != NodeOrigin::Retired) {
        let detail = node.active.as_ref().map_or_else(String::new, |a| a.peer.clone());
        b.link(
            node_id(&node.key),
            CONTROL_ID.to_string(),
            LinkKind::Control,
            control_link_state(node),
            Provenance {
                stale: false,
                remembered: false,
            },
            detail,
        );
    }

    let mut sessions: Vec<Session> = net
        .nodes
        .values()
        .flat_map(|target| {
            target.state.connectivity.inbound_iter().map(move |s| Session {
                target,
                kind: s.kind,
                username: s.username.as_deref(),
                peer: &s.peer,
                consumed: false,
            })
        })
        .collect();
    // Links drawn from a remembered match, so a session at the far end updates rather than duplicates them.
    let mut remembered_links: HashMap<LinkKey, usize> = HashMap::new();
    // Nodes whose outbound links are known from their own reports.
    let mut reported: HashSet<&str> = HashSet::new();

    for source in net.nodes.values() {
        let live = connectivity_live(source, now_ms);
        if source.state.meta(AspectKind::Connectivity).is_some_and(|m| m.as_of_ms.is_some()) {
            reported.insert(&source.key);
        }
        for e in source.state.connectivity.endpoints_iter().filter(|e| !e.is_requester) {
            let key = LinkKey {
                source: source.key.clone(),
                kind: e.kind,
                address: e.address.clone(),
            };
            let detail = format!(
                "{} {}{}",
                kind_name(e.kind),
                e.address,
                e.username.as_deref().map(|u| format!(" as {u}")).unwrap_or_default()
            );

            let mut candidates: Vec<usize> = sessions
                .iter()
                .enumerate()
                .filter(|(_, s)| {
                    !s.consumed
                        && s.target.key != source.key
                        && s.kind == e.kind
                        && s.username.is_some()
                        && s.username == e.username.as_deref()
                })
                .map(|(i, _)| i)
                .collect();
            if candidates.len() > 1 {
                // The same login at several servers: prefer the one at the address the endpoint names.
                let host = ip_of(&e.address);
                candidates.retain(|i| sessions[*i].target.active.as_ref().is_some_and(|a| ip_of(&a.peer) == host));
            }

            if let [i] = candidates[..] {
                sessions[i].consumed = true;
                let target = &sessions[i].target.key;
                b.link(
                    node_id(&source.key),
                    node_id(target),
                    e.kind.into(),
                    e.state.into(),
                    Provenance {
                        stale: !live,
                        remembered: false,
                    },
                    detail,
                );
                learned.push(Learned {
                    key,
                    username: e.username.clone().unwrap_or_default(),
                    target: target.clone(),
                });
            } else if let Some(r) = net.links.get(&key).filter(|r| net.nodes.contains_key(&r.target)) {
                let index = b.link(
                    node_id(&source.key),
                    node_id(&r.target),
                    e.kind.into(),
                    e.state.into(),
                    Provenance {
                        stale: !live,
                        remembered: true,
                    },
                    detail,
                );
                remembered_links.insert(key, index);
            } else {
                let id = format!("ext:server:{}:{}", kind_name(e.kind), e.address);
                let label = format!("{} {}", kind_name(e.kind), e.address);
                let ext = b.external(id, ExternalRole::Server, e.kind, label);
                b.link(
                    node_id(&source.key),
                    ext,
                    e.kind.into(),
                    e.state.into(),
                    Provenance {
                        stale: !live,
                        remembered: false,
                    },
                    detail,
                );
            }
        }
    }

    for s in sessions.iter().filter(|s| !s.consumed) {
        let live = connectivity_live(s.target, now_ms);
        let user = s.username.unwrap_or("-");
        let detail = format!("{} from {} as {user}", kind_name(s.kind), s.peer);
        let source = s
            .username
            .and_then(|u| net.links.by_session(&s.target.key, s.kind, u))
            .filter(|k| k.source != s.target.key && net.nodes.contains_key(&k.source));
        match source {
            Some(key) => match remembered_links.get(key) {
                // The far end's current view of the link is more recent than the source's stale report.
                Some(&index) => {
                    let link = &mut b.topology.links[index];
                    link.state = LinkState::Connected;
                    link.stale = !live;
                }
                None => {
                    let index = b.link(
                        node_id(&key.source),
                        node_id(&s.target.key),
                        s.kind.into(),
                        LinkState::Connected,
                        Provenance {
                            stale: !live,
                            remembered: true,
                        },
                        detail,
                    );
                    remembered_links.insert(key.clone(), index);
                }
            },
            None => {
                let who = s.username.map_or_else(|| s.peer.to_string(), str::to_string);
                let id = format!("ext:client:{}:{who}", kind_name(s.kind));
                let label = format!("{} client {who}", kind_name(s.kind));
                let ext = b.external(id, ExternalRole::Client, s.kind, label);
                b.link(
                    ext,
                    node_id(&s.target.key),
                    s.kind.into(),
                    LinkState::Connected,
                    Provenance {
                        stale: !live,
                        remembered: false,
                    },
                    detail,
                );
            }
        }
    }

    // Remembered links nobody reported since this service started, e.g. of a node that has not
    // connected since: drawn, in an unknown state.
    let mut silent: Vec<(&LinkKey, &Remembered)> = net
        .links
        .iter()
        .filter(|(k, r)| {
            !reported.contains(k.source.as_str())
                && !remembered_links.contains_key(*k)
                && net.nodes.get(&k.source).is_some_and(|n| n.origin != NodeOrigin::Retired)
                && net.nodes.contains_key(&r.target)
        })
        .collect();
    silent.sort_by(|a, b| (&a.0.source, &a.0.address).cmp(&(&b.0.source, &b.0.address)));
    for (key, r) in silent {
        let detail = format!("{} {} as {}", kind_name(key.kind), key.address, r.username);
        b.link(
            node_id(&key.source),
            node_id(&r.target),
            key.kind.into(),
            LinkState::Unknown,
            Provenance {
                stale: true,
                remembered: true,
            },
            detail,
        );
    }

    (b.topology, learned)
}

#[cfg(test)]
mod tests {
    use tetra_netcom::protocols::netcom::node::{NodeCapabilities, NodeType};
    use tetra_netcom::protocols::netcom::telemetry::{EndpointStatus, InboundSession, TelemetryEventType};

    use super::*;
    use crate::core::identity::SessionId;
    use crate::core::registry::{ActiveSession, SessionPhase};
    use crate::core::state::Snapshot;

    const NOW: u64 = 1_000_000;

    fn node(key: &str, node_type: NodeType) -> NodeRecord {
        NodeRecord::new(key.into(), key.into(), NodeOrigin::Declared, Some(node_type))
    }

    /// Bring a node online with live connectivity data.
    fn online(n: &mut NodeRecord, peer_ip: &str, outbound: Vec<EndpointStatus>, inbound: Vec<InboundSession>) {
        let session = SessionId::new();
        let (link, _rx) = crate::core::link::link();
        n.active = Some(ActiveSession {
            id: session,
            peer: format!("{peer_ip}:40000"),
            connected_ms: NOW,
            link,
            phase: SessionPhase::Live,
            subscribed: [TelemetryEventType::Connectivity].into_iter().collect(),
            close: Default::default(),
        });
        n.seen_this_run = true;
        let caps = NodeCapabilities {
            node_type: n.declared_type.unwrap(),
            version: "1".into(),
            boot_id: 1,
            allowed_requests: vec![],
            allowed_telemetry: vec![],
        };
        n.state.apply_snapshot(&Snapshot::Capabilities(caps), session, NOW);
        n.state.apply_snapshot(
            &Snapshot::Connectivity {
                brew: None,
                netcom: outbound,
                inbound,
            },
            session,
            NOW,
        );
    }

    fn endpoint(kind: EndpointKind, address: &str, username: &str, state: EndpointState) -> EndpointStatus {
        EndpointStatus {
            kind,
            address: address.into(),
            username: Some(username.into()),
            tls: false,
            usage: vec![],
            authorizations: vec![],
            state,
            since_unix_ms: 0,
            is_requester: false,
        }
    }

    fn session(kind: EndpointKind, username: &str, peer: &str) -> InboundSession {
        InboundSession {
            kind,
            username: Some(username.into()),
            peer: peer.into(),
            since_unix_ms: 0,
        }
    }

    fn network(nodes: Vec<NodeRecord>) -> Network {
        Network {
            seq: 0,
            nodes: nodes.into_iter().map(|n| (n.key.clone(), n)).collect(),
            links: LinkMemory::default(),
        }
    }

    fn links(t: &Topology) -> Vec<(String, String, LinkState, bool)> {
        let mut v: Vec<_> = t
            .links
            .iter()
            .filter(|l| l.kind != LinkKind::Control)
            .map(|l| (l.from.clone(), l.to.clone(), l.state, l.remembered))
            .collect();
        v.sort_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));
        v
    }

    use EndpointKind::{Brew, Netcom};
    use EndpointState::{Connected, Disconnected};

    #[test]
    fn ends_are_matched_by_kind_and_username() {
        let mut bs = node("bs1", NodeType::BaseStation);
        let mut core = node("core", NodeType::NetworkCore);
        let mut sub = node("sub", NodeType::SubscriberService);
        // The base station logs in as 1000001 at both servers; the kind tells them apart.
        online(
            &mut bs,
            "10.0.0.1",
            vec![
                endpoint(Brew, "core.lan:443", "1000001", Connected),
                endpoint(Netcom, "auc.lan:9003", "1000001", Connected),
                endpoint(Brew, "tetrapack.example:443", "1000001", Connected),
            ],
            vec![],
        );
        online(&mut core, "10.0.0.2", vec![], vec![session(Brew, "1000001", "10.0.0.1:5000")]);
        online(&mut sub, "10.0.0.3", vec![], vec![session(Netcom, "1000001", "10.0.0.1:5001")]);
        let (t, learned) = compute(&network(vec![bs, core, sub]), NOW);

        assert_eq!(
            links(&t),
            vec![
                (
                    "node:bs1".into(),
                    "ext:server:Brew:tetrapack.example:443".into(),
                    LinkState::Connected,
                    false
                ),
                ("node:bs1".into(), "node:core".into(), LinkState::Connected, false),
                ("node:bs1".into(), "node:sub".into(), LinkState::Connected, false),
            ]
        );
        assert_eq!(t.externals.len(), 1);
        assert_eq!(learned.len(), 2);
        assert_eq!(t.links.iter().filter(|l| l.kind == LinkKind::Control).count(), 3);
    }

    #[test]
    fn ambiguous_logins_are_resolved_by_address_or_left_unmatched() {
        let mut bs = node("bs1", NodeType::BaseStation);
        let mut core_a = node("core_a", NodeType::NetworkCore);
        let mut core_b = node("core_b", NodeType::NetworkCore);
        online(&mut bs, "10.0.0.1", vec![endpoint(Brew, "10.0.0.20:443", "u", Connected)], vec![]);
        online(&mut core_a, "10.0.0.10", vec![], vec![session(Brew, "u", "10.0.0.1:5000")]);
        online(&mut core_b, "10.0.0.20", vec![], vec![session(Brew, "u", "10.0.0.1:5001")]);
        let (t, _) = compute(&network(vec![bs, core_a, core_b]), NOW);
        let l = links(&t);
        assert!(l.contains(&("node:bs1".into(), "node:core_b".into(), LinkState::Connected, false)));
        // The other session is from an unknown client as far as the data shows.
        assert!(l.contains(&("ext:client:Brew:u".into(), "node:core_a".into(), LinkState::Connected, false)));
    }

    #[test]
    fn remembered_matches_keep_links_that_are_down() {
        let mut bs = node("bs1", NodeType::BaseStation);
        let mut core = node("core", NodeType::NetworkCore);
        online(&mut bs, "10.0.0.1", vec![endpoint(Brew, "core.lan:443", "u", Disconnected)], vec![]);
        online(&mut core, "10.0.0.2", vec![], vec![]);
        let mut net = network(vec![bs, core]);

        let (t, _) = compute(&net, NOW);
        assert!(links(&t)[0].1.starts_with("ext:server"), "never matched: external");

        net.links.learn(
            LinkKey {
                source: "bs1".into(),
                kind: Brew,
                address: "core.lan:443".into(),
            },
            Remembered {
                username: "u".into(),
                target: "core".into(),
                matched_ms: NOW,
            },
        );
        let (t, _) = compute(&net, NOW);
        assert_eq!(
            links(&t),
            vec![("node:bs1".into(), "node:core".into(), LinkState::Disconnected, true)]
        );
    }

    #[test]
    fn remembered_matches_identify_sources_that_are_offline() {
        let bs = node("bs1", NodeType::BaseStation);
        let mut core = node("core", NodeType::NetworkCore);
        online(&mut core, "10.0.0.2", vec![], vec![session(Brew, "u", "10.0.0.1:5000")]);
        let mut net = network(vec![bs, core]);
        net.links.learn(
            LinkKey {
                source: "bs1".into(),
                kind: Brew,
                address: "core.lan:443".into(),
            },
            Remembered {
                username: "u".into(),
                target: "core".into(),
                matched_ms: NOW,
            },
        );
        let (t, _) = compute(&net, NOW);
        assert_eq!(links(&t), vec![("node:bs1".into(), "node:core".into(), LinkState::Connected, true)]);

        // Without the session at the core either, the link is still drawn, in an unknown state.
        let mut quiet = net.nodes.remove("core").unwrap();
        quiet.state.connectivity.replace(None, &[], &[]);
        net.nodes.insert("core".into(), quiet);
        let (t2, _) = compute(&net, NOW);
        assert_eq!(links(&t2), vec![("node:bs1".into(), "node:core".into(), LinkState::Unknown, true)]);
        let control = t
            .links
            .iter()
            .find(|l| l.from == "node:bs1" && l.kind == LinkKind::Control)
            .unwrap();
        assert_eq!(control.state, LinkState::Never);
    }

    #[test]
    fn memory_is_bounded_and_reports_changes() {
        let mut memory = LinkMemory::default();
        let key = |i: usize| LinkKey {
            source: format!("bs{i}"),
            kind: Brew,
            address: "a:1".into(),
        };
        let r = |t: &str, ms| Remembered {
            username: "u".into(),
            target: t.into(),
            matched_ms: ms,
        };
        assert!(memory.learn(key(0), r("core", 1)));
        assert!(!memory.learn(key(0), r("core", 2)), "same match");
        assert!(memory.learn(key(0), r("other", 3)));
        for i in 1..=LINK_MEMORY_MAX {
            memory.learn(key(i), r("core", 10 + i as u64));
        }
        assert_eq!(memory.len(), LINK_MEMORY_MAX);
        assert!(memory.get(&key(0)).is_none(), "the oldest was forgotten");
    }
}

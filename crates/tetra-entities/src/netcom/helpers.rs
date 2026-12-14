//! Starting the netcom broker of a stack ([`start_netcom`]), and the node profile a base station
//! advertises ([`bs_node_profile`]).

use std::collections::HashMap;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use crate::netcom::entity::NetcomEntityLink;
use crate::netcom::{
    CustomRoutes, NetcomTransportSpec,
    entity::NetcomEntityLinkCollection,
    start_control_manager,
    telemetry::{telemetry_channel, unix_time_ms},
};
use crossbeam_channel::unbounded;
use tetra_config::bluestation_bs::{CfgBrew, SharedConfig, SharedProvisioningVersion};
use tetra_core::SharedTdmaTime;
use tetra_core::tetra_entities::TetraEntity;
pub use tetra_netcom::client::NetcomShutdown;
pub use tetra_netcom::client::config::build_control_ws_config;
use tetra_netcom::protocols::netcom::node::{NodeProfile, NodeType};
use tetra_netcom::protocols::netcom::request::NetcomRequestType;
use tetra_netcom::protocols::netcom::telemetry::{EndpointKind, EndpointState, EndpointStatus, TelemetryEventType};
use tetra_netcom::transports::websocket::WebSocketTransport;

/// Build per-entity command/response links plus the shared telemetry channel.
///
/// Creates entries for Phy, Lmac, Umac, Llc, Mle, Mm, Cmce, Sndcp, Brew. Entities
/// that don't take an endpoint simply have their `NetcomEntityLink` dropped
/// after `build_bs_stack` finishes; the unused `cmd_senders` / `resp_receivers`
/// entries stay in the manager but are harmless.
pub fn build_all_links() -> NetcomEntityLinkCollection {
    let (tele_sink, tele_source) = telemetry_channel();
    let registry = tele_source.registry();

    let mut endpoints = HashMap::new();
    let mut cmd_senders = HashMap::new();
    let mut cmd_resp_receivers = HashMap::new();
    let mut query_receivers = HashMap::new();
    let mut query_resp_senders = HashMap::new();
    let mut remote_telemetry_senders = HashMap::new();

    let entities = [
        TetraEntity::Phy,
        TetraEntity::Lmac,
        TetraEntity::Umac,
        TetraEntity::Llc,
        TetraEntity::Mle,
        TetraEntity::Mm,
        TetraEntity::Cmce,
        TetraEntity::Sndcp,
        TetraEntity::Brew,
    ];
    for e in entities {
        let (cmd_tx, cmd_rx) = unbounded();
        let (cmd_resp_tx, cmd_resp_rx) = unbounded();
        let (query_tx, query_rx) = unbounded();
        let (query_resp_tx, query_resp_rx) = unbounded();
        let (remote_telemetry_tx, remote_telemetry_rx) = unbounded();

        let endpoint = NetcomEntityLink::new(
            cmd_rx,
            cmd_resp_tx,
            query_tx,
            query_resp_rx,
            tele_sink.sender().clone(),
            Arc::clone(&registry),
            remote_telemetry_rx,
        );
        endpoints.insert(e, endpoint);
        cmd_senders.insert(e, cmd_tx);
        cmd_resp_receivers.insert(e, cmd_resp_rx);
        query_receivers.insert(e, query_rx);
        query_resp_senders.insert(e, query_resp_tx);
        remote_telemetry_senders.insert(e, remote_telemetry_tx);
    }

    NetcomEntityLinkCollection {
        endpoints,
        cmd_senders,
        cmd_resp_receivers,
        query_receivers,
        query_resp_senders,
        telemetry_source: tele_source,
        remote_telemetry_senders,
        dl_time: SharedTdmaTime::default(),
        provisioning_version: SharedProvisioningVersion::default(),
    }
}

/// Time given to the netcom broker to connect to its endpoints before the stack starts, so that
/// entities find their services available from the first tick
pub const NETCOM_STARTUP_GRACE: Duration = Duration::from_secs(1);

/// Netcom links for the entities of a stack, as returned by [`start_netcom`]
#[derive(Default)]
pub struct StackNetcomLinks {
    entities: HashMap<TetraEntity, NetcomEntityLink>,
    /// Mirror of the stack's downlink time, read by the netcom broker
    pub dl_time: Option<SharedTdmaTime>,
    /// Mirror of the applied subscriber provisioning version, read by the netcom broker
    pub provisioning_version: Option<SharedProvisioningVersion>,
    /// Close at shutdown, so that the endpoints see the connections closed rather than dropped
    pub shutdown: NetcomShutdown,
}

impl StackNetcomLinks {
    /// Take the link of an entity, if netcom is enabled and the entity was requested
    pub fn take(&mut self, entity: TetraEntity) -> Option<NetcomEntityLink> {
        self.entities.remove(&entity)
    }
}

/// Start the netcom broker and its transport workers, if any endpoint is configured, and wait
/// [`NETCOM_STARTUP_GRACE`] for them to connect. Only the given entities are attached to the
/// broker; it never offers commands or queries to the others. The node advertises the
/// [`bs_node_profile`] of these entities.
///
/// `custom` routes each custom request kind of a modified stack to the entity that answers it,
/// which must be one of `entities`; pass an empty [`CustomRoutes`] if there are none. With any
/// route, the node advertises custom requests.
pub fn start_netcom(cfg: &SharedConfig, entities: &[TetraEntity], custom: CustomRoutes) -> StackNetcomLinks {
    start_netcom_with_profile(cfg, entities, bs_node_profile(entities), custom)
}

/// As [`start_netcom`], advertising the given profile instead. Requests outside the profile are
/// rejected before they reach an entity, so a stack can withhold requests an attached entity
/// would otherwise handle. The profile must not offer requests of entities that are not attached.
pub fn start_netcom_with_profile(
    cfg: &SharedConfig,
    entities: &[TetraEntity],
    mut profile: NodeProfile,
    custom: CustomRoutes,
) -> StackNetcomLinks {
    if cfg.config().netcom.is_empty() {
        return StackNetcomLinks::default();
    }
    let mut links = build_all_links();
    let mut stack_links = StackNetcomLinks {
        entities: HashMap::new(),
        dl_time: Some(links.dl_time.clone()),
        provisioning_version: Some(links.provisioning_version.clone()),
        shutdown: NetcomShutdown::default(),
    };
    for entity in entities {
        if let Some(link) = links.endpoints.remove(entity) {
            stack_links.entities.insert(*entity, link);
        }
    }

    // Drop unused endpoints and their senders/receivers.
    // This ensures the broker only gets channels that are actually live
    for entity in links.endpoints.drain().map(|(entity, _)| entity) {
        links.cmd_senders.remove(&entity);
        links.cmd_resp_receivers.remove(&entity);
        links.query_receivers.remove(&entity);
        links.query_resp_senders.remove(&entity);
        links.remote_telemetry_senders.remove(&entity);
    }

    if !custom.is_empty() && !profile.supports(NetcomRequestType::CustomRequest) {
        profile.supported_requests.push(NetcomRequestType::CustomRequest);
    }
    start_control_thread(cfg.clone(), links, profile, custom, &stack_links.shutdown);
    thread::sleep(NETCOM_STARTUP_GRACE);
    stack_links
}

/// Build and start the Control thread(s) and its transports, based on the config, advertising
/// `profile` to the endpoints and routing custom requests by `custom`.
///
/// One [`WebSocketTransport`] is created per `[[netcom]]` entry in the
/// configuration, each paired with its username, authorization and usage set.
pub fn start_control_thread(
    cfg: SharedConfig,
    links: NetcomEntityLinkCollection,
    profile: NodeProfile,
    custom: CustomRoutes,
    shutdown: &NetcomShutdown,
) -> thread::JoinHandle<()> {
    let addresses: Vec<String> = cfg.config().netcom.iter().map(|n| format!("{}:{}", n.host, n.port)).collect();
    tracing::info!("netcom: connecting to {}", addresses.join(", "));
    let transports: Vec<NetcomTransportSpec<WebSocketTransport>> = cfg
        .config()
        .netcom
        .iter()
        .map(|ccfg| NetcomTransportSpec {
            username: ccfg.username(),
            tls: ccfg.use_tls,
            transport: WebSocketTransport::new(build_control_ws_config(ccfg)),
            authorizations: ccfg.authorizations.clone(),
            usage: ccfg.usage.clone(),
        })
        .collect();
    let brew = cfg
        .config()
        .brew
        .as_ref()
        .map(|b| brew_endpoint_status(b, EndpointState::Disconnected));

    start_control_manager(links, transports, profile, custom, brew, shutdown)
}

/// Requests and telemetry a base station supports, given the entities attached to the broker.
/// The broker itself answers the capability, subscription and connectivity requests and
/// produces `SystemState` and `Connectivity`; the rest need the entity that handles them. Any
/// attached entity may emit custom telemetry, so it is always offered.
pub fn bs_node_profile(attached: &[TetraEntity]) -> NodeProfile {
    let mut supported_requests = vec![
        NetcomRequestType::GetCapabilities,
        NetcomRequestType::TelemetrySubscribe,
        NetcomRequestType::TelemetryUnsubscribe,
        NetcomRequestType::TelemetryUnsubscribeAll,
        NetcomRequestType::GetConnectivity,
    ];
    let mut supported_telemetry = vec![
        TelemetryEventType::SystemState,
        TelemetryEventType::Connectivity,
        TelemetryEventType::Custom,
    ];
    if attached.contains(&TetraEntity::Cmce) {
        supported_requests.extend([NetcomRequestType::SendSds, NetcomRequestType::GetCallStates]);
        supported_telemetry.push(TelemetryEventType::CallState);
    }
    if attached.contains(&TetraEntity::Mm) {
        supported_requests.push(NetcomRequestType::GetMsStates);
        supported_telemetry.push(TelemetryEventType::MsState);
    }
    if attached.contains(&TetraEntity::Brew) {
        supported_requests.push(NetcomRequestType::ControlLst);
    }
    NodeProfile {
        node_type: NodeType::BaseStation,
        supported_requests,
        supported_telemetry,
    }
}

/// Connectivity report of the Brew link in the given state.
pub fn brew_endpoint_status(cfg: &CfgBrew, state: EndpointState) -> EndpointStatus {
    EndpointStatus {
        kind: EndpointKind::Brew,
        address: format!("{}:{}", cfg.host, cfg.port),
        username: cfg.username.clone(),
        tls: cfg.tls,
        usage: Vec::new(),
        authorizations: Vec::new(),
        state,
        since_unix_ms: unix_time_ms(),
        is_requester: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_profile_only_offers_what_attached_entities_handle() {
        let brew_only = bs_node_profile(&[TetraEntity::Brew]);
        assert!(brew_only.supports(NetcomRequestType::ControlLst));
        assert!(brew_only.supports(NetcomRequestType::GetConnectivity));
        assert!(!brew_only.supports(NetcomRequestType::SendSds));
        assert!(!brew_only.supports(NetcomRequestType::GetMsStates));
        assert!(!brew_only.supports_telemetry(TelemetryEventType::CallState));

        let bs = bs_node_profile(&[TetraEntity::Mm, TetraEntity::Cmce]);
        assert!(bs.supports(NetcomRequestType::SendSds));
        assert!(bs.supports(NetcomRequestType::GetMsStates));
        assert!(!bs.supports(NetcomRequestType::ControlLst), "no Brew link");
        assert!(bs.supports_telemetry(TelemetryEventType::MsState));
    }
}

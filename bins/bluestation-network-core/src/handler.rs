//! Per-connection behaviour: attach the authenticated base station to the switch, feed it
//! every message, and send out what the switch queued for this connection.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use tetra_netcom::client::format_duration;
use tetra_netcom::ws_server::SessionEnd;

use crossbeam_channel::Receiver;
use tetra_netcom::brew_server::BrewFrame;
use tetra_netcom::client::inbound::InboundSessions;
use tetra_netcom::protocols::netcom::telemetry::EndpointKind;
use tetra_netcom::ws_server::ConnectionHandler;
use tracing::{error, info, warn};

use crate::config::ClientProfile;
use crate::core::ConnId;
use crate::switch::{SharedSwitch, lock};

pub struct BrewHandler {
    switch: SharedSwitch,
    profiles: Arc<HashMap<String, Arc<ClientProfile>>>,
    peer: String,
    port: Option<(ConnId, Receiver<Vec<u8>>)>,
    /// Who the base station is in log lines: its label, and its username if that differs
    who: String,
    connected_at: Option<Instant>,
    /// Where this connection is reported to the core's netcom endpoints
    inbound: InboundSessions,
}

impl BrewHandler {
    pub fn new(switch: SharedSwitch, profiles: Arc<HashMap<String, Arc<ClientProfile>>>, peer: String, inbound: InboundSessions) -> Self {
        Self {
            switch,
            profiles,
            peer,
            port: None,
            who: String::new(),
            connected_at: None,
            inbound,
        }
    }
}

impl ConnectionHandler<BrewFrame> for BrewHandler {
    /// The Brew server always authenticates its peers.
    fn on_connected(&mut self, _peer: &str, identity: Option<&str>) {
        let identity = identity.unwrap_or_default();
        match self.profiles.get(identity) {
            Some(profile) => {
                self.who = if profile.name == profile.username {
                    profile.name.clone()
                } else {
                    format!("{} ({})", profile.name, profile.username)
                };
                info!("[{}] base station {} connected", self.peer, self.who);
                self.connected_at = Some(Instant::now());
                self.port = Some(lock(&self.switch).connect(profile.clone()));
                self.inbound.connected(EndpointKind::Brew, Some(identity), &self.peer);
            }
            None => error!("[{}] authenticated as '{}' without a client profile", self.peer, identity),
        }
    }

    fn on_message(&mut self, msg: BrewFrame, _out: &mut Vec<BrewFrame>) {
        if let Some((conn, _)) = &self.port {
            lock(&self.switch).handle(*conn, &msg.0, Instant::now());
        }
    }

    fn poll(&mut self, out: &mut Vec<BrewFrame>) {
        if let Some((_, rx)) = &self.port {
            out.extend(rx.try_iter().map(BrewFrame));
        }
    }

    fn on_disconnected(&mut self, end: &SessionEnd) {
        if let Some((conn, _)) = self.port.take() {
            lock(&self.switch).disconnect(conn);
            self.inbound.disconnected(&self.peer);
            let up = self.connected_at.take().map_or("?".to_string(), |at| format_duration(at.elapsed()));
            if end.is_failure() {
                warn!("[{}] base station {} disconnected after {up}: {end}", self.peer, self.who);
            } else {
                info!("[{}] base station {} disconnected after {up}: {end}", self.peer, self.who);
            }
        }
    }
}

//! bluestation-network-core — a TETRA switching core for BlueStation base stations.
//!
//! Base stations connect with their regular `[brew]` client. The core keeps track of where
//! every subscriber is registered and which groups it is affiliated to, and routes between
//! the connected base stations:
//! - group calls: a transmission is sent to every other base station with members affiliated
//!   to the group (first talker holds the floor, late entry on affiliation),
//! - individual calls: call control, voice and DTMF are relayed between the calling and the
//!   called base station,
//! - SDS: forwarded to the base station of the destination ISSI with the delivery report
//!   relayed back, or fanned out to the members of a group.
//!
//! Base stations authenticate with HTTP Basic Auth (`[brew] use_digest_auth = false`), checked
//! against the Argon2 password hashes in the authorized clients file, which also limits what each
//! one may do (`authorizations`). Digest Auth is not supported.
//! Non-interactive: all output goes to the tracing subscriber.
//!
//! The core can itself connect to netcom endpoints listed in `[[netcom]]` sections of its
//! config or its `remote_servers_file`, such as a control service collecting telemetry. There it answers
//! `GetCapabilities` and offers `SystemState` telemetry.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use clap::Parser;
use tetra_netcom::brew_server::{self, BrewServerCfg};
use tetra_netcom::client::inbound::InboundSessions;
use tetra_netcom::client::runtime::NetcomClient;
use tetra_netcom::load_server_tls;
use tetra_netcom::protocols::netcom::custom::CustomHandlers;
use tetra_netcom::protocols::netcom::node::NodeType;
use tetra_netcom::shutdown::NetcomShutdown;
use tracing::{error, info};

mod config;
mod core;
mod handler;
mod switch;

use config::{CoreConfig, into_profiles, load_clients};
use handler::BrewHandler;
use switch::Switch;

const TICK_INTERVAL: Duration = Duration::from_millis(100);

#[derive(Parser)]
#[command(
    name = "bluestation-network-core",
    about = "TETRA network core: call and SDS routing between base stations"
)]
struct Args {
    /// Path to the TOML configuration file.
    config: String,

    /// Override the configured authorized clients file (relative to the working directory).
    #[arg(short = 'b', long)]
    clients: Option<String>,
}

fn exit_on_error<T, E: std::fmt::Display>(result: Result<T, E>) -> T {
    result.unwrap_or_else(|e| {
        error!("{}", e);
        std::process::exit(1);
    })
}

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let args = Args::parse();
    let cfg = exit_on_error(CoreConfig::load(&args.config));

    let clients_path = args.clients.as_deref().unwrap_or(&cfg.authorized_clients_file);
    let clients = exit_on_error(load_clients(clients_path));
    if clients.clients.is_empty() {
        error!("Authorized clients file '{}' contains no clients", clients_path);
        std::process::exit(1);
    }
    let auth = Arc::new(clients.credentials());
    let profiles = Arc::new(into_profiles(clients));
    info!("Loaded {} client(s) from {}", profiles.len(), clients_path);

    // Kept alive for as long as the server runs.
    // A modified core registers the handlers of its custom request kinds here.
    let netcom = NetcomClient::start_service(&cfg.netcom, NodeType::NetworkCore, CustomHandlers::new());
    let inbound = netcom.as_ref().map_or_else(InboundSessions::disabled, NetcomClient::inbound);

    // On Ctrl-C or SIGTERM, close the sessions of the connected peers and then the netcom
    // connections before exiting, so that every peer sees its connection closed, not dropped.
    let sessions = NetcomShutdown::default();
    let closing_sessions = sessions.clone();
    let netcom_shutdown = netcom.as_ref().map(NetcomClient::shutdown);
    ctrlc::set_handler(move || {
        info!("shutting down");
        closing_sessions.close();
        if let Some(shutdown) = &netcom_shutdown {
            shutdown.close();
        }
        std::process::exit(0);
    })
    .expect("failed to set Ctrl-C handler");

    let switch = Arc::new(Mutex::new(Switch::new(core::Core::new(cfg.timers.into()))));
    switch::spawn_ticker(switch.clone(), TICK_INTERVAL);

    let tls = load_server_tls(cfg.cert.as_deref(), cfg.key.as_deref());
    let server_cfg = BrewServerCfg {
        listen: cfg.listen,
        tls,
        auth,
        idle_timeout: Duration::from_secs(cfg.timers.idle_timeout_secs),
    };
    brew_server::run_with_shutdown(server_cfg, sessions, move |peer| {
        BrewHandler::new(switch.clone(), profiles.clone(), peer.to_string(), inbound.clone())
    });
}

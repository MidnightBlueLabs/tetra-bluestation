//! bluestation-subscriber-service — answers subscriber service queries from
//! one or more base stations.
//!
//! Listens for incoming WebSocket connections from BlueStation base stations
//! and serves MS authentication (`AuthAuthorizeMs`, `AuthVerifyMsResponse`) and
//! the list of enabled subscribers (`GetSubscribers`) out of a subscriber database,
//! the group store (`GetGroupStore`) out of a group
//! database, and the CCKs (`GetCcks`) out of a key database, all read from
//! small TOML files. Peers authenticate against the authorized clients file, and
//! queries requiring an authorization not listed for the peer there are refused.
//! The main config references the subscriber, group and key databases. All relative
//! file paths resolve from its directory, including TLS, clients and remote servers files.
//! Non-interactive: all output goes to the tracing subscriber.
//!
//! The base station must list this endpoint in a `[[netcom]]` section with the
//! matching `usage` (`MsAuthQuery`, `GroupStoreQuery`, `CckQuery`, `SubscriberStoreQuery`), otherwise its netcom
//! broker will never pick this connection to answer a query.
//!
//! The service can itself connect to netcom endpoints listed in `[[netcom]]`
//! sections of its config or its `remote_servers_file`, such as a control
//! service collecting telemetry.
//! There it answers `GetCapabilities` and offers `SystemState` telemetry.
//!
//! Group database example:
//! ```toml
//! [[group]]
//! gssi = 870000
//! label = "Ops"
//! aie_alg = "Tea2"   # optional
//! ```

use std::sync::Arc;

use clap::Parser;
use tetra_netcom::auth::load_server_tls;
use tetra_netcom::client::inbound::InboundSessions;
use tetra_netcom::client::runtime::NetcomClient;
use tetra_netcom::protocols::netcom::NetcomAuthorization;
use tetra_netcom::protocols::netcom::custom::CustomHandlers;
use tetra_netcom::protocols::netcom::node::NodeType;
use tetra_netcom::shutdown::NetcomShutdown;
use tetra_netcom::ws_server::{self, ServerCfg};
use tracing::{error, info, warn};

mod config;
mod handler;
mod register;

use config::{AuthConfig, ClientsFile, Database, GroupDatabase, KeyDatabase};
use handler::{AuthHandler, ClientGrant, Grants};
use register::Register;

#[derive(Parser)]
#[command(name = "bluestation-subscriber-service", about = "TETRA Subscriber service")]
struct Args {
    /// Path to the TOML configuration file.
    config: String,
}

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let args = Args::parse();

    let cfg = AuthConfig::load(&args.config).unwrap_or_else(|e| {
        error!("{}", e);
        std::process::exit(1);
    });

    let db = Database::load(&cfg.database).unwrap_or_else(|e| {
        error!("{}", e);
        std::process::exit(1);
    });

    let groups = GroupDatabase::load(&cfg.groups).unwrap_or_else(|e| {
        error!("{}", e);
        std::process::exit(1);
    });

    let keys = KeyDatabase::load(&cfg.keys).unwrap_or_else(|e| {
        error!("{}", e);
        std::process::exit(1);
    });

    // A modified service registers the handlers of its custom request kinds here. Both the
    // base stations connecting to it and its own netcom endpoints may then use them.
    let custom = CustomHandlers::new();
    let register = Arc::new(
        Register::new(
            db,
            groups.into_records(),
            keys.into_records(),
            cfg.allow_unknown,
            cfg.never_send_keys,
        )
        .with_custom_handlers(custom.clone()),
    );
    info!("Loaded {} subscriber record(s) from {}", register.len(), cfg.database);
    info!("Loaded {} group(s) from {}", register.num_groups(), cfg.groups);
    info!("Loaded {} CCK(s) from {}", register.num_ccks(), cfg.keys);

    let tls = load_server_tls(cfg.cert.as_deref(), cfg.key.as_deref());
    let (auth, grants) = match &cfg.authorized_clients_file {
        Some(path) => {
            let clients = ClientsFile::load(path).unwrap_or_else(|e| {
                error!("{}", e);
                std::process::exit(1);
            });
            info!("Loaded {} client(s) from {}", clients.clients.len(), path);
            let auth = Arc::new(clients.credentials());
            let grants = clients
                .clients
                .into_iter()
                .map(|c| {
                    let grant = ClientGrant {
                        node_type: c.node_type,
                        authorizations: c.authorizations.into_iter().collect(),
                    };
                    (c.username, grant)
                })
                .collect();
            (Some(auth), Grants::PerClient(grants))
        }
        None => {
            warn!("allow_anonymous is set: any peer may connect without credentials and query everything");
            let everything = [
                NetcomAuthorization::MsAuthQuery,
                NetcomAuthorization::GroupStoreQuery,
                NetcomAuthorization::CckQuery,
                NetcomAuthorization::SubscriberStoreQuery,
            ];
            (None, Grants::Anonymous(everything.into()))
        }
    };
    let grants = Arc::new(grants);

    // Kept alive for as long as the server runs.
    let netcom = NetcomClient::start_service(&cfg.netcom, NodeType::SubscriberService, custom);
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

    let server_cfg = ServerCfg {
        listen: cfg.listen,
        tls,
        auth,
        idle_timeout: ws_server::DEFAULT_IDLE_TIMEOUT,
    };
    ws_server::run_with_shutdown(server_cfg, sessions, move |peer| {
        AuthHandler::new(register.clone(), grants.clone(), peer.to_string(), inbound.clone())
    });
}

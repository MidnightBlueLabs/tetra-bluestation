//! bluestation-subscriber-service — the authentication centre and subscriber provisioning of
//! one or more base stations.
//!
//! Listens for incoming WebSocket connections from BlueStation base stations and serves MS
//! authentication (`AuthAuthorizeMs`, `AuthVerifyMsResponse`), the subscriber provisioning
//! (`GetSubscriberProvisioning`, with changes pushed as `SubscriberProvisioning` telemetry)
//! and the CCKs (`GetCcks`), all from an SQLite database that it creates when missing. Control
//! services edit the provisioning (`EditSubscriberProvisioning`) and generate CCKs
//! (`GenerateCck`), over the base stations' connections or the service's own netcom
//! endpoints. Peers authenticate against the authorized clients file, and requests requiring
//! an authorization not listed for the peer there are refused. All relative file paths
//! resolve from the main config's directory. Non-interactive: all output goes to the tracing
//! subscriber.
//!
//! The base station must list this endpoint in a `[[netcom]]` section with
//! `usage = ["SubscriberService"]`, otherwise it never uses this service.
//!
//! The service can itself connect to netcom endpoints listed in `[[netcom]]`
//! sections of its config or its `remote_servers_file`, such as a control
//! service collecting telemetry and managing the provisioning.

use std::sync::Arc;

use clap::Parser;
use tetra_netcom::auth::load_server_tls;
use tetra_netcom::client::inbound::InboundSessions;
use tetra_netcom::client::runtime::{NetcomClient, RequestHandler};
use tetra_netcom::protocols::netcom::NetcomAuthorization;
use tetra_netcom::protocols::netcom::custom::CustomHandlers;
use tetra_netcom::protocols::netcom::node::NodeType;
use tetra_netcom::shutdown::NetcomShutdown;
use tetra_netcom::ws_server::{self, ServerCfg};
use tracing::{error, info, warn};

mod config;
mod db;
mod handler;
mod provisioning;
mod register;

use config::{AuthConfig, ClientsFile};
use handler::{AuthHandler, ClientGrant, Grants};
use provisioning::Provisioning;
use register::{NetcomRequests, Register};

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

    let provisioning = Provisioning::open(&cfg.database, &cfg.bootstrap, &cfg.aie_enabled_algs).unwrap_or_else(|e| {
        error!("{}: {}", cfg.database, e);
        std::process::exit(1);
    });
    info!("{}: {}", cfg.database, provisioning.summary());
    match cfg.aie_enabled_algs.as_slice() {
        [] => info!("encryption disabled: talkgroups can't require air interface or end-to-end encryption"),
        algs => info!("talkgroups may require {:?}", algs),
    }
    let provisioning = Arc::new(provisioning);

    // A modified service registers the handlers of its custom request kinds here. Both the
    // base stations connecting to it and its own netcom endpoints may then use them.
    let custom = CustomHandlers::new();
    let register = Arc::new(Register::new(provisioning.clone(), cfg.never_send_keys).with_custom_handlers(custom.clone()));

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
                NetcomAuthorization::SubscriberProvisioningQuery,
                NetcomAuthorization::SubscriberProvisioningManage,
                NetcomAuthorization::CckQuery,
            ];
            (None, Grants::Anonymous(everything.into()))
        }
    };
    let grants = Arc::new(grants);

    // Kept alive for as long as the server runs.
    let handlers: Vec<Arc<dyn RequestHandler>> = vec![Arc::new(custom), Arc::new(NetcomRequests(register.clone()))];
    let netcom = NetcomClient::start_service(&cfg.netcom, NodeType::SubscriberService, handlers);
    let inbound = netcom.as_ref().map_or_else(InboundSessions::disabled, NetcomClient::inbound);
    if let Some(netcom) = &netcom {
        provisioning.set_netcom(netcom.telemetry());
    }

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

//! bluestation-control — control service for a BlueStation network.
//!
//! Base stations, subscriber services and network cores connect to it over netcom and feed it
//! telemetry. The core keeps the state of every node and logs history to SQLite; the web
//! dashboard reads that state and issues commands.

// Parts of the core API exist for the web dashboard only.
#![cfg_attr(not(feature = "web"), allow(dead_code, unused_mut))]

use std::sync::Arc;

use clap::Parser;
use tetra_netcom::auth::load_server_tls;
use tetra_netcom::shutdown::NetcomShutdown;
use tetra_netcom::ws_server::{self, ServerCfg};
use tracing::{error, info, warn};

mod config;
mod core;
mod frontends;

use config::{ClientsFile, ControlConfig, load_clients};
use core::session::NodeSession;
use core::store::SqliteStore;
use core::{ACTION_TIMEOUT, ControlCore, CoreSettings, DeclaredNode};
use frontends::{Frontend, Shutdown};

#[derive(Parser)]
#[command(name = "bluestation-control", about = "TETRA control service")]
struct Args {
    /// Path to the TOML configuration file
    #[arg(required_unless_present = "list_themes")]
    config: Option<String>,

    /// List the dashboard themes, built in and in the configuration's [web] themes_dir, and exit
    #[arg(long)]
    list_themes: bool,
}

fn fail(msg: impl std::fmt::Display) -> ! {
    error!("{msg}");
    std::process::exit(1);
}

#[cfg(feature = "web")]
fn list_themes(cfg: Option<&ControlConfig>) {
    use frontends::web::theme;
    let web = cfg.and_then(|cfg| cfg.web.as_ref());
    let selected = web.map(|web| web.theme.as_str());
    let themes_dir = web.and_then(|web| web.themes_dir.as_deref()).map(std::path::Path::new);
    for (name, loaded) in theme::list(themes_dir).unwrap_or_else(|e| fail(e)) {
        let mark = if Some(name.as_str()) == selected { "*" } else { " " };
        match loaded {
            Ok(t) => {
                let m = &t.manifest;
                let overrides = if t.overrides_builtin { ", overrides built-in" } else { "" };
                let by = if m.author.is_empty() {
                    String::new()
                } else {
                    format!(" by {}", m.author)
                };
                println!("{mark} {name:<16} {} {}{by} ({}{overrides})", m.title, m.version, t.source);
                if !m.description.is_empty() {
                    println!("  {:<16} {}", "", m.description);
                }
            }
            Err(e) => println!("{mark} {name:<16} invalid: {e}"),
        }
    }
}

#[cfg(not(feature = "web"))]
fn list_themes(_cfg: Option<&ControlConfig>) {
    fail("this build lacks the 'web' feature, so it has no themes");
}

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let args = Args::parse();
    let cfg = args
        .config
        .as_deref()
        .map(|path| ControlConfig::load(path).unwrap_or_else(|e| fail(e)));
    if args.list_themes {
        list_themes(cfg.as_ref());
        return;
    }
    let cfg = cfg.expect("clap requires the configuration");
    let clients = match &cfg.authorized_clients_file {
        Some(path) => load_clients(path).unwrap_or_else(|e| fail(e)),
        None => {
            warn!("allow_anonymous is set: any node may connect without credentials");
            ClientsFile::default()
        }
    };
    let declared: Vec<DeclaredNode> = clients
        .clients
        .iter()
        .map(|c| DeclaredNode {
            key: c.username.clone(),
            label: c.label().to_string(),
            node_type: c.node_type,
        })
        .collect();

    let store = SqliteStore::open(&cfg.database.path).unwrap_or_else(|e| fail(e));
    info!("database: {}", cfg.database.path);
    let settings = CoreSettings {
        allow_anonymous: cfg.allow_anonymous,
        log_system_state: !cfg.database.dont_log_client_systemstate,
        action_timeout: ACTION_TIMEOUT,
    };
    let core = ControlCore::new(settings, &declared, Arc::new(store)).unwrap_or_else(|e| fail(e));

    let server_cfg = ServerCfg {
        listen: cfg.listen.clone(),
        tls: load_server_tls(cfg.cert.as_deref(), cfg.key.as_deref()),
        auth: cfg.authorized_clients_file.is_some().then(|| Arc::new(clients.credentials())),
        idle_timeout: ws_server::DEFAULT_IDLE_TIMEOUT,
    };
    let server_core = core.clone();
    let sessions = NetcomShutdown::default();
    let server_sessions = sessions.clone();
    std::thread::Builder::new()
        .name("netcom-server".into())
        .spawn(move || ws_server::run_with_shutdown(server_cfg, server_sessions, move |_peer| NodeSession::new(server_core.clone())))
        .unwrap_or_else(|e| fail(e));

    let shutdown = Shutdown::default();
    let on_signal = shutdown.clone();
    ctrlc::set_handler(move || on_signal.trigger()).unwrap_or_else(|e| fail(e));

    let mut enabled: Vec<Box<dyn Frontend>> = Vec::new();
    #[cfg(feature = "web")]
    if let Some(web) = &cfg.web {
        enabled.push(Box::new(frontends::web::WebFrontend::new(web).unwrap_or_else(|e| fail(e))));
    }
    if enabled.is_empty() {
        info!("no web dashboard; running headless");
    }
    let mut threads = Vec::new();
    for frontend in enabled {
        let (core, shutdown) = (core.clone(), shutdown.clone());
        let name = frontend.name();
        threads.push(
            std::thread::Builder::new()
                .name(format!("frontend-{name}"))
                .spawn(move || {
                    if let Err(e) = frontend.run(core, shutdown.clone()) {
                        error!("{name} frontend failed: {e}");
                    }
                    shutdown.trigger();
                })
                .unwrap_or_else(|e| fail(e)),
        );
    }

    info!("running; Ctrl-C to stop");
    shutdown.wait();
    for thread in threads {
        let _ = thread.join();
    }
    // Close the node sessions, so that the nodes see them closed rather than dropped.
    sessions.close();
    core.shutdown();
    info!("stopped");
}

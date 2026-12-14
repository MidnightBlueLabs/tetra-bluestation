mod approve;

use clap::Parser;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tetra_core::tetra_entities::TetraEntity;
use tetra_entities::netcom::CustomRoutes;
use tetra_entities::netcom::datastores::{self, Datastores};
use tetra_entities::netcom::entity::NetcomEntityLink;
use tetra_entities::netcom::helpers::{self, NetcomShutdown};

use tetra_config::bluestation_bs::{PhyBackend, SharedConfig, SharedProvisioningVersion, StackState, parsing};
use tetra_core::{SharedTdmaTime, debug};
use tetra_entities::MessageRouter;
use tetra_entities::net_brew::entity::BrewEntity;
use tetra_entities::net_brew::new_websocket_transport;
use tetra_entities::{
    cmce::cmce_bs::CmceBs,
    llc::llc_bs_ms::Llc,
    lmac::lmac_bs::LmacBs,
    mle::mle_bs::MleBs,
    mm::mm_bs::MmBs,
    phy::{components::soapy_dev::RxTxDevSoapySdr, phy_bs::PhyBs},
    sndcp::sndcp_bs::Sndcp,
    umac::umac_bs::UmacBs,
};

/// Time startup waits for Brew to connect before building the stack without it. It keeps
/// connecting at runtime.
const BREW_STARTUP_MAX_WAIT: Duration = Duration::from_secs(2);

/// Load configuration file
fn load_config_from_toml(cfg_path: &str) -> SharedConfig {
    match parsing::from_file(cfg_path).and_then(|cfg| SharedConfig::try_from_parts(cfg).map_err(Into::into)) {
        Ok(c) => c,
        Err(e) => {
            println!("Failed to load configuration from {}: {}", cfg_path, e);
            std::process::exit(1);
        }
    }
}

/// Netcom links of the entities that use netcom
struct EntityLinks {
    mm: Option<NetcomEntityLink>,
    cmce: Option<NetcomEntityLink>,
    brew: Option<NetcomEntityLink>,
    /// Mirror of the stack's downlink time, read by the netcom broker
    dl_time: Option<SharedTdmaTime>,
    /// Mirror of the applied subscriber provisioning version, read by the netcom broker
    provisioning_version: Option<SharedProvisioningVersion>,
    /// Closes the netcom connections at shutdown
    shutdown: NetcomShutdown,
}

/// Start the netcom broker and its transport workers, if any endpoint is configured.
/// Returns the links for the entities.
fn start_netcom(cfg: &SharedConfig) -> EntityLinks {
    let mut entities = vec![TetraEntity::Mm, TetraEntity::Cmce];
    if cfg.config().brew.is_some() {
        entities.push(TetraEntity::Brew);
    }
    // A modified stack routes its custom request kinds to entities here.
    let mut links = helpers::start_netcom(cfg, &entities, CustomRoutes::new());
    EntityLinks {
        mm: links.take(TetraEntity::Mm),
        cmce: links.take(TetraEntity::Cmce),
        brew: links.take(TetraEntity::Brew),
        dl_time: links.dl_time,
        provisioning_version: links.provisioning_version,
        shutdown: links.shutdown,
    }
}

/// Start base station stack, with the data retrieved from the subscriber service, if any, in its state
fn build_bs_stack(cfg: &mut SharedConfig, links: EntityLinks, datastores: Option<Datastores>) -> MessageRouter {
    let state = StackState::from_config(cfg.clone());
    if let Some(mirror) = links.dl_time {
        state.with_global_state(|s| s.dl_time_mirror = Some(mirror));
    }
    let mut router = MessageRouter::new(cfg.clone(), state.clone());

    if let Some(datastores) = datastores {
        datastores.store_in(&state);
    }
    if let Some(mirror) = links.provisioning_version {
        state.with_subscriber_provisioning_mut(|s| s.set_mirror(mirror));
    }
    let class = cfg.config().security.security_class;
    state.with_crypto_state(|cs| cs.class_switch(class).expect("class switch failed"));

    // Connect Brew before constructing PHY, which starts the SDR streams.
    if let Some(ref brew_cfg) = cfg.config().brew {
        // Also rejected by config validation; checked against the live security class before connecting
        if brew_cfg.is_tetrapack() && state.with_crypto_state(|cs| cs.is_class3()) {
            eprintln!(
                "Refusing to connect to TetraPack ({}): not allowed with security class 3",
                brew_cfg.host
            );
            std::process::exit(1);
        }
        let transport = new_websocket_transport(brew_cfg);
        let mut brew_entity = BrewEntity::new(cfg.clone(), state.clone(), links.brew, transport);
        if !brew_entity.wait_for_initial_connection(BREW_STARTUP_MAX_WAIT) {
            tracing::warn!(
                "brew {}:{}: not connected at startup; starting in local-service mode while it keeps retrying",
                brew_cfg.host,
                brew_cfg.port
            );
        }
        router.register_entity(Box::new(brew_entity));
        eprintln!(" -> Brew/TetraPack integration enabled");
    }

    // Add suitable Phy component based on PhyIo type
    match cfg.config().phy_io.backend {
        PhyBackend::SoapySdr => {
            let rxdev = RxTxDevSoapySdr::new(cfg);
            let phy = PhyBs::new(cfg.clone(), state.clone(), rxdev);
            router.register_entity(Box::new(phy));
        }
        _ => {
            panic!("Unsupported PhyIo type: {:?}", cfg.config().phy_io.backend);
        }
    }

    // Add remaining components
    let lmac = LmacBs::new(cfg.clone(), state.clone());
    let umac = UmacBs::new(cfg.clone(), state.clone());
    let llc = Llc::new(cfg.clone(), state.clone());
    let mle = MleBs::new(cfg.clone(), state.clone());

    let mm = MmBs::new(cfg.clone(), state.clone(), links.mm);
    let sndcp = Sndcp::new(cfg.clone());
    let cmce = CmceBs::new(cfg.clone(), state.clone(), links.cmce);

    // Register components in MessageRouter
    router.register_entity(Box::new(lmac));
    router.register_entity(Box::new(umac));
    router.register_entity(Box::new(llc));
    router.register_entity(Box::new(mle));
    router.register_entity(Box::new(mm));
    router.register_entity(Box::new(sndcp));
    router.register_entity(Box::new(cmce));

    router
}

#[derive(Parser, Debug)]
#[command(
    author,
    version,
    about = "TETRA BlueStation base station stack",
    long_about = "Runs the TETRA BlueStation base station stack using the provided TOML configuration files"
)]

struct Args {
    /// Config file (required)
    #[arg(help = "TOML config with network/cell parameters")]
    config: String,

    /// Approve air interface encryption (TEA) for this base station instead of running it: shows
    /// the notice, asks for confirmation and writes the approval into the config.
    #[arg(long)]
    approve_aie: bool,

    /// With --approve-aie: the algorithms to approve and enable, e.g. TEA1,TEA3 (default: the
    /// config's security.aie_enabled_algs, or TEA1,TEA3).
    #[arg(long, value_delimiter = ',', requires = "approve_aie")]
    aie_algs: Option<Vec<String>>,
}

fn main() {
    eprintln!("░▀█▀░█▀▀░▀█▀░█▀▄░█▀█░░░░░█▀▄░█░░░█░█░█▀▀░█▀▀░▀█▀░█▀█░▀█▀░▀█▀░█▀█░█▀█");
    eprintln!("░░█░░█▀▀░░█░░█▀▄░█▀█░▄▄▄░█▀▄░█░░░█░█░█▀▀░▀▀█░░█░░█▀█░░█░░░█░░█░█░█░█");
    eprintln!("░░▀░░▀▀▀░░▀░░▀░▀░▀░▀░░░░░▀▀░░▀▀▀░▀▀▀░▀▀▀░▀▀▀░░▀░░▀░▀░░▀░░▀▀▀░▀▀▀░▀░▀\n");
    eprintln!("  Wouter Bokslag / Midnight Blue");
    eprintln!("  https://github.com/MidnightBlueLabs/tetra-bluestation");
    eprintln!("  Version: {}", tetra_core::STACK_VERSION);

    // Parse command-line arguments
    let args = Args::parse();
    if args.approve_aie {
        if let Err(e) = approve::approve_aie(&args.config, args.aie_algs) {
            eprintln!("{e}");
            std::process::exit(1);
        }
        return;
    }

    // Build immutable, cheaply clonable SharedConfig and build the base station stack
    let mut cfg = load_config_from_toml(&args.config);

    let _log_guards = debug::setup_logging_default(cfg.config().debug_log.clone());
    tracing::info!("{}", cfg.config().security_summary());

    // Handle Ctrl+C and SIGTERM before any connection is opened, so that a stop during startup
    // also closes them: the stack then stops at its first tick.
    let is_running = Arc::new(AtomicBool::new(true));
    let is_running_clone = is_running.clone();
    ctrlc::set_handler(move || {
        is_running_clone.store(false, Ordering::SeqCst);
    })
    .expect("failed to set Ctrl+C handler");

    // Start the merged control+telemetry subsystem first, if enabled. The stack is built after,
    // as building it starts the SDR streams. With a subscriber service, the stack is only built
    // once its data is retrieved, so that the entities start out with it.
    let links = start_netcom(&cfg);
    let netcom_shutdown = links.shutdown.clone();
    let datastores = links
        .mm
        .as_ref()
        .and_then(|link| datastores::fetch_datastores(&cfg, link, &is_running));
    if datastores.is_none() && cfg.config().uses_subscriber_service() {
        // Stopped while waiting for the subscriber service
        netcom_shutdown.close();
        return;
    }
    let mut router = build_bs_stack(&mut cfg, links, datastores);

    // Start the stack
    router.run_stack(None, Some(is_running));

    // Dropping the entities closes the Brew link; then the netcom connections are closed.
    drop(router);
    netcom_shutdown.close();
}

//! `bluestation-mon` — passive TETRA monitor.
//!
//! Captures the downlink and uplink of a carrier from a single wideband SDR and decodes both
//! directions with the PHY and lower MAC. Decoded Type-1 blocks can be written to a Wireshark pcap.

mod config;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use clap::Parser;

use tetra_config::bluestation_bs::{SharedConfig, StackState};
use tetra_core::debug;
use tetra_core::tetra_entities::TetraEntity;
use tetra_entities::MessageRouter;
use tetra_entities::lmac::lmac_bs::LmacBs;
use tetra_entities::lmac::lmac_ms::LmacMs;
use tetra_entities::mon::{MonSink, MonitorDriver, PcapWriter, SdrMonSource};
use tetra_entities::phy::components::soapy_dev::RxTxDevSoapySdr;

use config::MonConfig;

#[derive(Parser)]
#[command(about = "Passive TETRA monitor")]
struct Args {
    #[arg(help = "Monitor TOML config")]
    config: String,

    #[arg(long, help = "Write decoded Type-1 blocks to this Wireshark pcap file (overrides config)")]
    capture: Option<String>,
}

/// Builds the downlink decode stack: an MS-style LMAC feeding a sink that collects decoded blocks.
fn build_dl_router(cfg: &SharedConfig) -> MessageRouter {
    let state = StackState::from_config(cfg.clone());
    let mut router = MessageRouter::new(cfg.clone(), state.clone());
    router.register_entity(Box::new(LmacMs::new(cfg.clone(), state)));
    router.register_entity(Box::new(MonSink::new(TetraEntity::Umac)));
    router
}

/// Builds the uplink decode stack with the existing BS receive LMAC and no upper layers.
fn build_ul_router(cfg: &SharedConfig) -> MessageRouter {
    let state = StackState::from_config(cfg.clone());
    let mut router = MessageRouter::new(cfg.clone(), state.clone());
    router.register_entity(Box::new(LmacBs::new(cfg.clone(), state)));
    router.register_entity(Box::new(MonSink::new(TetraEntity::Umac)));
    router
}

fn main() {
    eprintln!("  tetra-bluestation monitor");
    eprintln!("  https://github.com/MidnightBlueLabs/tetra-bluestation");
    eprintln!("  Version: {}\n", tetra_core::STACK_VERSION);

    let args = Args::parse();

    let mut mon_cfg = match MonConfig::from_file(&args.config) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("Failed to load monitor config from {}: {}", args.config, e);
            std::process::exit(1);
        }
    };
    // Command-line overrides.
    if args.capture.is_some() {
        mon_cfg.capture.out = args.capture;
    }

    let _log_guards = debug::setup_logging_default(mon_cfg.debug_log.clone());

    let stack_cfg = match mon_cfg.to_stack_config() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("Invalid monitor config: {e}");
            std::process::exit(1);
        }
    };
    let cfg = SharedConfig::from_parts(stack_cfg);
    let scrambling_code = mon_cfg.scrambling_code();

    tracing::info!("Opening SDR in monitor mode");
    let source = Box::new(SdrMonSource::new(RxTxDevSoapySdr::new(&cfg)));
    let mut driver = MonitorDriver::new(source, scrambling_code);

    if mon_cfg.decode.downlink {
        driver = driver.with_dl_router(build_dl_router(&cfg));
    }
    if mon_cfg.decode.uplink {
        driver = driver.with_ul_router(build_ul_router(&cfg));
    }

    if let Some(out) = &mon_cfg.capture.out {
        match PcapWriter::create(out) {
            Ok(writer) => {
                tracing::info!("Writing decoded Type-1 blocks to pcap {out}");
                driver = driver.with_pcap(writer);
            }
            Err(e) => {
                eprintln!("Failed to create pcap file {out}: {e}");
                std::process::exit(1);
            }
        }
    }

    let is_running = Arc::new(AtomicBool::new(true));
    let is_running_clone = is_running.clone();
    ctrlc::set_handler(move || {
        is_running_clone.store(false, Ordering::SeqCst);
    })
    .expect("failed to set Ctrl+C handler");

    if let Err(e) = driver.run(Some(is_running)) {
        eprintln!("Monitor failed: {e}");
        std::process::exit(1);
    }
}

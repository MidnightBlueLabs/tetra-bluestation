//! `bluestation-bs-virtual` — base station stack without a radio.
//!
//! Presents a cell with a fixed set of virtually registered subscribers to a Brew backend, such
//! as `bluestation-network-core` or TetraPack, and optionally connects to netcom endpoints. The
//! stack holds the Brew entity and the base station CMCE, ticked at the TDMA timeslot rate, so
//! calls and SDS from the backend are taken up as they would be in a real cell. Individual calls
//! to the subscribers are answered by stand-ins for their radios. With an `[audio]`
//! section, the voice of those calls is decoded and played on a sound card. Netcom endpoints see
//! the calls and the registered subscribers as they would those of a base station. It serves as
//! a testing endpoint, and as a base for non-radio uses such as dispatcher desks.

mod audio_out;
mod config;
mod mixer;
mod playback;
mod virtual_mm;
mod virtual_ms;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use clap::Parser;

use tetra_config::bluestation_bs::{SharedConfig, StackState};
use tetra_core::debug;
use tetra_core::tetra_entities::TetraEntity;
use tetra_entities::cmce::cmce_bs::CmceBs;
use tetra_entities::net_brew::entity::BrewEntity;
use tetra_entities::net_brew::{is_brew_issi_routable, new_websocket_transport};
use tetra_entities::netcom::CustomRoutes;
use tetra_entities::netcom::helpers::{self, StackNetcomLinks};
use tetra_entities::{MessageQueue, MessageRouter, TetraEntityTrait};
use tetra_netcom::protocols::netcom::node::NodeProfile;
use tetra_netcom::protocols::netcom::request::NetcomRequestType;
use tetra_saps::SapMsg;

use config::VirtualBsConfig;
use mixer::Mixer;
use playback::VoicePlayback;
use virtual_mm::VirtualMm;
use virtual_ms::VirtualRadios;

/// A TDMA timeslot lasts 85/6 ms (EN 300 392-2 clause 9.3.3)
const TIMESLOT_NUM_NS: u64 = 85_000_000;
const TIMESLOT_DEN: u64 = 6;

/// When the stack lags this far behind real time, it skips ahead instead of catching up
const MAX_LAG: Duration = Duration::from_secs(1);

#[derive(Parser)]
#[command(
    version,
    about = "TETRA BlueStation virtual base station",
    long_about = "Runs a base station stack without radio, with virtually registered subscribers, \
                  connected to a Brew backend and optionally to netcom endpoints"
)]
struct Args {
    #[arg(help = "Virtual base station TOML config")]
    config: String,
}

/// Stands in for UMAC, which a virtual cell does not have, and discards what is sent to it:
/// downlink voice from Brew when there is no voice playback.
struct AirInterfaceSink(TetraEntity);

impl TetraEntityTrait for AirInterfaceSink {
    fn entity(&self) -> TetraEntity {
        self.0
    }

    fn rx_prim(&mut self, _queue: &mut MessageQueue, message: SapMsg) {
        tracing::trace!(
            "no air interface, discarding {:?} -> {:?}",
            message.get_source(),
            message.get_dest()
        );
    }
}

/// Entities attached to netcom: Brew for the link, CMCE for the calls and MM for the subscribers
const NETCOM_ENTITIES: [TetraEntity; 3] = [TetraEntity::Brew, TetraEntity::Cmce, TetraEntity::Mm];

/// What the virtual base station offers its netcom endpoints: that of a base station with
/// [`NETCOM_ENTITIES`], except for sending SDS, which a cell without an air interface would
/// accept for its subscribers but cannot deliver.
fn node_profile() -> NodeProfile {
    let mut profile = helpers::bs_node_profile(&NETCOM_ENTITIES);
    profile.supported_requests.retain(|r| *r != NetcomRequestType::SendSds);
    profile
}

/// Build the stack: a router holding the Brew entity, CMCE and a stand-in for MM, with the
/// configured subscribers registered and attached in its state. Brew announces them to the
/// backend on every connect, and hands calls and SDS from the backend to CMCE, which sets them
/// up for the subscribers. Stand-ins for their radios answer individual calls after
/// `pickup_delay`. CMCE and the MM stand-in report the calls and subscribers to netcom.
/// With a `mixer`, the downlink voice of those calls is decoded into it.
fn build_stack(
    cfg: &SharedConfig,
    subscribers: &[(u32, Vec<u32>)],
    pickup_delay: Duration,
    mut links: StackNetcomLinks,
    mixer: Option<Arc<Mutex<Mixer>>>,
) -> MessageRouter {
    let state = StackState::from_config(cfg.clone());
    if let Some(mirror) = links.dl_time.take() {
        state.with_global_state(|s| s.dl_time_mirror = Some(mirror));
    }
    state.with_subscribers(|store| {
        for (issi, groups) in subscribers {
            store.register(*issi, None, None);
            for gssi in groups {
                store.group_attach(*issi, *gssi);
            }
        }
    });

    let mut router = MessageRouter::new(cfg.clone(), state.clone());
    let transport = new_websocket_transport(cfg.config().brew.as_ref().expect("brew is required"));
    let brew = BrewEntity::new(cfg.clone(), state.clone(), links.take(TetraEntity::Brew), transport);
    router.register_entity(Box::new(brew));
    router.register_entity(Box::new(CmceBs::new(cfg.clone(), state.clone(), links.take(TetraEntity::Cmce))));
    router.register_entity(Box::new(VirtualMm::new(state.clone(), links.take(TetraEntity::Mm))));
    router.register_entity(Box::new(VirtualRadios::new(
        subscribers.iter().map(|(issi, _)| *issi),
        pickup_delay,
    )));
    match mixer {
        Some(mixer) => router.register_entity(Box::new(VoicePlayback::new(state, mixer))),
        None => router.register_entity(Box::new(AirInterfaceSink(TetraEntity::Umac))),
    }
    router
}

/// Run the stack one timeslot at a time in step with real time, until `running` is cleared.
fn run_paced(router: &mut MessageRouter, running: &AtomicBool) {
    let mut epoch = Instant::now();
    let mut ticks: u64 = 0;
    while running.load(Ordering::Relaxed) {
        router.run_stack(Some(1), None);
        ticks += 1;

        let deadline = epoch + Duration::from_nanos(ticks * TIMESLOT_NUM_NS / TIMESLOT_DEN);
        let now = Instant::now();
        if let Some(ahead) = deadline.checked_duration_since(now) {
            std::thread::sleep(ahead);
        } else if now - deadline > MAX_LAG {
            tracing::warn!("stack lags {:?} behind real time, skipping ahead", now - deadline);
            epoch = now;
            ticks = 0;
        }
    }
    // Not eprintln!: it panics if the output is gone, e.g. a `| tee` killed by the same Ctrl-C,
    // which would end the process before its connections are closed.
    tracing::info!("shutting down");
}

fn main() {
    eprintln!("  TETRA BlueStation virtual base station");
    eprintln!("  https://github.com/MidnightBlueLabs/tetra-bluestation");
    eprintln!("  Version: {}", tetra_core::STACK_VERSION);

    let args = Args::parse();

    let vcfg = match VirtualBsConfig::from_file(&args.config) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("Failed to load virtual base station config from {}: {}", args.config, e);
            std::process::exit(1);
        }
    };
    let subscribers = vcfg.subscribers.clone();
    let pickup_delay = vcfg.incoming_private_call_pickup_delay;
    let audio = vcfg.audio.clone();
    let cfg = match vcfg
        .to_stack_config()
        .and_then(|c| SharedConfig::try_from_parts(c).map_err(Into::into))
    {
        Ok(c) => c,
        Err(e) => {
            eprintln!("Invalid virtual base station config: {e}");
            std::process::exit(1);
        }
    };

    let _log_guards = debug::setup_logging_default(cfg.config().debug_log.clone());

    // Handle Ctrl+C and SIGTERM before any connection is opened, so that a stop during startup
    // also closes them: the stack then stops at its first tick.
    let is_running = Arc::new(AtomicBool::new(true));
    let is_running_clone = is_running.clone();
    ctrlc::set_handler(move || {
        is_running_clone.store(false, Ordering::SeqCst);
    })
    .expect("failed to set Ctrl+C handler");

    for (issi, groups) in &subscribers {
        if is_brew_issi_routable(&cfg, *issi) {
            tracing::info!("virtual subscriber {} attached to groups {:?}", issi, groups);
        } else {
            tracing::warn!("virtual subscriber {} is not routable over Brew and will not be announced", issi);
        }
    }

    let links = helpers::start_netcom_with_profile(&cfg, &NETCOM_ENTITIES, node_profile(), CustomRoutes::new());
    let netcom_shutdown = links.shutdown.clone();
    // The output stream plays for as long as it is kept alive, so it lives until shutdown.
    let mixer = Arc::new(Mutex::new(Mixer::default()));
    let _audio_stream = audio.and_then(|audio| match audio_out::start(&audio, mixer.clone()) {
        Ok(stream) => Some(stream),
        Err(e) => {
            tracing::error!("voice playback disabled: {}", e);
            None
        }
    });
    let mixer = _audio_stream.as_ref().map(|_| mixer);
    let mut router = build_stack(&cfg, &subscribers, pickup_delay, links, mixer);

    run_paced(&mut router, &is_running);

    // Dropping the router makes the Brew worker deaffiliate and deregister the subscribers;
    // then the netcom connections are closed.
    drop(router);
    netcom_shutdown.close();
}

#[cfg(test)]
mod tests {
    use super::*;
    use tetra_netcom::protocols::netcom::telemetry::TelemetryEventType;

    #[test]
    fn test_profile_offers_calls_and_subscribers_but_not_sds() {
        let profile = node_profile();
        for request in [
            NetcomRequestType::GetCallStates,
            NetcomRequestType::GetMsStates,
            NetcomRequestType::ControlLst,
        ] {
            assert!(profile.supports(request), "{request:?}");
        }
        assert!(profile.supports_telemetry(TelemetryEventType::CallState));
        assert!(profile.supports_telemetry(TelemetryEventType::MsState));
        assert!(!profile.supports(NetcomRequestType::SendSds));
    }
}

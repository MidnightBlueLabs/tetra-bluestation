//! The protocol entities of the BlueStation TETRA stack, and the [`MessageRouter`] that runs
//! them.
//!
//! Each entity but Brew implements one layer of the air interface of ETSI EN 300 392-2 V3.8.1,
//! for the base station (BS) or the mobile station (MS) side. Entities do not call each other.
//! They exchange SAP primitives ([`SapMsg`](tetra_saps::SapMsg), defined in `tetra-saps`)
//! through a [`MessageQueue`], and the router delivers every primitive to the entity it names as
//! destination. The PDUs the entities parse and build are defined in `tetra-pdus`, the security
//! functions in `tetra-crypto`.
//!
//! Besides the entities, this crate holds the SDR front end, the passive monitor, and the network
//! links of a base station: Brew and Netcom.
//!
//! # Entities
//!
//! | Entity | Module | BS | MS | Role |
//! | --- | --- | --- | --- | --- |
//! | PHY | [`phy`] | [`PhyBs`](phy::phy_bs::PhyBs) | - | Builds and splits bursts, and exchanges them with the radio device every timeslot. |
//! | LMAC | [`lmac`] | [`LmacBs`](lmac::lmac_bs::LmacBs) | [`LmacMs`](lmac::lmac_ms::LmacMs) | Channel coding of logical channel blocks: scrambling, interleaving, convolutional and block codes, CRC. |
//! | UMAC | [`umac`] | [`UmacBs`](umac::umac_bs::UmacBs) | [`UmacMs`](umac::umac_ms::UmacMs) | MAC PDUs, fragmentation, random access, slot grants, downlink scheduling and broadcast, traffic channels, air interface encryption. |
//! | LLC | [`llc`] | [`Llc`](llc::llc_bs_ms::Llc) | [`Llc`](llc::llc_bs_ms::Llc) | Basic link: acknowledged and unacknowledged transfer, retransmission. |
//! | MLE | [`mle`] | [`MleBs`](mle::mle_bs::MleBs) | [`MleMs`](mle::mle_ms::MleMs) | Routes layer 3 PDUs by protocol discriminator; the BS admits every uplink PDU first. |
//! | MM | [`mm`] | [`MmBs`](mm::mm_bs::MmBs) | [`MmMs`](mm::mm_ms::MmMs) | Registration, authentication, group attachment, energy saving mode. |
//! | CMCE | [`cmce`] | [`CmceBs`](cmce::cmce_bs::CmceBs) | [`CmceMs`](cmce::cmce_ms::CmceMs) | Call control, SDS and status messages. |
//! | SNDCP | [`sndcp`] | [`Sndcp`](sndcp::sndcp_bs::Sndcp) | - | Placeholder: logs what it receives. |
//! | Brew | [`net_brew`] | [`BrewEntity`](net_brew::entity::BrewEntity) | - | Bridges registrations, calls and SDS to a Brew backend. |
//!
//! The MS entities are incomplete, and no binary runs an MS stack. The monitor uses
//! [`LmacMs`](lmac::lmac_ms::LmacMs) to decode the downlink, and the component tests use the
//! others.
//!
//! # Primitive flow in the base station
//!
//! ```text
//!           MM        CMCE       SNDCP
//!           │ LMM     │ LCMC     │ TLPD
//!           └──────── MLE ───────┘
//!                     │ TLA
//!                     LLC
//!                     │ TMA
//!   Brew ◄── TMD ──► UMAC
//!                     │ TMV, TMD
//!                     LMAC
//!                     │ TP
//!                     PHY ◄──► radio device
//! ```
//!
//! Outside this chain, entities signal each other over [`Sap::Control`](tetra_saps::Sap::Control):
//! MM reports registrations and group attachments to CMCE, and to Brew for the addresses Brew
//! routes. CMCE and Brew exchange call events and SDS. Brew sends downlink voice to UMAC, and
//! UMAC passes uplink voice to Brew.
//!
//! # Ticks
//!
//! The stack runs on one thread, one TDMA timeslot per tick. [`MessageRouter::run_stack`]
//! performs each tick in these steps:
//!
//! 1. [`tick_start`](TetraEntityTrait::tick_start) on every entity, in no particular order. UMAC
//!    finalizes the downlink timeslot that lies
//!    [`MACSCHED_TX_AHEAD`](umac::subcomp::bs_sched::MACSCHED_TX_AHEAD) (one) timeslot ahead, and
//!    queues it for LMAC. Entities with a network link poll it here.
//! 2. Delivery of all queued primitives, including those queued while delivering. In the BS,
//!    LMAC encodes the timeslot and PHY transmits it. PHY then waits for the radio device and
//!    passes the received bursts up the stack.
//! 3. [`tick_end`](TetraEntityTrait::tick_end), first on LLC, then on UMAC, then on all other
//!    entities, with all queued primitives delivered after each stage. LLC sends its
//!    retransmissions, acknowledgements and pending messages down to UMAC here.
//! 4. The downlink time in [`StackState`](tetra_config::bluestation_bs::StackState) advances by
//!    one timeslot.
//!
//! The router does not pace the ticks. In the BS, the radio device does: PHY blocks in the device
//! every timeslot. A stack without a radio device must pace itself, as
//! `bluestation-bs-virtual` does by running one tick per timeslot (85/6 ms). The uplink trails the
//! downlink: a burst received during a tick was sent in the uplink timeslot two timeslots before
//! the current downlink time.
//!
//! # Configuration and state
//!
//! Every entity gets the immutable
//! [`SharedConfig`](tetra_config::bluestation_bs::SharedConfig) and the mutable
//! [`StackState`](tetra_config::bluestation_bs::StackState). The state holds the downlink time,
//! the circuits and calls, the registered subscribers, the security state, and the group and
//! subscriber stores retrieved from the subscriber service. It is shared through an
//! `Rc<RefCell<…>>`, so it stays on the stack thread.
//!
//! # Network links
//!
//! Network I/O runs on threads of its own, outside the stack thread:
//!
//! - [`netcom`] connects a base station to its Netcom endpoints, such as the subscriber and
//!   control services. A broker thread exchanges requests, responses and telemetry with the
//!   entities through channels. A base station attaches MM, CMCE and, if configured, Brew; see
//!   [`start_netcom`](netcom::helpers::start_netcom).
//! - [`net_brew`] connects to a Brew backend, such as TetraPack or `bluestation-network-core`.
//!   A worker thread speaks the Brew protocol, and [`BrewEntity`](net_brew::entity::BrewEntity)
//!   exchanges commands and events with it through channels.
//!
//! # Other modules
//!
//! | Module | Contents |
//! | --- | --- |
//! | [`messagerouter`] | [`MessageRouter`], [`MessageQueue`] and [`MessagePrio`]. |
//! | [`entity_trait`] | [`TetraEntityTrait`], implemented by every entity. |
//! | [`mon`] | Passive monitor: decodes downlink and uplink from one wideband capture, optionally to a pcap. |
//!
//! # Features
//!
//! - `net-transport-websocket` (default): the WebSocket transport for Brew,
//!   [`net_brew::new_websocket_transport`].
//!
//! # Tests
//!
//! The component tests in `tests/` run selected entities of a BS or MS stack without a radio
//! device. Their `ComponentTest` harness (`tests/common/`) registers sinks in place of other
//! entities, which collect the primitives sent to them. The tests use `tetra-crypto` with all TEA
//! algorithms enabled, so they cover encryption.
//!
//! # Example
//!
//! A minimal entity, run by a router for three ticks:
//!
//! ```
//! use tetra_config::bluestation_bs::{SharedConfig, StackState, from_toml_str};
//! use tetra_core::tetra_entities::TetraEntity;
//! use tetra_entities::{MessageQueue, MessageRouter, TetraEntityTrait};
//! use tetra_saps::SapMsg;
//!
//! /// Stands in for the LLC, and counts the ticks.
//! struct TickCounter {
//!     ticks: usize,
//! }
//!
//! impl TetraEntityTrait for TickCounter {
//!     fn entity(&self) -> TetraEntity {
//!         TetraEntity::Llc
//!     }
//!
//!     fn rx_prim(&mut self, _queue: &mut MessageQueue, message: SapMsg) {
//!         println!("{:?} from {:?}", message.sap, message.src);
//!     }
//!
//!     fn tick_start(&mut self, _queue: &mut MessageQueue) {
//!         self.ticks += 1;
//!     }
//! }
//!
//! let toml = r#"
//! config_version = "0.7"
//! stack_mode = "Bs"
//! [phy_io]
//! backend = "None"
//! [net_info]
//! mcc = 204
//! mnc = 1337
//! [cell_info]
//! main_carrier = 1521
//! freq_band = 4
//! freq_offset = 0
//! duplex_spacing = 4
//! reverse_operation = false
//! location_area = 2
//! "#;
//! let config = SharedConfig::from_parts(from_toml_str(toml).unwrap());
//! let state = StackState::from_config(config.clone());
//! let start = state.get_dl_time();
//!
//! let mut router = MessageRouter::new(config, state.clone());
//! router.register_entity(Box::new(TickCounter { ticks: 0 }));
//! router.run_stack(Some(3), None);
//!
//! assert!(state.get_dl_time() == start.add_timeslots(3));
//! ```

#![allow(dead_code)]

pub mod cmce;
pub mod entity_trait;
pub mod llc;
pub mod lmac;
pub mod messagerouter;
pub mod mle;
pub mod mm;
pub mod mon;
pub mod phy;
pub mod sndcp;
pub mod umac;

pub mod net_brew;
pub mod netcom;

// Re-export commonly used items from router
pub use entity_trait::TetraEntityTrait;
pub use messagerouter::{MessagePrio, MessageQueue, MessageRouter};
pub use tetra_netcom::send_telemetry_if_needed;

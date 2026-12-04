//! Networked control + telemetry subsystem.
//!
//! Runs outside the real-time core. One [`TransportWorker`] thread per
//! transport does the encoding, decoding and reconnecting; the single
//! [`NetcomControlThread`] broker owns all entity channels and translates
//! between the per-connection and stack-internal handle namespaces. The
//! transport worker and telemetry primitives live in
//! [`tetra_netcom::client`], shared with the other netcom nodes.

use std::time::Duration;

pub mod datastores;
pub mod entity;
pub mod handles;
pub mod helpers;
pub mod query_tracker;
pub mod telemetry;
pub mod thread_main;

pub use self::query_tracker::QueryTracker;
pub use self::thread_main::{CustomRoutes, NetcomControlThread, NetcomTransportSpec, start_control_manager};
pub use tetra_netcom::client::worker::{TransportId, TransportWorker, WorkerEvent, WorkerInbound};
pub use tetra_netcom::client::{
    CONTROL_HEARTBEAT_INTERVAL, CONTROL_HEARTBEAT_TIMEOUT, TELEMETRY_QUEUE_CAPACITY, TELEMETRY_SYSINFO_INTERVAL,
};

/// How long the broker keeps a command or query correlation entry before
/// answering it with a timeout error.
pub const PENDING_TTL: Duration = Duration::from_secs(5);

/// Hard upper bound on in-flight commands and in-flight queries. Reaching it
/// fails the oldest entry, so a misbehaving peer cannot exhaust memory.
pub const PENDING_CAPACITY: usize = 4096;

//! Client side of netcom: the outbound connections a node makes to the netcom
//! endpoints in its `[[netcom]]` configuration.
//!
//! One [`worker::TransportWorker`] per endpoint encodes, decodes and reconnects,
//! answers `GetCapabilities` and the telemetry subscription requests itself,
//! and hands everything else to its owner: the base station's Netcom broker in
//! `tetra-entities`, or [`runtime::NetcomClient`] on nodes without a radio stack.
//! Telemetry producers push into a [`telemetry::TelemetrySink`]; the owner fans the
//! events out to the workers, which filter them against each peer's subscriptions.

use std::time::Duration;

pub use crate::shutdown::NetcomShutdown;

pub mod config;
pub mod connectivity;
pub mod inbound;
pub mod runtime;
pub mod system_state;
pub mod telemetry;
pub mod worker;

/// Interval for sending heartbeat pings to each netcom endpoint
pub const CONTROL_HEARTBEAT_INTERVAL: Duration = Duration::from_secs(10);
/// Timeout for expecting a heartbeat response before considering the endpoint dead
pub const CONTROL_HEARTBEAT_TIMEOUT: Duration = Duration::from_secs(30);

/// Bounded capacity for per-transport telemetry queues. If a transport's
/// outbound channel stalls, excess events are dropped rather than
/// back-pressuring the producer.
pub const TELEMETRY_QUEUE_CAPACITY: usize = 1024;

/// Interval between periodic `SystemState` telemetry samples.
pub const TELEMETRY_SYSINFO_INTERVAL: Duration = Duration::from_secs(5);

/// A duration for log lines, to the second: `45s`, `12m03s`, `3h07m`, `2d04h`.
pub fn format_duration(d: Duration) -> String {
    let s = d.as_secs();
    match s {
        0..60 => format!("{s}s"),
        60..3600 => format!("{}m{:02}s", s / 60, s % 60),
        3600..86400 => format!("{}h{:02}m", s / 3600, s % 3600 / 60),
        _ => format!("{}d{:02}h", s / 86400, s % 86400 / 3600),
    }
}

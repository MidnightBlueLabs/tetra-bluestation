//! Passive monitor mode: decode downlink and uplink TETRA traffic from a single wideband capture.
//!
//! The SDR is driven through [`source::SdrMonSource`], producing owned [`slot::MonSlot`]s.
//! [`driver::MonitorDriver`] dispatches those slots into per-direction decode stacks via
//! [`dissect`], and can write the decoded Type-1 blocks to a Wireshark pcap ([`pcap`], [`type1`]).

pub mod dissect;
pub mod driver;
pub mod pcap;
pub mod sink;
pub mod slot;
pub mod source;
pub mod type1;

pub use driver::MonitorDriver;
pub use pcap::PcapWriter;
pub use sink::MonSink;
pub use slot::{MonBurst, MonDirection, MonSlot};
pub use source::{MonRxSource, SdrMonSource};
pub use type1::Type1Record;

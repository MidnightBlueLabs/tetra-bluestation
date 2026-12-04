//! TMD-SAP: circuit mode traffic between the upper MAC and the U-plane application, clause 20.4.4.
//!
//! In the standard, the TMD-SAP carries speech frames, end-to-end encryption synchronization and
//! circuit mode data between the MAC and the speech codec or other circuit mode applications.
//! No LLC functionality takes part in circuit mode (clause 19.2.1). Its primitives are
//! TMD-UNITDATA request and indication, each carrying one half slot, and TMD-REPORT indication.
//!
//! The stack has no speech codec. The U-plane application is the network bridge (Brew), and the
//! primitives carry the 274 type-1 bits of one TCH/S timeslot (two ACELP speech frames) instead
//! of a half slot:
//!
//! - [`TmdCircuitDataReq`]: Brew to UMAC, traffic to transmit on the downlink;
//! - [`TmdCircuitDataInd`]: LMAC to UMAC with the decoded uplink traffic, which the UMAC passes
//!   on to Brew.
//!
//! Both are routed. TMD-REPORT is not defined.

/// Pass TMD circuit data to UMAC for TX scheduling
///
/// The data is packed into bytes, as Brew receives it from the network (35 bytes). The UMAC
/// transmits the first 274 bits.
#[derive(Debug, Clone)]
pub struct TmdCircuitDataReq {
    // call_id: CallId,
    /// Timeslot (1 to 4) of the circuit.
    pub ts: u8,
    /// Traffic for one timeslot, packed into bytes.
    pub data: Vec<u8>,
}

/// Rx'ed traffic
///
/// The data holds one bit per byte, as decoded by the LMAC (274 bytes).
#[derive(Debug, Clone)]
pub struct TmdCircuitDataInd {
    // call_id: CallId,
    /// Timeslot (1 to 4) of the circuit.
    pub ts: u8,
    /// Traffic for one timeslot, one bit per byte.
    pub data: Vec<u8>,
}

//! Parameter types used by primitives of several SAPs.

/// Type of physical channel on a timeslot (clause 9.4.2), as indicated in the AACH.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhysicalChannel {
    /// Traffic physical channel (TP).
    Tp,
    /// Control physical channel (CP).
    Cp,
    /// Unallocated physical channel (UP).
    Unallocated,
}

/// The endpoint identifiers between the MLE and LLC, and between the LLC and MAC, refer to the MAC resource that is
/// currently used for that service. These identifiers may be local. There shall be a unique correspondence between the
/// endpoint identifier and the physical allocation (timeslot or timeslots) used in the MAC. (This correspondence is known
/// only within the MAC.) More than one advanced link may use one MAC resource.
/// In the current implementation, the endpoint_id is just the timeslot number used by the MAC.
///
/// Endpoint identifiers are not fully implemented and the stack does not maintain them yet:
/// several paths pass 0. On data received by the BS, the endpoint identifier is the timeslot
/// number, 1 to 4.
pub type EndpointId = u32;

/// Link identifier (clause 20.2.4.36): a local identifier that distinguishes between concurrent
/// service instances in the LLC, that is, the basic link and the advanced links. Not really implemented
pub type LinkId = u32;

/// Handle assigned by MLE to primitives for MM/CMCE/SNDCP
///
/// Like the handles to the request of layer 2, MLE handles are not fully implemented and the
/// stack does not maintain them yet.
pub type MleHandle = u32;

/// Layer 2 service requested for an SDU (the "Layer 2 service" parameter of clause 17.3.9).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Layer2Service {
    /// TODO FIXME, remove this option once all Layer2Service uses have been checked to have the right type
    /// Behavior defaults to Acknowledged type
    Todo,
    /// Use acknowledged BL-DATA (or BL-ADATA) service
    Acknowledged,
    /// Use unacknowledged BL-UDATA service
    Unacknowledged,
}

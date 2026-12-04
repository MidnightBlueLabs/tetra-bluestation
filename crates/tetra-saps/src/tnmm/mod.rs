//! TNMM-SAP: the services of mobility management (MM) to the user application in the MS
//! (clause 15.3).
//!
//! The primitives of the standard (registration, deregistration, group attachment and
//! detachment, energy saving and status, figure 15.1) are not defined. The module holds two
//! placeholder messages for testing, which have [`SapMsgInner`](crate::SapMsgInner) variants but
//! are not sent by any entity.

// Placeholder for testing
/// Test placeholder: a demand concerning an ISSI.
#[derive(Debug, Clone)]
pub struct TnmmTestDemand {
    /// ISSI the demand is about.
    pub issi: u32,
}
/// Test placeholder: the response to a [`TnmmTestDemand`].
#[derive(Debug, Clone)]
pub struct TnmmTestResponse {
    /// ISSI the response is about.
    pub issi: u32,
    /// Response data.
    pub data: u32,
}

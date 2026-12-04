//! TLE-SAP: the layer 2 signalling service that the LLC may offer to the MAC (clauses 20.3.3a and
//! 20.3.5.5).
//!
//! Here the lower layer is the service user: the MAC requests the LLC to send a layer 2
//! signalling message, and the LLC sends it with TMA-UNITDATA request (clause 20.2.3a,
//! table 20.55). The service is unacknowledged, point-to-point or point-to-multipoint
//! (table 20.12).
//!
//! | Primitive | Type | Direction | Routed |
//! | --- | --- | --- | --- |
//! | TLE-CANCEL request | [`TleCancelReq`] | MAC to LLC | no |
//! | TLE-REPORT indication | [`TleReportInd`] | LLC to MAC | no |
//! | TLE-UNITDATA request | [`TleUnitdataReq`] | MAC to LLC | no |
//! | TLE-UNITDATA indication | [`TleUnitdataInd`] | LLC to MAC | no |
//! | TLE-UNITDATA confirm (optional) | [`TleUnitdataConf`] | LLC to MAC | no |
//!
//! All are empty placeholders.

// Table 20.16

/// TLE-CANCEL request (clause 20.3.5.5.1): the MAC cancels a previous request locally.
pub struct TleCancelReq;

/// TLE-REPORT indication (clause 20.3.5.5.2): the LLC reports the progress or result of a
/// request to the MAC.
pub struct TleReportInd;

/// TLE-UNITDATA request (clause 20.3.5.5.3): the MAC requests the LLC to transmit a layer 2
/// signalling message.
pub struct TleUnitdataReq;
/// TLE-UNITDATA indication (clause 20.3.5.5.3): delivers a received layer 2 signalling message to
/// the MAC.
pub struct TleUnitdataInd;
/// TLE-UNITDATA confirm (clause 20.3.5.5.3): may indicate that the requested layer 2 signalling
/// message has been sent.
pub struct TleUnitdataConf; // Optional??

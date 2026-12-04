//! TLMB-SAP: system broadcast between the MLE and the MAC, the TLB-SAP (clauses 20.3.2 and
//! 20.3.5.3) merged with the TMB-SAP (clause 20.4.2).
//!
//! The TLB-SAP transfers unaddressed system broadcast from the BS to the MS: synchronization and
//! system information. The LLC has no functions under it and maps each TL- primitive directly
//! onto the TMB- primitive of the same name, so the stack merges the two SAPs. Requests exist
//! in the BS only, indications in the MS only (table 20.14). TL-SYNC uses the BSCH and
//! TL-SYSINFO the BNCH (table 20.56).
//!
//! | Primitive | Type | Direction | Routed |
//! | --- | --- | --- | --- |
//! | TL-SYNC request | [`TlmbSyncReq`] | MLE to MAC, BS | no |
//! | TL-SYNC indication | [`TlmbSyncInd`] | MAC to MLE, MS | yes |
//! | TL-SYSINFO request | [`TlmbSysinfoReq`] | MLE to MAC, BS | no |
//! | TL-SYSINFO indication | [`TlmbSysinfoInd`] | MAC to MLE, MS | yes |
//!
//! The QAM primitives TL-SYSINFO-Q, TL-SYNC-DA and TL-SYSINFO-DA are not defined. The BS UMAC
//! builds the SYNC and SYSINFO broadcast itself, so the requests are not used.

use crate::{EndpointId, Todo};
use tetra_core::BitBuffer;

/// BS only
/// TLB-SAP and TMB-SAP merged into TLMB-SAP
///
/// TL-SYNC request: broadcast synchronization information (clause 20.3.5.3.1). The BS MAC
/// broadcasts it at suitable intervals until a new request changes it.
#[derive(Debug, Clone)]
pub struct TlmbSyncReq {
    /// Endpoint identifier (clause 20.2.4.22).
    pub endpoint_id: EndpointId,
    /// The MLE PDU to broadcast.
    pub tl_sdu: BitBuffer,
    /// Priority, not sent over the air interface.
    pub priority: Todo,
}

/// MS only
/// TLB-SAP and TMB-SAP merged into TLMB-SAP
///
/// TL-SYNC indication: the received TM-SDU part of the synchronization information
/// (clause 20.3.5.3.1).
#[derive(Debug, Clone)]
pub struct TlmbSyncInd {
    /// Endpoint identifier (clause 20.2.4.22).
    pub endpoint_id: EndpointId,
    /// The received MLE PDU.
    pub tl_sdu: BitBuffer,
}

/// BS only
/// TLB-SAP and TMB-SAP merged into TLMB-SAP
///
/// TL-SYSINFO request: broadcast system related information (clause 20.3.5.3.2). The BS MAC
/// broadcasts it at suitable intervals until a new request changes it.
#[derive(Debug, Clone)]
pub struct TlmbSysinfoReq {
    /// Endpoint identifier (clause 20.2.4.22).
    pub endpoint_id: EndpointId,
    /// The MLE PDU to broadcast.
    pub tl_sdu: BitBuffer,
    /// MAC broadcast information (clause 20.2.4.40).
    pub mac_broadcast_info: Option<Todo>,
    /// Priority, not sent over the air interface.
    pub priority: Todo,
}

/// MS only
/// TLB-SAP and TMB-SAP merged into TLMB-SAP
///
/// TL-SYSINFO indication: the received system information (clause 20.3.5.3.2).
#[derive(Debug, Clone)]
pub struct TlmbSysinfoInd {
    /// Endpoint identifier (clause 20.2.4.22).
    pub endpoint_id: EndpointId,
    /// The received MLE PDU.
    pub tl_sdu: BitBuffer,
    /// MAC broadcast information (clause 20.2.4.40): information in the MAC header of the
    /// SYSINFO PDU that is relevant to the higher layers.
    pub mac_broadcast_info: Option<Todo>,
}

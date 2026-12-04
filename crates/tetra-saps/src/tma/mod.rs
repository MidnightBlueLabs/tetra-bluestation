//! TMA-SAP: signalling and packet data between the LLC and the upper MAC (UMAC), clause 20.4.1.
//!
//! The TMA-SAP transfers signalling and packet data over the air interface. Its SDU is the
//! TM-SDU: the LLC PDU, including the LLC header and optional FCS (clause 20.2.4.72). The MAC
//! composes and decomposes the MAC PDUs that carry it. The LLC maps its TLA-SAP and TLE-SAP data
//! primitives onto TMA-UNITDATA request and indication (table 20.55). All primitives except the
//! local CANCEL, RELEASE and REPORT use the signalling channels SCH or STCH.
//!
//! | Primitive | Type | Direction | Routed |
//! | --- | --- | --- | --- |
//! | TMA-CANCEL request | [`TmaCancelReq`] | LLC to MAC | no |
//! | TMA-RELEASE indication | [`TmaReleaseInd`] | MAC to LLC | no |
//! | TMA-REPORT indication | [`TmaReportInd`] | MAC to LLC | yes |
//! | TMA-UNITDATA request | [`TmaUnitdataReq`] | LLC to MAC | yes |
//! | TMA-UNITDATA indication | [`TmaUnitdataInd`] | MAC to LLC | yes |
//!
//! The DATA-IN-BUFFER and MAC-READY signals between LLC and MAC in the MS (clause 20.4.1.2) are
//! not modelled.

use crate::{EndpointId, Todo};
use tetra_core::{BitBuffer, TetraAddress};

use crate::common::tx_receipt::TxReporter;
use crate::lcmc::fields::chan_alloc_req::CmceChanAllocReq;

/// Clause 20.4.1.1.1
/// TMA-CANCEL request: this primitive shall be used to cancel a TMA-UNITDATA
/// request primitive that was submitted by the LLC.
#[derive(Debug, Clone)]
pub struct TmaCancelReq {
    /// Handle to the request to cancel (clause 20.2.4.31).
    pub req_handle: Todo,
}

/// Clause 20.4.1.1.2
/// TMA-RELEASE indication: this primitive may be used when the MAC leaves a
/// channel in order to indicate that the connection on that channel is lost
/// (e.g. to indicate local disconnection of any advanced links on that channel).
#[derive(Debug, Clone)]
pub struct TmaReleaseInd {
    /// Endpoint identifier of the channel that was left.
    pub endpoint_id: EndpointId,
}

/// Clause 22.3.3.1.1 gives some hints on reports in the MS context
///
/// The reports of the TMA-SAP in table 20.7, plus the confirmation of the handle to the request
/// that the LLC procedures expect.
#[derive(Debug, Clone)]
pub enum TmaReport {
    /// Confirm handle to the request
    ///
    /// Not in table 20.7, but used by the LLC procedures (clauses 22.3.2.3 and 22.3.7.1).
    ConfirmHandle,
    /// Aborted, SDU not completely sent: the answer to a TMA-CANCEL request when the TM-SDU was
    /// not completely sent.
    AbortedSduNotCompletelySent,
    /// Aborted, SDU sent at least once: the answer to a TMA-CANCEL request when the TM-SDU was
    /// completely sent at least once.
    AbortedSduSentAtLeastOnce,
    /// MS only. First complete transmission by random access
    FirstCompleteRandomAccess,
    /// MS only. Successful complete transmission by random access
    SuccessRandomAccess,
    /// MS only. Complete transmission by reserved access or stealing
    SuccessReservedOrStealing,
    /// Fragmentation failure.
    FragmentationFailure,
    /// MS only
    ///
    /// Random access failure.
    RandomAccessFailure,
}

/// Clause 20.4.1.1.3
/// TMA-REPORT indication: this primitive shall be used by the MAC to report
/// on the progress or failure of a request procedure. The result of the
/// transfer shall be passed as a report parameter.
#[derive(Debug, Clone)]
pub struct TmaReportInd {
    /// Handle to the request the report is about (clause 20.2.4.31).
    pub req_handle: Todo,
    /// Progress or result of the transfer.
    pub report: TmaReport,
}

/// Clause 20.4.1.1.4
/// TMA-UNITDATA request: this primitive shall be used to request the MAC to
/// transmit a TM-SDU.
#[derive(Debug, Clone)]
pub struct TmaUnitdataReq {
    /// Handle to the request (clause 20.2.4.31).
    pub req_handle: Todo,
    /// The TM-SDU to transmit.
    pub pdu: BitBuffer,
    /// Main address (clause 20.2.4.41): the destination on the downlink, the source on the uplink.
    pub main_address: TetraAddress,
    // pub scrambling_code: u32, // TODO FIXME : according to the spec, should be there, but why do we need to provide this?
    /// Endpoint identifier (clause 20.2.4.22).
    pub endpoint_id: EndpointId,
    // pub pdu_prio: Todo, // optional feature
    /// Whether the MAC may send the TM-SDU by stealing from a traffic channel (clause 20.2.4.64).
    pub stealing_permission: bool,
    /// Subscriber class (clause 20.2.4.67).
    pub subscriber_class: Todo,
    /// Whether to apply air interface encryption (clause 20.2.4.21).
    pub air_interface_encryption: Option<Todo>,
    /// Stealing repeats flag (clause 20.2.4.65).
    pub stealing_repeats_flag: Option<bool>,
    /// Data category (clause 20.2.4.13).
    pub data_category: Option<Todo>,

    // Custom fields for BS stack:
    /// Optional Channel Allocation Request that may be included by CMCE
    pub chan_alloc: Option<CmceChanAllocReq>,
    /// Custom: optional transmit receipt, to track transmission and acknowledgement.
    pub tx_reporter: Option<TxReporter>,
}

/// Clause 20.4.1.1.4
/// TMA-UNITDATA indication: this primitive shall be used by the MAC to deliver
/// a received TM-SDU. This primitive may also be used with no TM-SDU if the
/// MAC needs to inform the higher layers of a channel allocation received
/// without an associated TM-SDU.
#[derive(Debug, Clone)]
pub struct TmaUnitdataInd {
    /// The received TM-SDU, absent for a channel allocation received without one.
    pub pdu: Option<BitBuffer>,
    /// Main address (clause 20.2.4.41): the source on the uplink, the destination on the downlink.
    pub main_address: TetraAddress,
    /// Scrambling code the PDU was received with (clause 20.2.4.62).
    pub scrambling_code: u32,
    /// BS uplink: timeslot (1-4) the PDU was received on (EN 300 392-2 clause 20.2.4.22)
    pub endpoint_id: EndpointId,
    /// New endpoint identifier (clause 20.2.4.45).
    pub new_endpoint_id: Option<EndpointId>,
    /// CSS endpoint identifier (clause 20.2.4.12).
    pub css_endpoint_id: Option<EndpointId>,
    /// Received with air interface encryption (EN 300 392-2 clause 20.2.4.21)
    pub aie_encryption: bool,
    /// Channel change response required (clause 20.2.4.7).
    pub chan_change_response_req: bool,
    /// Channel change handle (clause 20.2.4.6).
    pub chan_change_handle: Option<Todo>,
    /// Channel information (clause 20.2.4.9).
    pub chan_info: Option<Todo>,
}

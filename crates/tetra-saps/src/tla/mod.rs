//! TLA-SAP: addressed signalling and data transfer between the MLE and the LLC, clauses 20.3.1
//! and 20.3.5.1.
//!
//! Each valid address has its own LLC instance. Within it, the link identifier selects the basic
//! link or one of the advanced links (clause 20.3.1):
//!
//! - The **basic link** is connectionless and available whenever the MS is camped on a cell. It
//!   offers acknowledged and unacknowledged transfer of short messages, with fragmentation and an
//!   optional FCS, and carries the general signalling of the CMCE and MM (clause 19.2.2.1).
//! - The **advanced link** is connection oriented and has to be set up first. It adds
//!   segmentation and stronger error control, for example for packet data (clause 19.2.2.2).
//!   Its support is optional for the MS.
//!
//! The LLC sends and receives its PDUs through TMA-UNITDATA (table 20.55). The stack implements
//! the basic link only; the advanced link primitives are empty or have private placeholder
//! fields.
//!
//! | Primitive (table 20.13) | Types | Direction | Routed |
//! | --- | --- | --- | --- |
//! | TL-CANCEL request | [`TlCancelReq`] | MLE to LLC | no |
//! | TL-CONNECT request, indication, response, confirm (advanced link) | [`TlConnectReq`], [`TlConnectInd`], [`TlConnectResp`], [`TlConnectConf`] | both | no |
//! | TL-DATA request, basic link | [`TlaTlDataReqBl`] | MLE to LLC | yes |
//! | TL-DATA indication, basic link | [`TlaTlDataIndBl`] | LLC to MLE | yes |
//! | TL-DATA response, basic link | [`TlDataRespBl`] | MLE to LLC | no |
//! | TL-DATA confirm, basic link | [`TlDataConfBl`] | LLC to MLE | no |
//! | TL-DATA request, indication, confirm, advanced link | [`TlDataReqAl`], [`TlDataIndAl`], [`TlDataConfAl`] | both | no |
//! | TL-DISCONNECT request, indication, confirm (advanced link) | [`TlDisconnectReq`], [`TlDisconnectInd`], [`TlDisconnectConf`] | both | no |
//! | TL-RECEIVE indication (advanced link, BS only) | [`TlReceiveInd`] | LLC to MLE | no |
//! | TL-RECONNECT request, confirm (advanced link) | [`TlReconnectReq`], [`TlReconnectConf`] | both | no |
//! | TL-RELEASE request, indication | [`TlReleaseReq`], [`TlReleaseInd`] | both | no |
//! | TL-REPORT indication | [`TlaTlReportInd`] | LLC to MLE | yes |
//! | TL-UNITDATA request, basic link | [`TlaTlUnitdataReqBl`] | MLE to LLC | yes |
//! | TL-UNITDATA indication, basic link | [`TlaTlUnitdataIndBl`] | LLC to MLE | yes |
//! | TL-UNITDATA confirm (optional), basic link | [`TlUnitdataConfBl`] | LLC to MLE | no |
//! | TL-UNITDATA request, indication, confirm, advanced link | [`TlUnitdataReqAl`], [`TlUnitdataIndAl`], [`TlUnitdataConfAl`] | both | no |
//!
//! The MLE passes signalling that needs the acknowledged service as TL-DATA, which the LLC sends
//! as BL-DATA or BL-ADATA, and other signalling as TL-UNITDATA, which the LLC sends as BL-UDATA
//! (see [`Layer2Service`](crate::Layer2Service)). The FLOW-READY and FLOW-NOT-READY signals of
//! clause 20.3.5.2 are not modelled.

#![allow(unused)]
use crate::{EndpointId, LinkId, Todo};
use tetra_core::{BitBuffer, TetraAddress};

use crate::common::tx_receipt::TxReporter;
use crate::lcmc::fields::chan_alloc_req::CmceChanAllocReq;

/// TL-CANCEL request (clause 20.3.5.1.1): cancels a previous request locally, without sending
/// anything over the air interface.
#[derive(Debug, Clone)]
pub struct TlCancelReq {
    /// Handle to the request to cancel (clause 20.2.4.31).
    pub handle: Todo,
}

/// advanced link
///
/// TL-CONNECT request (clause 20.3.5.1.2): the MLE initiates the establishment of an advanced
/// link with a certain quality of service. It may also reset an established link.
#[derive(Debug, Clone)]
pub struct TlConnectReq {
    // address_type: Todo,
    main_address: Todo,
    scrambling_code: Todo,
    link_id: LinkId,
    endpoint_id: EndpointId,
    pdu_prio: Todo,
    stealing_permission: bool,
    subscriber_class: Todo,
    qos: Todo,
    al_service: Todo,
    air_interface_encryption: Todo,
    req_handle: Todo,
    setup_report: Todo,
}
/// advanced link
///
/// TL-CONNECT indication (clause 20.3.5.1.2): the establishment or reset of an advanced link has
/// been requested.
#[derive(Debug, Clone)]
pub struct TlConnectInd {
    // address_type: Todo,
    main_address: Todo,
    scrambling_code: Todo,
    link_id: LinkId,
    endpoint_id: EndpointId,
    new_endpoint_id: Option<Todo>,
    css_endpoint_id: Option<Todo>,
    qos: Todo,
    al_service: Todo,
    air_interface_encryption: Todo,
    chan_change_resp_req: bool,
    chan_change_handle: Option<Todo>,
    chan_info: Option<Todo>,
    req_handle: Todo,
    setup_report: Todo,
}
/// advanced link
///
/// TL-CONNECT response (clause 20.3.5.1.2): the MLE accepts the establishment or reset of the
/// advanced link, possibly with a lower grade of service.
#[derive(Debug, Clone)]
pub struct TlConnectResp {
    // address_type: Todo,
    main_address: Todo,
    scrambling_code: Todo,
    link_id: LinkId,
    endpoint_id: EndpointId,
    pdu_prio: Todo,
    stealing_permission: bool,
    subscriber_class: Todo,
    qos: Todo,
    al_service: Todo,
    air_interface_encryption: Todo,
    req_handle: Todo,
    setup_report: Todo,
}
/// advanced link
///
/// TL-CONNECT confirm (clause 20.3.5.1.2): the establishment or reset of the advanced link has
/// completed.
#[derive(Debug, Clone)]
pub struct TlConnectConf {
    // address_type: Todo,
    main_address: Todo,
    scrambling_code: Todo,
    link_id: LinkId,
    endpoint_id: EndpointId,
    new_endpoint_id: Option<Todo>,
    css_endpoint_id: Option<Todo>,
    qos: Todo,
    al_service: Todo,
    air_interface_encryption: Todo,
    chan_change_resp_req: bool,
    chan_change_handle: Option<Todo>,
    chan_info: Option<Todo>,
    req_handle: Todo,
    setup_report: Todo,
}

/// advanced link only
///
/// TL-DATA request on the advanced link (clause 20.3.5.1.3).
#[derive(Debug, Clone)]
pub struct TlDataReqAl;
/// TL-DATA indication on the advanced link (clause 20.3.5.1.3).
#[derive(Debug, Clone)]
pub struct TlDataIndAl;
/// TL-DATA confirm on the advanced link (clause 20.3.5.1.3).
#[derive(Debug, Clone)]
pub struct TlDataConfAl;

/// Clause 20.3.5.1.4
/// TL-DATA request: this primitive shall be used by the layer 2 service user to request transmission of a TL-SDU. The
/// TL-SDU will be acknowledged by the peer entity.
#[derive(Debug, Clone)]
pub struct TlaTlDataReqBl {
    // pub address_type: Todo,
    /// Main address (clause 20.2.4.41).
    pub main_address: TetraAddress,
    /// Link identifier (clause 20.2.4.36).
    pub link_id: LinkId,
    /// Endpoint identifier (clause 20.2.4.22).
    pub endpoint_id: EndpointId,
    /// The TL-SDU: the MLE PDU, including the MLE header (clause 20.2.4.70).
    pub tl_sdu: BitBuffer,
    // pub scrambling_code: u32, // TODO FIXME: according to the spec, should be there, but why do we need to provide this?
    // pub pdu_prio: Todo, // Optional feature
    /// Whether the MAC may send the TL-SDU by stealing from a traffic channel (clause 20.2.4.64).
    pub stealing_permission: bool,
    /// Subscriber class (clause 20.2.4.67).
    pub subscriber_class: Todo,
    /// Whether to apply the extended error protection of an FCS (clause 20.2.4.25).
    pub fcs_flag: bool,
    /// Whether to apply air interface encryption (clause 20.2.4.21).
    pub air_interface_encryption: Option<Todo>,
    /// Stealing repeats flag (clause 20.2.4.65).
    pub stealing_repeats_flag: Option<bool>,
    /// Data class information (clause 20.2.4.15).
    pub data_class_info: Option<Todo>,
    /// Handle to the request (clause 20.2.4.31).
    pub req_handle: Todo,
    /// Whether the TL-SDU is eligible for graceful service degradation mode (clause 20.2.4.25a).
    pub graceful_degradation: Option<Todo>,

    // Custom fields for BS stack:
    /// Optional Channel Allocation Request that may be included by CMCE
    pub chan_alloc: Option<CmceChanAllocReq>,

    /// Optional TxReporter that may be included to track transmission and optionally, acknowledgement
    pub tx_reporter: Option<TxReporter>,
}

/// Clause 20.3.5.1.4
/// TL-DATA indication: this primitive shall be used by the layer 2 to deliver the received TL-SDU to the layer 2 service
/// user.
#[derive(Debug, Clone)]
pub struct TlaTlDataIndBl {
    // pub address_type: Todo,
    /// Main address (clause 20.2.4.41).
    pub main_address: TetraAddress,
    /// Link identifier (clause 20.2.4.36).
    pub link_id: LinkId,
    /// BS uplink: timeslot (1-4) the PDU was received on (EN 300 392-2 clause 20.2.4.22)
    pub endpoint_id: EndpointId,
    /// New endpoint identifier (clause 20.2.4.45).
    pub new_endpoint_id: Option<EndpointId>,
    /// CSS endpoint identifier (clause 20.2.4.12).
    pub css_endpoint_id: Option<EndpointId>,
    /// The received TL-SDU (clause 20.2.4.70).
    pub tl_sdu: Option<BitBuffer>,
    /// Scrambling code the PDU was received with (clause 20.2.4.62).
    pub scrambling_code: u32,
    /// Whether the PDU carried an FCS (clause 20.2.4.25).
    pub fcs_flag: bool,
    /// Received with air interface encryption (EN 300 392-2 clause 20.2.4.21)
    pub aie_encryption: bool,
    /// Channel change response required (clause 20.2.4.7).
    pub chan_change_resp_req: bool,
    /// Channel change handle (clause 20.2.4.6).
    pub chan_change_handle: Option<Todo>,
    /// Channel information (clause 20.2.4.9).
    pub chan_info: Option<Todo>,
    /// Handle to the request (clause 20.2.4.31).
    pub req_handle: Todo,
}

/// Clause 20.3.5.1.4
/// TL-DATA response: this primitive shall be used by the layer 2 service user to respond to the previous TL-DATA
/// indication primitive. The TL-DATA response primitive may contain a TL-SDU. That TL-SDU will be sent without an
/// explicit acknowledgement from the peer entity.
#[derive(Debug, Clone)]
pub struct TlDataRespBl {
    // pub address_type: Todo,
    /// Main address (clause 20.2.4.41).
    pub main_address: TetraAddress,
    /// Link identifier (clause 20.2.4.36).
    pub link_id: LinkId,
    /// Endpoint identifier (clause 20.2.4.22).
    pub endpoint_id: EndpointId,
    /// The TL-SDU to send with the acknowledgement (clause 20.2.4.70).
    pub tl_sdu: BitBuffer,
    /// Scrambling code (clause 20.2.4.62).
    pub scrambling_code: Todo,
    /// PDU priority (clause 20.2.4.52).
    pub pdu_prio: Todo,
    /// Whether the MAC may send the TL-SDU by stealing from a traffic channel (clause 20.2.4.64).
    pub stealing_permission: bool,
    /// Subscriber class (clause 20.2.4.67).
    pub subscriber_class: Todo,
    /// Whether to apply the extended error protection of an FCS (clause 20.2.4.25).
    pub fcs_flag: bool,
    /// Whether to apply air interface encryption (clause 20.2.4.21).
    pub aie_enabled: Todo,
    /// Stealing repeats flag (clause 20.2.4.65).
    pub stealing_repeats_flag: Option<bool>,
    /// Data class information (clause 20.2.4.15).
    pub data_class_info: Option<Todo>,
    /// Handle to the request (clause 20.2.4.31).
    pub req_handle: Todo,
}

/// Clause 20.3.5.1.4
/// TL-DATA confirm: this primitive shall be used by the layer 2 to inform the layer 2 service user that it has completed
/// successfully the transmission of the requested TL-SDU. Depending on the availability of the response primitive at the
/// peer entity before transmission of the acknowledgement, the confirm primitive may or may not carry a TL-SDU.
#[derive(Debug, Clone)]
pub struct TlDataConfBl {
    // pub address_type: Todo,
    /// Main address (clause 20.2.4.41).
    pub main_address: TetraAddress,
    /// Link identifier (clause 20.2.4.36).
    pub link_id: LinkId,
    /// Endpoint identifier (clause 20.2.4.22).
    pub endpoint_id: EndpointId,
    /// New endpoint identifier (clause 20.2.4.45).
    pub new_endpoint_id: Option<Todo>,
    /// CSS endpoint identifier (clause 20.2.4.12).
    pub css_endpoint_id: Option<Todo>,
    /// TL-SDU that the peer sent with its acknowledgement, if any (clause 20.2.4.70).
    pub tl_sdu: Option<BitBuffer>,
    /// Scrambling code (clause 20.2.4.62).
    pub scrambling_code: Todo,
    /// Whether the PDU carried an FCS (clause 20.2.4.25).
    pub fcs_flag: bool,
    /// Whether the PDU was received with air interface encryption (clause 20.2.4.21).
    pub air_interface_encryption: Todo,
    /// Channel change response required (clause 20.2.4.7).
    pub chan_change_resp_req: bool,
    /// Channel change handle (clause 20.2.4.6).
    pub chan_change_handle: Option<Todo>,
    /// Channel information (clause 20.2.4.9).
    pub chan_info: Option<Todo>,
    /// Handle to the request (clause 20.2.4.31).
    pub req_handle: Todo,
    /// Report (clause 20.2.4.57).
    pub report: Todo,
}

/// Advanced link only
///
/// TL-DISCONNECT request (clause 20.3.5.1.5): disconnects an advanced link.
#[derive(Debug, Clone)]
pub struct TlDisconnectReq;
/// Advanced link only
///
/// TL-DISCONNECT indication (clause 20.3.5.1.5).
#[derive(Debug, Clone)]
pub struct TlDisconnectInd;
/// Advanced link only
///
/// TL-DISCONNECT confirm (clause 20.3.5.1.5).
#[derive(Debug, Clone)]
pub struct TlDisconnectConf;

/// advanced link, BS only
///
/// TL-RECEIVE indication (clause 20.3.5.1.5a): the reception of a TL-SDU has started or is
/// ongoing.
#[derive(Debug, Clone)]
pub struct TlReceiveInd;

// advanced link
/// TL-RELEASE request (clause 20.3.5.1.7): disconnects an advanced link locally, when the
/// disconnection is recognized by the MLE and the LLC might no longer be able to disconnect with
/// the peer entity.
#[derive(Debug, Clone)]
pub struct TlReleaseReq {
    // pub address_type: Todo,
    /// Main address (clause 20.2.4.41).
    pub main_address: TetraAddress,
    /// Link identifier of the advanced link (clause 20.2.4.36).
    pub link_id: LinkId,
}
/// TL-RELEASE indication (clause 20.3.5.1.7): an advanced link was disconnected locally, for
/// example because the MAC indicated that the connection on its channel was lost.
#[derive(Debug, Clone)]
pub struct TlReleaseInd {
    // pub address_type: Todo,
    /// Main address (clause 20.2.4.41).
    pub main_address: TetraAddress,
    /// Link identifier (clause 20.2.4.36).
    pub link_id: Option<Todo>,
    /// Endpoint identifier (clause 20.2.4.22).
    pub endpoint_id: EndpointId,
}

/// advanced link
///
/// TL-RECONNECT request (clause 20.3.5.1.6): after a cell reselection, the MS reconnects an
/// advanced link that it used in the previous cell.
#[derive(Debug, Clone)]
pub struct TlReconnectReq;
/// advanced link
///
/// TL-RECONNECT confirm (clause 20.3.5.1.6): the reconnection of the advanced link succeeded.
#[derive(Debug, Clone)]
pub struct TlReconnectConf;

// pub enum TlaReport {
//     /// Confirm handle to the request
//     ConfirmHandle,

// }

/// TL-REPORT indication (clause 20.3.5.1.8): reports the progress or failure of a request, or an
/// unrecoverable error. It also indicates a channel change command received without an SDU
/// that the MAC cannot decide on by itself.
#[derive(Debug, Clone)]
pub struct TlaTlReportInd {
    /// Handle to the request the report is about (clause 20.2.4.31).
    pub req_handle: Option<Todo>,
    /// Report (clause 20.2.4.57).
    pub report: Todo,
    /// Channel change response required (clause 20.2.4.7).
    pub chan_change_resp_req: Option<bool>,
    /// Channel change handle (clause 20.2.4.6).
    pub chan_change_handle: Option<Todo>,
    /// Channel information (clause 20.2.4.9).
    pub chan_info: Option<Todo>,
    /// Endpoint identifier (clause 20.2.4.22).
    pub endpoint_id: Option<Todo>,
}

/// Clause 20.3.5.1.9
/// TL-UNITDATA request: this primitive shall be used in the unacknowledged data transfer service by the layer 2
/// service user to request layer 2 to transmit a TL-SDU.
#[derive(Debug, Clone)]
pub struct TlaTlUnitdataReqBl {
    // pub address_type: Todo,
    /// Main address (clause 20.2.4.41).
    pub main_address: TetraAddress,
    /// Link identifier (clause 20.2.4.36).
    pub link_id: LinkId,
    /// Endpoint identifier (clause 20.2.4.22).
    pub endpoint_id: EndpointId,
    /// The TL-SDU: the MLE PDU, including the MLE header (clause 20.2.4.70).
    pub tl_sdu: BitBuffer,
    // pub scrambling_code: Todo, // TODO FIXME reintroduce in MLE for sysinfo/sync
    // pub pdu_prio: Todo,
    /// Whether the MAC may send the TL-SDU by stealing from a traffic channel (clause 20.2.4.64).
    pub stealing_permission: bool,
    /// Subscriber class (clause 20.2.4.67).
    pub subscriber_class: Todo,
    /// Whether to apply the extended error protection of an FCS (clause 20.2.4.25).
    pub fcs_flag: bool,
    /// Whether to apply air interface encryption (clause 20.2.4.21).
    pub air_interface_encryption: Option<Todo>,
    // pub data_prio: Todo,
    /// Whether the TL-SDU contains packet data from the SNDCP (clause 20.2.4.50).
    pub packet_data_flag: bool,
    /// Number of repetitions of the TL-SDU (clause 20.2.4.48).
    pub n_tlsdu_repeats: u8, // TODO check data type and purpose
    // pub scheduled_data_status: Todo,
    // pub max_schedule_interval: Option<Todo>,
    /// Data class information (clause 20.2.4.15).
    pub data_class_info: Option<Todo>,
    /// Handle to the request (clause 20.2.4.31).
    pub req_handle: Todo,

    // Custom fields for BS stack:
    /// Optional Channel Allocation Request that may be included by CMCE
    pub chan_alloc: Option<CmceChanAllocReq>,

    /// Optional TxReporter that may be included to track transmission and optionally, acknowledgement
    pub tx_reporter: Option<TxReporter>,
}

/// Clause 20.3.5.1.9
/// TL-UNITDATA indication: this primitive shall be used in the unacknowledged data transfer service to deliver
/// the received TL-SDU to the layer 2 service user.
#[derive(Debug, Clone)]
pub struct TlaTlUnitdataIndBl {
    // pub address_type: Todo,
    /// Main address (clause 20.2.4.41).
    pub main_address: TetraAddress,
    /// Link identifier (clause 20.2.4.36).
    pub link_id: LinkId,
    /// BS uplink: timeslot (1-4) the PDU was received on (EN 300 392-2 clause 20.2.4.22)
    pub endpoint_id: EndpointId,
    /// New endpoint identifier (clause 20.2.4.45).
    pub new_endpoint_id: Option<EndpointId>,
    /// CSS endpoint identifier (clause 20.2.4.12).
    pub css_endpoint_id: Option<EndpointId>,
    /// The received TL-SDU (clause 20.2.4.70).
    pub tl_sdu: Option<BitBuffer>,
    /// Scrambling code the PDU was received with (clause 20.2.4.62).
    pub scrambling_code: u32,
    /// Whether the PDU carried an FCS (clause 20.2.4.25).
    pub fcs_flag: bool,
    /// Received with air interface encryption (EN 300 392-2 clause 20.2.4.21)
    pub aie_encryption: bool,
    /// Channel change response required (clause 20.2.4.7).
    pub chan_change_resp_req: bool,
    /// Channel change handle (clause 20.2.4.6).
    pub chan_change_handle: Option<Todo>,
    /// Channel information (clause 20.2.4.9).
    pub chan_info: Option<Todo>,
    /// Report (clause 20.2.4.57).
    pub report: Option<Todo>,
}

/// Clause 20.3.5.1.9, optional
/// TL-UNITDATA confirm: this primitive may be used in the unacknowledged data transfer service to indicate
/// completion of sending of the requested TL-SDU.
#[derive(Debug, Clone)]
pub struct TlUnitdataConfBl {
    // pub address_type: Todo,
    /// Main address (clause 20.2.4.41).
    pub main_address: TetraAddress,
    /// Link identifier (clause 20.2.4.36).
    pub link_id: LinkId,
    /// Endpoint identifier (clause 20.2.4.22).
    pub endpoint_id: EndpointId,
    /// Handle to the request (clause 20.2.4.31).
    pub req_handle: Todo,
    /// Report (clause 20.2.4.57).
    pub report: Option<Todo>,
}

/// Advanced link
///
/// TL-UNITDATA request on the advanced link (clause 20.3.5.1.9).
#[derive(Debug, Clone)]
pub struct TlUnitdataReqAl;
/// Advanced link
///
/// TL-UNITDATA indication on the advanced link (clause 20.3.5.1.9).
#[derive(Debug, Clone)]
pub struct TlUnitdataIndAl;
/// Advanced link, optional?
///
/// TL-UNITDATA confirm on the advanced link (clause 20.3.5.1.9), which the standard marks as
/// optional (table 20.13).
#[derive(Debug, Clone)]
pub struct TlUnitdataConfAl;

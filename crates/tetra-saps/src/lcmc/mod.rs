//! LCMC-SAP: the services of the MLE to the circuit mode control entity (CMCE), clauses 17.3.3
//! and 17.3.4.
//!
//! The CMCE uses the LCMC-SAP to exchange its PDUs with the peer CMCE, and to pass inter-layer
//! management information about circuit mode calls to the lower layers, for example whether
//! transmission is granted and which type of traffic channel is used. The MLE tells the CMCE
//! through it whether the communication resources are available (figure 17.4). Requests go from
//! the CMCE to the MLE, indications and confirms from the MLE to the CMCE.
//!
//! | Primitive (table 17.3) | Types | Routed |
//! | --- | --- | --- |
//! | MLE-ACTIVITY request | [`LcmcMleActivityReq`] | no |
//! | MLE-BREAK indication | [`LcmcMleBreakInd`] | no |
//! | MLE-BUSY indication | [`LcmcMleBusyInd`] | no |
//! | MLE-CANCEL request | [`LcmcMleCancelReq`] | no |
//! | MLE-CLOSE indication | [`LcmcMleCloseInd`] | no |
//! | MLE-CONFIGURE request, indication | [`LcmcMleConfigureReq`], [`LcmcMleConfigureInd`] | no |
//! | MLE-DISABLE indication | [`LcmcMleDisableInd`] | no |
//! | MLE-ENABLE indication | [`LcmcMleEnableInd`] | no |
//! | MLE-IDENTITIES request | [`LcmcMleIdentitiesReq`] | no |
//! | MLE-IDLE indication | [`LcmcMleIdleInd`] | no |
//! | MLE-INFO indication | [`LcmcMleInfoInd`] | no |
//! | MLE-OPEN indication | [`LcmcMleOpenInd`] | no |
//! | MLE-REOPEN indication | [`LcmcMleReopenInd`] | no |
//! | MLE-REPORT indication | [`LcmcMleReportInd`] | no |
//! | MLE-RESTORE request, confirm | [`LcmcMleRestoreReq`], [`LcmcMleRestoreConf`] | no |
//! | MLE-RESUME indication | [`LcmcMleResumeInd`] | no |
//! | MLE-UNITDATA request | [`LcmcMleUnitdataReq`] | yes |
//! | MLE-UNITDATA indication | [`LcmcMleUnitdataInd`] | yes |
//!
//! Custom fields on [`LcmcMleUnitdataReq`] let the BS CMCE request a channel allocation that the
//! MAC sends with the PDU ([`fields::chan_alloc_req::CmceChanAllocReq`]), and track the
//! transmission ([`TxReporter`]).

use tetra_core::{BitBuffer, TetraAddress};

use crate::common::tx_receipt::TxReporter;
use crate::{
    EndpointId, Layer2Service, LinkId, MleHandle, Todo, control::enums::circuit_mode_type::CircuitModeType,
    lcmc::fields::chan_alloc_req::CmceChanAllocReq,
};

pub mod enums;
pub mod fields;

// Clause 17.3.3 Service state diagram for the LCMC-SAP (MLE-CMCE)

/// MLE-ACTIVITY request: this primitive shall be used by the CMCE to inform the MLE of the state of any circuit
/// mode call(s).
#[derive(Debug, Clone)]
pub struct LcmcMleActivityReq {
    /// Call state: idle, or a group or individual call with or without transmit permission.
    pub call_state: Todo,
}

/// MLE-BREAK indication: this primitive shall be used by the MLE to inform the CMCE that access to the
/// communication resources is temporarily unavailable and that the data transfer service cannot be used. In the graceful
/// service degradation mode this primitive indicates which services can access communication resources.
#[derive(Debug, Clone)]
pub struct LcmcMleBreakInd {
    /// Services permitted in MS graceful service degradation mode.
    pub permitted_services_in_ms_graceful_service_degradation_mode: Todo,
}

/// MLE-BUSY indication: this shall be used by the MLE to inform the CMCE that a MM protocol exchange is in
/// progress.
#[derive(Debug, Clone)]
pub struct LcmcMleBusyInd {}

/// MLE-CANCEL request: this primitive shall be used by the CMCE to delete a previous request issued but not yet
/// transmitted. The ability to cancel is removed when an MLE-REPORT indication is received indicating transmission
/// of the CMCE PDU.
#[derive(Debug, Clone)]
pub struct LcmcMleCancelReq {
    /// Handle of the request to cancel.
    pub handle: Todo,
}

/// MLE-CLOSE indication: this primitive shall be used by the MLE to indicate to the CMCE that access to the
/// communications resources has been removed and that data transfer service cannot be used.
#[derive(Debug, Clone)]
pub struct LcmcMleCloseInd {}

/// MLE-CONFIGURE request: this primitive shall be used to pass inter layer management information relating to
/// circuit mode calls, e.g. whether Tx grant has been given, type of traffic, etc.
/// Contents not fully standardized.
#[derive(Debug, Clone)]
pub struct LcmcMleConfigureReq {
    /// Endpoint identifier (clause 20.2.4.22).
    pub endpoint_id: EndpointId,
    /// Channel change accepted (clause 20.2.4.5).
    pub chan_change_accepted: Option<bool>,
    /// Channel change handle (clause 20.2.4.6).
    pub chan_change_handle: Todo,
    /// Call release (clause 20.2.4.3).
    pub call_release: Option<Todo>,
    /// Encryption flag: whether the circuit mode traffic is end-to-end encrypted.
    pub etee_encryption_flag: bool,
    /// Circuit mode type: the traffic channel type and interleaving depth.
    pub circuit_mode_type: CircuitModeType,
    /// Temporary GSSI to add.
    pub add_temp_gssi: Option<Todo>,
    /// Temporary GSSI to delete.
    pub del_temp_gssi: Option<Todo>,

    // These three fields are related. Only four valid combos (14.5.1.4.0):
    /// switch_u_plane      tx_grant    simplex_duplex
    /// 1                   1           simplex         MS is authorized to transmit traffic
    /// 1                   0           simplex         MS is authorized to receive traffic
    /// 0                   1           duplex          MS is authorized to transmit and receive traffic.
    /// 0                   _           _               withdraws previous authorization to transmit and/or receive traffic
    pub simplex_duplex: bool,
    /// Whether lower mac is allowed to transmit. See also tx_grant, simplex_duplex, switch_u_plane
    pub tx_grant: bool,
    /// True to switch lower layers to U-plane operation mode
    pub switch_u_plane: bool,
}

/// MLE-CONFIGURE indication: this primitive shall be used to pass inter layer management information relating to
/// circuit mode calls and packet data conflicts.
#[derive(Debug, Clone)]
pub struct LcmcMleConfigureInd {
    /// Endpoint identifier (clause 20.2.4.22).
    pub endpoint_id: EndpointId,
    /// Channel change response required (clause 20.2.4.7).
    pub chan_change_responce_required: bool,
    /// Channel change handle (clause 20.2.4.6).
    pub chan_change_handle: Todo,
    /// Reason: reception or transmission stopped, usage marker mismatch, or loss or recovery of
    /// radio resources.
    pub reason_for_config_indication: Todo,
    /// Endpoint identifier of the conflicting radio resource.
    pub conflicting_endpoint_id: EndpointId,
}

/// MLE-DISABLE indication: this primitive shall be used by the MLE entity to instruct the CMCE entity to enter the
/// temporarily disabled state.
#[derive(Debug, Clone)]
pub struct LcmcMleDisableInd {
    /// Services permitted in the temporarily disabled state.
    pub permitted_services_in_temp_disabled_mode: Todo,
}

/// MLE-ENABLE indication: this primitive shall be used by the MLE entity to instruct the CMCE entity to recover from
/// the tamporarily \[sic\] disabled state.
#[derive(Debug, Clone)]
pub struct LcmcMleEnableInd {}

/// MLE-IDENTITIES request: this primitive shall be used by the CMCE to inform the MLE and layer 2 of a change to
/// the list of group identities.
#[derive(Debug, Clone)]
pub struct LcmcMleIdentitiesReq {
    /// List of GSSIs.
    pub gssi_list: Vec<Todo>,
}

/// MLE-IDLE indication: this shall be used by the MLE to inform the CMCE that a MM protocol exchange has
/// completed.
#[derive(Debug, Clone)]
pub struct LcmcMleIdleInd {}

/// MLE-INFO indication: this primitive shall be used by MLE to inform the CMCE of a change in system broadcast
/// parameters, to indicate whether there is any match between the subscriber class being broadcast by the SwMI and the
/// subscriber class of the MS, and to indicate if the present cell is a permitted cell.
#[derive(Debug, Clone)]
pub struct LcmcMleInfoInd {
    /// Broadcast information from the SYNC and SYSINFO PDUs.
    pub broadcast_params: Todo,
    /// Whether the broadcast subscriber class matches that of the MS.
    pub subscriber_class_match: Todo,
    /// Whether the present cell is a permitted cell.
    pub permitted_cell_info: Todo,
}

/// MLE-OPEN indication: this primitive shall be used by the MLE to inform the CMCE that it has access to the
/// communication resources and that the data transfer service can be used.
#[derive(Debug, Clone)]
pub struct LcmcMleOpenInd {
    /// Mobile country code of the current network.
    pub mcc: Todo, // current network
    /// Mobile network code of the current network.
    pub mnc: Todo, // current network
}

/// MLE-REOPEN indication: this primitive shall be used by the MLE to inform the CMCE that access to the
/// communication resources is once again available. MLE-REOPEN indication indicates the failure of current call
/// restoration to CMCE but does not prevent CMCE from restoring other circuit-mode calls. The data transfer service can
/// now be used.
#[derive(Debug, Clone)]
pub struct LcmcMleReopenInd {}

/// MLE-REPORT indication: this shall be used by the MLE to report on the completion of an MLE-UNITDATA
/// request procedure. The result of the transfer attempt shall be passed as a parameter.
#[derive(Debug, Clone)]
pub struct LcmcMleReportInd {
    /// Handle: a local SDU identifier.
    pub handle: Todo,
    /// Transfer result.
    pub transfer_result: Todo,
    /// Channel change response required (clause 20.2.4.7).
    pub channel_change_response_required: bool,
    /// Channel change handle (clause 20.2.4.6).
    pub channel_change_handle: Todo,
}

/// MLE-RESTORE request: this primitive shall be used by the CMCE to restore a call after a successful cell reselection
#[derive(Debug, Clone)]
pub struct LcmcMleRestoreReq {
    /// The CMCE PDU to send.
    pub sdu: Todo,
    /// Handle: a local SDU identifier.
    pub handle: Todo,
    /// Layer 2 service to use.
    pub layer2service: Layer2Service,
    /// PDU priority (clause 20.2.4.52).
    pub pdu_prio: Todo,
    /// Whether the MAC may steal from a traffic channel (clause 20.2.4.64).
    pub stealing_permission: bool,
    /// Stealing repeats flag (clause 20.2.4.65).
    pub stealing_repeats_flag: bool,
}

/// MLE-RESTORE confirm: this primitive indicates the success or failure of call restoration to the CMCE as a result of
/// a previously issued MLE-RESTORE request.
#[derive(Debug, Clone)]
pub struct LcmcMleRestoreConf {
    /// The received CMCE PDU.
    pub sdu: Todo,
    /// Handle: a local SDU identifier.
    pub handle: Todo,
}

/// MLE-RESUME indication: this primitive shall be used by the MLE to inform the CMCE that access to the
/// communication resources is once again available. The data transfer service can now be used and the CMCE may
/// attempt to restore any circuit mode calls.
#[derive(Debug, Clone)]
pub struct LcmcMleResumeInd {
    /// Mobile country code of the current network.
    pub mcc: Todo, // current network
    /// Mobile network code of the current network.
    pub mnc: Todo, // current network
}

/// MLE-UNITDATA request: this primitive shall be used by the CMCE to send unconfirmed data to a peer entity on the
/// TETRA infrastructure side. Parameter indicates which layer 2 service is required.
#[derive(Debug, Clone)]
pub struct LcmcMleUnitdataReq {
    /// The CMCE PDU. The MLE adds the MLE protocol discriminator.
    pub sdu: BitBuffer,
    /// Handle: a local SDU identifier.
    pub handle: MleHandle,
    /// Endpoint identifier (clause 20.2.4.22).
    pub endpoint_id: EndpointId,
    /// Link identifier (clause 20.2.4.36).
    pub link_id: LinkId,
    /// Layer 2 service to use.
    pub layer2service: Layer2Service,
    /// PDU priority (clause 20.2.4.52).
    pub pdu_prio: Todo,
    /// Quality of service for layer 2.
    pub layer2_qos: Todo,
    /// Whether the MAC may steal from a traffic channel (clause 20.2.4.64).
    pub stealing_permission: bool,
    /// Stealing repeats flag (clause 20.2.4.65).
    pub stealing_repeats_flag: bool,
    // We use this to indicate it may be retransmitted
    // This may differ from what ETSI envisioned
    // pub eligible_for_graceful_degradation: bool,
    /// Custom field to allow for creating circuits
    ///
    /// The PDU is sent to this address.
    pub main_address: TetraAddress,
    /// Custom: optional channel allocation request that the MAC sends with the PDU.
    pub chan_alloc: Option<CmceChanAllocReq>,
    // Transmit 4 times (if capacity allows)
    // pub redundant_transmission: u8,
    /// Custom: optional transmit receipt, to track transmission and acknowledgement.
    pub tx_reporter: Option<TxReporter>,
}

/// MLE-UNITDATA indication: this primitive shall be used by the MLE to pass to the CMCE entity data which has
/// been received from a peer entity on the TETRA infrastructure side.
#[derive(Debug, Clone)]
pub struct LcmcMleUnitdataInd {
    /// The received CMCE PDU. The BS MLE passes the buffer positioned after the MLE protocol
    /// discriminator.
    pub sdu: BitBuffer,
    /// Handle: a local SDU identifier.
    pub handle: MleHandle,
    /// BS uplink: timeslot (1-4) the PDU was received on (EN 300 392-2 clause 20.2.4.22)
    pub endpoint_id: EndpointId,
    /// Link identifier (clause 20.2.4.36).
    pub link_id: LinkId,
    /// Address the PDU was received with.
    pub received_tetra_address: TetraAddress, // ITSI/GTSI
    /// Channel change response required (clause 20.2.4.7).
    pub chan_change_resp_req: bool,
    /// Channel change handle (clause 20.2.4.6).
    pub chan_change_handle: Option<Todo>,
    /// Custom: received with air interface encryption, as reported by layer 2
    pub aie_encryption: bool,
}

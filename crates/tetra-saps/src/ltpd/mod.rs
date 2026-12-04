//! LTPD-SAP: the services of the MLE to the subnetwork dependent convergence protocol (SNDCP),
//! clauses 17.3.5 and 17.3.6.
//!
//! The SNDCP uses the LTPD-SAP for packet data. Besides data transfer on the basic link, it
//! sets up, resets, reconnects and disconnects advanced links with a requested quality of
//! service (MLE-CONNECT, MLE-RECONNECT, MLE-DISCONNECT and MLE-RELEASE). The LTPD-SAP may serve
//! several SNDCP instances, each for a different TSI family (clause 17.2). Requests and responses
//! go from the SNDCP to the MLE, indications and confirms from the MLE to the SNDCP. The stack's
//! SNDCP is a placeholder, and [`Sap::TlpdSap`](crate::Sap::TlpdSap) identifies this SAP.
//!
//! | Primitive (table 17.4) | Types | Routed |
//! | --- | --- | --- |
//! | MLE-ACTIVITY request | [`LtpdMleActivityReq`] | no |
//! | MLE-BREAK indication | [`LtpdMleBreakInd`] | no |
//! | MLE-BUSY indication | [`LtpdMleBusyInd`] | no |
//! | MLE-CANCEL request | [`LtpdMleCancelReq`] | no |
//! | MLE-CLOSE indication | [`LtpdMleCloseInd`] | no |
//! | MLE-CONFIGURE request, indication | [`LtpdMleConfigureReq`], [`LtpdMleConfigureInd`] | no |
//! | MLE-CONNECT request, indication, response, confirm | [`LtpdMleConnectReq`], [`LtpdMleConnectInd`], [`LtpdMleConnectResp`], [`LtpdMleConnectConfirm`] | no |
//! | MLE-DISABLE indication | [`LtpdMleDisableInd`] | no |
//! | MLE-DISCONNECT request, indication | [`LtpdMleDisconnectReq`], [`LtpdMleDisconnectInd`] | no |
//! | MLE-ENABLE indication | [`LtpdMleEnableInd`] | no |
//! | MLE-IDLE indication | [`LtpdMleIdleInd`] | no |
//! | MLE-INFO indication | [`LtpdMleInfoInd`] | no |
//! | MLE-OPEN indication | [`LtpdMleOpenInd`] | no |
//! | MLE-RECEIVE indication | [`LtpdMleReceiveInd`] | no |
//! | MLE-RECONNECT request, confirm, indication | [`LtpdMleReconnectReq`], [`LtpdMleReconnectConfirm`], [`LtpdMleReconnectInd`] | no |
//! | MLE-RELEASE request | [`LtpdMleReleaseReq`] | no |
//! | MLE-REPORT indication | [`LtpdMleReportInd`] | no |
//! | MLE-RESUME indication | [`LtpdMleResumeInd`] | no |
//! | MLE-UNITDATA request | [`LtpdMleUnitdataReq`] | no |
//! | MLE-UNITDATA indication | [`LtpdMleUnitdataInd`] | yes |

// Clause 17.3.5 Service state diagram for the LTPD-SAP (MLE-SNDCP)

#![allow(unused)]
use crate::{EndpointId, Layer2Service, LinkId, Todo};
use tetra_core::{BitBuffer, TetraAddress};

/// MLE-ACTIVITY request: the SNDCP tells the MLE when the MS has to stay alive and when sleeping
/// is permitted, during MS initiated signalling exchanges.
#[derive(Debug, Clone)]
pub struct LtpdMleActivityReq {
    /// Sleep mode: true if sleeping is permitted, false to stay alive.
    pub sleep_mode: bool,
}

/// MLE-BREAK indication: the resources needed for communication are temporarily unavailable,
/// because of a lower layer failure or an MLE controlled cell change.
#[derive(Debug, Clone)]
pub struct LtpdMleBreakInd {}

/// MLE-BUSY indication: an MM protocol exchange is in progress.
#[derive(Debug, Clone)]
pub struct LtpdMleBusyInd {}

/// MLE-CANCEL request: deletes a previous request that was issued but not yet transmitted.
#[derive(Debug, Clone)]
pub struct LtpdMleCancelReq {
    /// Handle of the request to cancel.
    pub handle: Todo,
}

/// MLE-CLOSE indication: access to the communication resources has been removed, and the SNDCP
/// may not communicate with its peer.
#[derive(Debug, Clone)]
pub struct LtpdMleCloseInd {}

/// MLE-CONFIGURE request: passes inter-layer management information relating to packet data.
#[derive(Debug, Clone)]
pub struct LtpdMleConfigureReq {
    /// Channel change accepted (clause 20.2.4.5).
    pub chan_change_accepted: bool,
    /// Channel change handle (clause 20.2.4.6).
    pub chan_change_handle: Todo,
    /// Call release (clause 20.2.4.3).
    pub call_release: Todo,
    /// Endpoint identifier (clause 20.2.4.22).
    pub endpoint_id: EndpointId,
    /// Encryption flag.
    pub etee_encryption_flag: bool,
    /// MS default data priority (clause 20.2.4.44).
    pub ms_default_data_prio: Todo,
    /// Layer 2 data priority lifetime (clause 20.2.4.32).
    pub layer2_data_prio_lifetime: Todo,
    /// Layer 2 data priority signalling delay (clause 20.2.4.33).
    pub layer2_data_prio_signalling_delay: Todo,
    /// Data priority random access delay factor (clause 20.2.4.17).
    pub data_prio_random_access_delay_factor: Todo,
    /// Data class information (clause 20.2.4.15).
    pub data_class_info: Todo,
    /// Schedule repetition information (clause 20.2.4.61).
    pub schedule_repetition_info: Todo,
    /// SNDCP status: idle, standing-by or ready.
    pub sndcp_status: Todo,
}

/// MLE-CONFIGURE indication: passes inter-layer management information relating to circuit mode
/// calls and packet data conflicts.
#[derive(Debug, Clone)]
pub struct LtpdMleConfigureInd {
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

/// MLE-CONNECT request: conveys the quality of service for setting up an advanced link, or
/// triggers a reset of the advanced link. It also cancels requests not yet transmitted.
#[derive(Debug, Clone)]
pub struct LtpdMleConnectReq {
    /// Address (ISSI, ASSI or USSI).
    pub address: Todo,
    /// Endpoint identifier (clause 20.2.4.22).
    pub endpoint_id: EndpointId,
    /// Link identifier (clause 20.2.4.36).
    pub link_id: LinkId,
    /// Reservation information: the amount of data available for sending.
    pub reservation_info: Todo,
    /// PDU priority (clause 20.2.4.52).
    pub pdu_prio: Todo,
    /// Quality of service for layer 2.
    pub layer2_qos: Todo,
    /// Encryption flag.
    pub etee_encryption_flag: bool,
    /// Set-up report (clause 20.2.4.63).
    pub setup_report: Todo,
}

/// MLE-CONNECT indication: the establishment of an advanced link, or the reset of the current
/// one, has been requested.
#[derive(Debug, Clone)]
pub struct LtpdMleConnectInd {
    /// Address (ISSI, ASSI or USSI).
    pub address: Todo,
    /// Endpoint identifier (clause 20.2.4.22).
    pub endpoint_id: EndpointId,
    /// New endpoint identifier (clause 20.2.4.45).
    pub new_endpoint_id: EndpointId,
    /// Link identifier (clause 20.2.4.36).
    pub link_id: LinkId,
    /// Quality of service for layer 2.
    pub layer2_qos: Todo,
    /// Encryption flag.
    pub etee_encryption_flag: bool,
    /// Channel change response required (clause 20.2.4.7).
    pub chan_change_resp_req: bool,
    /// Channel change handle (clause 20.2.4.6).
    pub chan_change_handle: Option<Todo>,
    /// Set-up report (clause 20.2.4.63).
    pub setup_report: Todo,
}

/// MLE-CONNECT response: the SNDCP accepts the establishment or reset of the advanced link,
/// possibly with a lower grade of service.
#[derive(Debug, Clone)]
pub struct LtpdMleConnectResp {
    /// Address (ISSI, ASSI or USSI).
    pub address: Todo,
    /// Endpoint identifier (clause 20.2.4.22).
    pub endpoint_id: EndpointId,
    /// Link identifier (clause 20.2.4.36).
    pub link_id: LinkId,
    /// PDU priority (clause 20.2.4.52).
    pub pdu_prio: Todo,
    /// Whether the MAC may steal from a traffic channel (clause 20.2.4.64).
    pub stealing_permission: bool,
    /// Quality of service for layer 2.
    pub layer2_qos: Todo,
    /// Encryption flag.
    pub etee_encryption_flag: bool,
    /// Set-up report (clause 20.2.4.63).
    pub setup_report: Todo,
}

/// MLE-CONNECT confirm: the establishment or reset of the advanced link has completed, with the
/// quality of service indicated.
#[derive(Debug, Clone)]
pub struct LtpdMleConnectConfirm {
    /// Address (ISSI, ASSI or USSI).
    pub address: Todo,
    /// Endpoint identifier (clause 20.2.4.22).
    pub endpoint_id: EndpointId,
    /// Link identifier (clause 20.2.4.36).
    pub link_id: LinkId,
    /// Quality of service for layer 2.
    pub layer2_qos: Todo,
    /// Encryption flag.
    pub etee_encryption_flag: bool,
    /// Channel change response required (clause 20.2.4.7).
    pub channel_change_resp_req: bool,
    /// Channel change handle (clause 20.2.4.6).
    pub channel_change_handle: Todo,
    /// Set-up report (clause 20.2.4.63).
    pub setup_report: Todo,
}

/// MLE-DISABLE indication: the SNDCP enters the temporarily disabled state.
#[derive(Debug, Clone)]
pub struct LtpdMleDisableInd {
    /// Services permitted in the temporarily disabled state.
    pub permitted_services_in_temp_disabled_mode: Todo,
}

/// MLE-DISCONNECT request: disconnects the advanced link. It also cancels requests not yet
/// transmitted.
#[derive(Debug, Clone)]
pub struct LtpdMleDisconnectReq {
    /// Endpoint identifier (clause 20.2.4.22).
    pub endpoint_id: EndpointId,
    /// Link identifier (clause 20.2.4.36).
    pub link_id: LinkId,
    /// PDU priority (clause 20.2.4.52).
    pub pdu_prio: Todo,
    /// Encryption flag.
    pub etee_encryption_flag: bool,
    /// Report (clause 20.2.4.57).
    pub report: Todo,
}

/// MLE-DISCONNECT indication: the advanced link was disconnected, for any reason.
#[derive(Debug, Clone)]
pub struct LtpdMleDisconnectInd {
    /// Endpoint identifier (clause 20.2.4.22).
    pub endpoint_id: EndpointId,
    /// New endpoint identifier (clause 20.2.4.45).
    pub new_endpoint_id: EndpointId,
    /// Link identifier (clause 20.2.4.36).
    pub link_id: LinkId,
    /// Encryption flag.
    pub etee_encryption_flag: bool,
    /// Channel change response required (clause 20.2.4.7).
    pub chan_change_resp_req: bool,
    /// Channel change handle (clause 20.2.4.6).
    pub chan_change_handle: Option<Todo>,
    /// Report (clause 20.2.4.57).
    pub report: Todo,
}

/// MLE-ENABLE indication: the SNDCP recovers from the temporarily disabled state.
#[derive(Debug, Clone)]
pub struct LtpdMleEnableInd {}

/// MLE-INFO indication: a change in the system broadcast parameters, whether the subscriber
/// class broadcast by the SwMI matches that of the MS, and whether the cell is permitted.
#[derive(Debug, Clone)]
pub struct LtpdMleInfoInd {
    /// Broadcast information from the SYNC and SYSINFO PDUs.
    pub broadcast_params: Todo,
    /// Whether the broadcast subscriber class matches that of the MS.
    pub subscriber_class_match: Todo,
    /// Schedule timing prompt: the NSAPI of the schedule.
    pub schedule_timing_prompt: Todo,
    /// Whether the present cell is a permitted cell.
    pub permitted_cell_info: Todo,
}

/// MLE-IDLE indication: an MM protocol exchange has completed.
#[derive(Debug, Clone)]
pub struct LtpdMleIdleInd {}

/// MLE-OPEN indication: the SNDCP has access to the communication resources and can use the data
/// transfer service.
#[derive(Debug, Clone)]
pub struct LtpdMleOpenInd {
    /// Mobile country code of the current network.
    pub mcc: Todo, // Current network
    /// Mobile network code of the current network.
    pub mnc: Todo, // Current network
}

/// MLE-RECEIVE indication: reception of data from the peer entity has started or is ongoing.
/// Valid for the SwMI only.
#[derive(Debug, Clone)]
pub struct LtpdMleReceiveInd {
    /// Endpoint identifier (clause 20.2.4.22).
    pub endpoint_id: EndpointId,
    /// Address the data is received with.
    pub received_tetra_address: Todo, // ITSI/GSSI
    /// Received address type.
    pub received_address_type: Todo,
}

/// MLE-RECONNECT request: after cell reselection, the MS SNDCP requests the reconnection of the
/// advanced link.
#[derive(Debug, Clone)]
pub struct LtpdMleReconnectReq {
    /// Endpoint identifier (clause 20.2.4.22).
    pub endpoint_id: EndpointId,
    /// Link identifier (clause 20.2.4.36).
    pub link_id: LinkId,
    /// Reservation information: the amount of data available for sending.
    pub reservation_info: Todo,
    /// PDU priority (clause 20.2.4.52).
    pub pdu_prio: Todo,
    /// Encryption flag.
    pub etee_encryption_flag: bool,
    /// Whether the MAC may steal from a traffic channel (clause 20.2.4.64).
    pub stealing_permission: bool,
}

/// MLE-RECONNECT confirm: the MS MLE reports the success or failure of an attempt to reconnect
/// the advanced link.
#[derive(Debug, Clone)]
pub struct LtpdMleReconnectConfirm {
    /// Endpoint identifier (clause 20.2.4.22).
    pub endpoint_id: EndpointId,
    /// New endpoint identifier (clause 20.2.4.45).
    pub new_endpoint_id: EndpointId,
    /// Link identifier (clause 20.2.4.36).
    pub link_id: LinkId,
    /// Encryption flag.
    pub etee_encryption_flag: bool,
    /// Report (clause 20.2.4.57).
    pub report: Todo,
    /// Reconnection result: success or reject.
    pub reconnection_result: Todo,
}

/// MLE-RECONNECT indication: the SwMI MLE reports the success or failure of an attempt by an MS
/// to reconnect an advanced link.
#[derive(Debug, Clone)]
pub struct LtpdMleReconnectInd {
    /// Endpoint identifier (clause 20.2.4.22).
    pub endpoint_id: EndpointId,
    /// New endpoint identifier (clause 20.2.4.45).
    pub new_endpoint_id: EndpointId,
    /// Link identifier (clause 20.2.4.36).
    pub link_id: LinkId,
    /// Encryption flag.
    pub etee_encryption_flag: bool,
    /// Report (clause 20.2.4.57).
    pub report: Todo,
    /// Reconnection result: success or reject.
    pub reconnection_result: Todo,
}

/// MLE-RELEASE request: the MS SNDCP requests the local disconnection of an advanced link.
#[derive(Debug, Clone)]
pub struct LtpdMleReleaseReq {
    /// Link identifier of the advanced link (clause 20.2.4.36).
    pub link_id: LinkId,
}

/// MLE-REPORT indication: reports on the completion of an MLE-UNITDATA request, including errors
/// detected during it.
#[derive(Debug, Clone)]
pub struct LtpdMleReportInd {
    /// Handle: a local SDU identifier.
    pub handle: Todo,
    /// Transfer result.
    pub transfer_result: Todo,
}

/// MLE-RESUME indication: a temporary break in access to the communication resources has been
/// recovered, together with all previous MLE associations with the peer.
#[derive(Debug, Clone)]
pub struct LtpdMleResumeInd {
    /// Mobile country code of the current network.
    pub mcc: Todo, // Current network
    /// Mobile network code of the current network.
    pub mnc: Todo, // Current network
}

/// MLE-UNITDATA request: the SNDCP sends data to its peer. Parameters indicate whether the
/// acknowledged or unacknowledged layer 2 service is required.
#[derive(Debug, Clone)]
pub struct LtpdMleUnitdataReq {
    /// The SNDCP PDU to send.
    pub sdu: Todo,
    /// Handle: a local SDU identifier.
    pub handle: Todo,
    /// Layer 2 service to use.
    pub layer2service: Layer2Service,
    /// Number of repetitions on the unacknowledged basic link, 0 to 5.
    pub unacked_bl_repetitions: Todo,
    /// PDU priority (clause 20.2.4.52).
    pub pdu_prio: Todo,
    /// Endpoint identifier (clause 20.2.4.22).
    pub endpoint_id: EndpointId,
    /// Link identifier (clause 20.2.4.36).
    pub link_id: LinkId,
    /// Whether the MAC may steal from a traffic channel (clause 20.2.4.64).
    pub stealing_permission: bool,
    /// Stealing repeats flag (clause 20.2.4.65).
    pub stealing_repeats_flag: bool,
    /// Channel advice flag: whether channel advice is requested.
    pub channel_advice_flag: bool,
    /// Data class information (clause 20.2.4.15).
    pub data_class_info: Todo,
    /// Data priority (clause 20.2.4.16).
    pub data_prio: Todo,
    /// MLE data priority flag: whether MLE data priority signalling is required.
    pub mle_data_prio_flag: bool,
    /// Whether the SDU contains packet data (clause 20.2.4.50).
    pub packet_data_flag: bool,
    /// Scheduled data status (clause 20.2.4.60).
    pub scheduled_data_status: Todo,
    /// Maximum schedule interval (clause 20.2.4.42).
    pub max_schedule_interval: Todo,
    /// Whether to apply the extended error protection of an FCS (clause 20.2.4.25).
    pub fcs_flag: bool,
}

/// MLE-UNITDATA indication: passes data received from the peer entity to the SNDCP.
#[derive(Debug, Clone)]
pub struct LtpdMleUnitdataInd {
    /// The received SNDCP PDU. The BS MLE passes the buffer positioned after the MLE protocol
    /// discriminator.
    pub sdu: BitBuffer,
    /// BS uplink: timeslot (1-4) the PDU was received on (EN 300 392-2 clause 20.2.4.22)
    pub endpoint_id: EndpointId,
    /// Link identifier (clause 20.2.4.36).
    pub link_id: LinkId,
    /// Address the PDU was received with.
    pub received_tetra_address: TetraAddress, // ITSI/GSSI
    /// Channel change response required (clause 20.2.4.7).
    pub chan_change_resp_req: bool,
    /// Channel change handle (clause 20.2.4.6).
    pub chan_change_handle: Option<Todo>,
    /// Custom: received with air interface encryption, as reported by layer 2
    pub aie_encryption: bool,
}

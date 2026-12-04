//! LMM-SAP: the services of the MLE to mobility management (MM), clauses 17.3.1 and 17.3.2.
//!
//! The MLE hides most radio aspects of the air interface from the layer 3 entities above it
//! (clause 17.1). The LMM-SAP acts as its "master SAP": through it, MM has a cell selected,
//! registers, and enables or disables the services at the other MLE SAPs (clause 17.2). The
//! standard describes the MS side (clause 17.3.0); the infrastructure side has the same SAPs
//! (figure 17.2). Requests go from MM to the MLE, indications and confirms from the MLE to MM.
//!
//! | Primitive (table 17.2) | Types | Routed |
//! | --- | --- | --- |
//! | MLE-ACTIVATE request, confirm, indication | [`LmmMleActivateReq`], [`LmmMleActivateConf`], [`LmmMleActivateInd`] | no |
//! | MLE-ACTIVITY request | [`LmmMleActivityReq`] | no |
//! | MLE-BUSY request | [`LmmMleBusyReq`] | no |
//! | MLE-CANCEL request | [`LmmMleCancelReq`] | no |
//! | MLE-CLOSE request | [`LmmMleCloseReq`] | no |
//! | MLE-CONFIGURE request, indication | [`LmmMleConfigureReq`], [`LmmMleConfigureInd`] | no |
//! | MLE-DEACTIVATE request | [`LmmMleDeactivateReq`] | no |
//! | MLE-DISABLE request | [`LmmMleDisableReq`] | no |
//! | MLE-ENABLE request | [`LmmMleEnableReq`] | no |
//! | MLE-IDENTITIES request | [`LmmMleIdentitiesReq`] | no |
//! | MLE-IDLE request | [`LmmMleIdleReq`] | no |
//! | MLE-INFO request, indication | [`LmmMleInfoReq`], [`LmmMleInfoInd`] | no |
//! | MLE-LINK request, indication | [`LmmMleLinkReq`], [`LmmMleLinkInd`] | no |
//! | MLE-OPEN request | [`LmmMleOpen`] | no |
//! | MLE-PREPARE request, confirm | [`LmmMlePrepareReq`], [`LmmMlePrepareConfirm`] | no |
//! | MLE-REPORT indication | [`LmmMleReportInd`] | no |
//! | MLE-UNITDATA request | [`LmmMleUnitdataReq`] | yes |
//! | MLE-UNITDATA indication | [`LmmMleUnitdataInd`] | yes |
//! | MLE-UPDATE request | [`LmmMleUpdateReq`] | no |
//! | Custom: unregistered sender | [`LmmMleUnregisteredInd`] | yes |

// Clause 17.3.2 Service primitives for the LMM-SAP
#![allow(unused)]
use crate::{Layer2Service, MleHandle, Todo};
use tetra_core::{BitBuffer, TetraAddress};

use crate::common::tx_receipt::TxReporter;

/// This shall be used as a request to initiate the selection of a cell for communications. The
/// request shall always be made after power on and may be made at any time thereafter.
#[derive(Debug, Clone)]
pub struct LmmMleActivateReq {
    /// Preferred and/or permitted MCCs.
    pub mcc_list: Vec<u16>,
    /// Preferred and/or permitted MNCs.
    pub mnc_list: Vec<u16>,
    /// Preferred and/or permitted location areas.
    pub la_list: Vec<u16>,
    /// Cell type preference or requirement: CA or DA, preferred or required, or any.
    pub cell_type_prefs: Option<Todo>,
}

/// MLE-ACTIVATE indication: invites MM to react, as no suitable cell is available. It may also
/// indicate that the MLE is in graceful service degradation mode.
#[derive(Debug, Clone)]
pub struct LmmMleActivateInd {
    /// Cell availability: none, for graceful service degradation mode, or for normal service.
    pub cell_availability: Todo,
}

/// This shall be used as a confirmation to the MM entity that a cell has been selected with the
/// required characteristics.
#[derive(Debug, Clone)]
pub struct LmmMleActivateConf {
    /// Whether registration is required.
    pub registration_required: bool,
    /// Location area of the selected cell.
    pub la: u16,
    /// Cell type, CA or DA.
    pub cell_type: Todo,
}

/// MLE-ACTIVITY request: MM tells the MLE when the MS has to stay alive and when sleeping is
/// permitted, during a signalling exchange that requires a layer 3 response.
#[derive(Debug, Clone)]
pub struct LmmMleActivityReq {
    /// Sleep mode: stay alive or sleep permitted.
    pub sleep_mode: Todo,
}

/// MLE-BUSY request: an MM protocol exchange is in progress.
#[derive(Debug, Clone)]
pub struct LmmMleBusyReq {}

/// MLE-CANCEL request: deletes a previous request that was issued but not yet transmitted.
#[derive(Debug, Clone)]
pub struct LmmMleCancelReq {
    /// Handle of the request to cancel.
    pub handle: Todo,
}

/// MLE-CLOSE request: removes the access to communication resources for the other layer 3
/// entities, keeping it for MM.
#[derive(Debug, Clone)]
pub struct LmmMleCloseReq {}
/// MLE-CONFIGURE request: passes inter-layer management information relating to mobility
/// management.
#[derive(Debug, Clone)]
pub struct LmmMleConfigureReq {
    /// Periodic reporting timer (clause 20.2.4.53).
    pub periodic_reporting_timer: Todo,
}

/// MLE-CONFIGURE indication (table 17.2).
#[derive(Debug, Clone)]
pub struct LmmMleConfigureInd {
    /// Periodic reporting timer (clause 20.2.4.53).
    pub periodic_reporting_timer: Todo,
}

/// MLE-DEACTIVATE request: deactivates all MLE procedures and returns to the NULL state. No
/// communication resources are available afterwards.
#[derive(Debug, Clone)]
pub struct LmmMleDeactivateReq {}

/// MLE-DISABLE request: puts the MS into the temporarily disabled state.
#[derive(Debug, Clone)]
pub struct LmmMleDisableReq {
    /// Services permitted in the temporarily disabled state.
    pub permitted_services_in_temp_disabled_mode: Todo,
}

/// MLE-ENABLE request: recovers the MS from the temporarily disabled state.
#[derive(Debug, Clone)]
pub struct LmmMleEnableReq {}

/// MLE-IDENTITIES request: transfers the identities received from the SwMI to the MLE and
/// layer 2.
#[derive(Debug, Clone)]
pub struct LmmMleIdentitiesReq {
    /// Individual short subscriber identity.
    pub issi: Todo,
    /// Alias short subscriber identity.
    pub assi: Todo,
    /// Group identities that were attached.
    pub attached_gssis: Vec<Todo>,
    /// Group identities that were detached.
    pub detached_gssis: Vec<Todo>,
}

/// MLE-IDLE request: an MM protocol exchange has completed.
#[derive(Debug, Clone)]
pub struct LmmMleIdleReq {}

/// MLE-INFO request: transfers control parameters received from the SwMI to the MLE and layer 2.
#[derive(Debug, Clone)]
pub struct LmmMleInfoReq {
    /// Subscriber class (clause 20.2.4.67).
    pub subscriber_class: Todo,
    /// SCCH configuration, 0 to 11.
    pub scch_config: Todo,
    /// Energy economy mode configuration: group, start frame and start multiframe.
    pub energy_economy_config: Todo,
    /// Minimum mode configuration: the timeslot of frame 18 to listen to.
    pub minimal_mode_config: Todo,
    /// Dual watch mode configuration: group, start frame and start multiframe.
    pub dual_watch_config: Todo,
}

/// MLE-INFO indication: a change in the system broadcast parameters, or whether the subscriber
/// class broadcast by the SwMI matches that of the MS.
#[derive(Debug, Clone)]
pub struct LmmMleInfoInd {
    /// Broadcast information from the SYNC and SYSINFO PDUs.
    pub broadcast_params: Todo,
    /// Whether the broadcast subscriber class matches that of the MS.
    pub subscriber_class_match: Todo,
}

/// MLE-LINK request: MM requests the MLE to select a specified MCC, MNC and possibly LA.
#[derive(Debug, Clone)]
pub struct LmmMleLinkReq {
    /// Mobile country code.
    pub mcc: Todo,
    /// Mobile network code.
    pub mnc: Todo,
    /// Preferred and/or permitted location areas.
    pub la_list: Vec<u16>,
    /// Cell type preference or requirement.
    pub cell_type_prefs: Option<Todo>,
}

/// MLE-LINK indication: the MS has selected, or is about to select, a cell and needs to register
/// on it, or has to re-register on the current cell.
#[derive(Debug, Clone)]
pub struct LmmMleLinkInd {
    /// Mobile country code.
    pub mcc: Todo,
    /// Mobile network code.
    pub mnc: Todo,
    /// Location area.
    pub la: u16,
    /// Registration type: normal, forward or periodic.
    pub registration_type: Todo,
    /// Security related broadcast information from the SYSINFO PDU.
    pub security_params: Todo,
    /// Cell type, CA or DA.
    pub cell_type: Todo,
}

/// MLE-OPEN request: gives the other layer 3 entities access to the communication resources after
/// a successful registration.
#[derive(Debug, Clone)]
pub struct LmmMleOpen {}

/// MLE-PREPARE request: forward registration during announced type 1 cell reselection.
#[derive(Debug, Clone)]
pub struct LmmMlePrepareReq {
    /// The MM PDU to send.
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

/// MLE-PREPARE confirm: confirms forward registration during announced type 1 cell reselection.
#[derive(Debug, Clone)]
pub struct LmmMlePrepareConfirm {
    /// The received MM PDU.
    pub sdu: Todo,
    /// Handle: a local SDU identifier.
    pub handle: Todo,
}

/// MLE-REPORT indication: reports on the completion of an MLE-UNITDATA request, including
/// errors detected during it.
#[derive(Debug, Clone)]
pub struct LmmMleReportInd {
    /// Handle: a local SDU identifier.
    pub handle: MleHandle,
    /// Transfer result.
    pub transfer_result: Todo,
}

/// MLE-UNITDATA request: MM requests a data transmission. A parameter indicates which layer 2
/// service is required.
#[derive(Debug, Clone)]
pub struct LmmMleUnitdataReq {
    /// The MM PDU. The MLE adds the MLE protocol discriminator.
    pub sdu: BitBuffer,
    /// Handle: a local SDU identifier.
    pub handle: MleHandle,
    // pub address_type: Todo,
    /// Address (ISSI, ASSI or USSI) of the MS.
    pub address: TetraAddress,
    /// Layer 2 service to use.
    pub layer2service: Layer2Service,
    // pub pdu_prio: Todo, // Optional feature
    /// Whether the MAC may steal from a traffic channel (clause 20.2.4.64).
    pub stealing_permission: bool,
    /// Stealing repeats flag (clause 20.2.4.65).
    pub stealing_repeats_flag: bool,
    /// MLE "Encryption flag": request air interface encryption of this PDU
    ///
    /// Consistent use is still to be implemented.
    pub aie_encryption: bool,
    /// Null PDU: a null PDU is to be sent instead of an SDU.
    pub is_null_pdu: bool, // Prio should be lowest and may not steal
    /// Custom: optional transmit receipt, to track transmission and acknowledgement.
    pub tx_reporter: Option<TxReporter>,
}

/// MLE-UNITDATA indication: passes data received from the peer entity to MM.
#[derive(Debug, Clone)]
pub struct LmmMleUnitdataInd {
    /// The received MM PDU. The BS MLE passes the buffer positioned after the MLE protocol
    /// discriminator.
    pub sdu: BitBuffer,
    /// Handle: a local SDU identifier.
    pub handle: MleHandle,
    /// Address the PDU was received with.
    pub received_address: TetraAddress,
    // pub received_address_type: Todo,
    /// Custom: received with air interface encryption, as reported by layer 2
    pub aie_encryption: bool,
}

/// Custom: MLE dropped a PDU from an ISSI that is not registered on the cell, so that MM can
/// ask the MS to register.
#[derive(Debug, Clone)]
pub struct LmmMleUnregisteredInd {
    /// Handle: a local SDU identifier.
    pub handle: MleHandle,
    /// Address of the sender.
    pub address: TetraAddress,
}

/// MLE-UPDATE request: informs the MLE about new criteria for monitoring other cells.
#[derive(Debug, Clone)]
pub struct LmmMleUpdateReq {
    /// Mobile country code.
    pub mcc: Todo,
    /// Mobile network code.
    pub mnc: Todo,
    /// Registration area: a set of one or more location areas.
    pub ra: Todo,
    /// Cell type preference or requirement.
    pub cell_type_prefs: Option<Todo>,
    /// Registration result.
    pub registration_result: Todo,
}

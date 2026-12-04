//! TLMC-SAP: local layer management between the MLE and layer 2, the TLC-SAP (clauses 20.3.3
//! and 20.3.5.4) merged with the TMC-SAP (clause 20.4.3).
//!
//! The TLC-SAP serves the local control of cell selection and reselection in the MLE, such as
//! scanning, monitoring and signal quality measurements, and passes layer management values
//! (for example valid addresses, MCC and MNC) between the MLE and layer 2. It provides no data
//! transfer over the air interface, and its services stay within the MS protocol stack
//! (table 20.11). The LLC has no functions under it: requests and responses map directly onto
//! the TMC-SAP primitives of the same name, and TMC-SAP indications and confirms pass straight up
//! (clause 20.3.5.4.0). The stack therefore merges the two SAPs. The LLC may also use
//! TMC-CONFIGURE request itself.
//!
//! | Primitive | Type | Routed |
//! | --- | --- | --- |
//! | TL-ASSESSMENT indication | [`TlmcAssessmentInd`] | no |
//! | TL-ASSESSMENT-LIST request | [`TlmcAssessmentListReq`] | no |
//! | TL-CELL-READ request and confirm | [`TlmcCellReadReq`], [`TlmcCellReadConf`] | no |
//! | TL-CONFIGURE request | [`TlmcConfigureReq`] | yes |
//! | TL-CONFIGURE indication | [`TlmcConfigureInd`] | no |
//! | TL-CONFIGURE confirm | [`TlmcConfigureConf`] | no |
//! | TL-MEASUREMENT indication | [`TlmcMeasurementInd`] | no |
//! | TL-MONITOR indication | [`TlmcMonitorInd`] | no |
//! | TL-MONITOR-LIST request | [`TlmcMonitorListReq`] | no |
//! | TL-REPORT indication | [`TlmcReportInd`] | no |
//! | TL-SCAN request and confirm | [`TlmcScanReq`], [`TlmcScanConf`] | no |
//! | TL-SCAN-REPORT indication | [`TlmcScanReportInd`] | no |
//! | TL-SELECT request, indication, response and confirm | [`TlmcSelectReq`], [`TlmcSelectInd`], [`TlmcSelectResp`], [`TlmcSelectConf`] | no |
//!
//! Requests and responses go from the MLE to layer 2, indications and confirms from layer 2 to
//! the MLE. Most primitives are empty placeholders.

use crate::{EndpointId, Todo};

/// TL-ASSESSMENT indication (clause 20.3.5.4.1): result of the path loss assessment for one or
/// more channel classes on the serving cell, started by a TL-ASSESSMENT-LIST request.
#[derive(Debug, Clone)]
pub struct TlmcAssessmentInd;

/// TL-ASSESSMENT-LIST request (clause 20.3.5.4.1a): starts the path loss assessment for a list
/// of channel classes on the serving cell.
#[derive(Debug, Clone)]
pub struct TlmcAssessmentListReq;

/// TL-CELL-READ request (clause 20.3.5.4.1b): requests that the SYSINFO-DA PDU is read on a DA
/// neighbour cell.
#[derive(Debug, Clone)]
pub struct TlmcCellReadReq;
/// TL-CELL-READ confirm (clause 20.3.5.4.1b).
#[derive(Debug, Clone)]
pub struct TlmcCellReadConf;

/// Clause 20.4.3 and 20.3.5.4.1c
/// TMC-CONFIGURE indication: MAY BE USED BY LLC. this primitive shall be used to indicate loss of lower layer
/// resources. It may be used to indicate regain of lower layer resources.
#[derive(Debug, Clone)]
pub struct TlmcConfigureInd {
    /// Endpoint identifier of the resources (clause 20.2.4.22).
    pub endpoint_id: EndpointId,
    /// Lower layer resource availability (clause 20.2.4.39).
    pub lower_layer_resource_availability: Todo,
}

#[derive(Debug, Clone)]
/// Poorly documented, but used in TL-CONFIGURE. Signals which addresses are valid,
/// including full MCC/MNC.
///
/// The valid addresses are the addresses that the MS MAC recognizes as its own
/// (clause 20.2.4.75).
pub struct TlmcValidAddress {
    /// Mobile country code.
    pub mcc: u16,
    /// Mobile network code.
    pub mnc: u16,
}
/// Clause 20.4.3 and 20.3.5.4.1c
/// TMC-CONFIGURE request, see below. When used by MLE:
/// TL-CONFIGURE request, confirm: this primitive shall be used to set up and configure the layer 2 according to the
/// chosen cell parameters and the current state of the MS. It may also be used to provide the LLC and MAC with
/// retransmission strategy in graceful service degradation mode. The parameters shall be as defined in table 20.36.
#[derive(Debug, Clone)]
pub struct TlmcConfigureReq {
    /// Threshold values (clause 20.2.4.69).
    pub threshold_values: Option<Todo>,
    /// Distribution on the 18th frame (clause 20.2.4.18).
    pub distribution_on_18th_frame: Option<Todo>,
    /// SCCH information (clause 20.2.4.59).
    pub scch_information: Option<Todo>,
    /// Energy economy group (clause 20.2.4.23).
    pub energy_economy_group: Option<Todo>,
    /// Energy economy startpoint (clause 20.2.4.24).
    pub energy_economy_startpoint: Option<Todo>,
    /// Dual watch energy economy group (clause 20.2.4.19).
    pub dual_watch_energy_economy_group: Option<Todo>,
    /// Dual watch startpoint (clause 20.2.4.20).
    pub dual_watch_startpoint: Option<Todo>,
    /// MLE activity indicator (clause 20.2.4.43).
    pub mle_activity_indicator: Option<Todo>,
    /// Channel change accepted (clause 20.2.4.5).
    pub channel_change_accepted: Option<Todo>,
    /// Channel change handle (clause 20.2.4.6).
    pub channel_change_handle: Option<Todo>,
    /// Operating mode (clause 20.2.4.49).
    pub operating_mode: Option<Todo>,
    /// Call release (clause 20.2.4.3).
    pub call_release: Option<Todo>,
    /// Valid addresses (clause 20.2.4.75).
    pub valid_addresses: Option<TlmcValidAddress>,
    /// MS default data priority (clause 20.2.4.44).
    pub ms_default_data_priority: Option<Todo>,
    /// Layer 2 data priority lifetime (clause 20.2.4.32).
    pub layer_2_data_priority_lifetime: Option<Todo>,
    /// Layer 2 data priority signalling delay (clause 20.2.4.33).
    pub layer_2_data_priority_signalling_delay: Option<Todo>,
    /// Data priority random access delay factor (clause 20.2.4.17).
    pub data_priority_random_access_delay_factor: Option<Todo>,
    /// Schedule repetition information (clause 20.2.4.61).
    pub schedule_repetition_information: Option<Todo>,
    /// Data class activity information (clause 20.2.4.14).
    pub data_class_activity_information: Option<Todo>,
    /// Endpoint identifier (clause 20.2.4.22).
    pub endpoint_id: Option<Todo>,
    /// Periodic reporting timer (clause 20.2.4.53).
    pub periodic_reporting_timer: Option<Todo>,
    /// Graceful service degradation mode control (clause 20.2.4.25b).
    pub graceful_service_degradation_mode_control: Option<Todo>,
}

// Clause 20.4.3
// TMC-CONFIGURE request: this primitive shall be used to accept or reject a channel change. It is also used for the
// LLC to provide the MAC with information about activity. It is used for the LLC to provide the MAC with timer
// information that may be needed in the napping procedure. It may also be used for the LLC to provide the MAC with
// information that the MAC may use to make choices about link adaptation. It may also be used to provide the MAC with
// retransmission strategy in graceful service degradation mode. The parameters shall be as defined in table 20.57.
// #[derive(Debug, Clone)]
// pub struct TmcTlConfigureReq {
//     pub channel_change_handle: Option<Todo>,
//     pub channel_change_accepted: Option<bool>,
//     pub mle_activity_indicator: Option<Todo>,
//     pub llc_timer_status: Option<Todo>,
//     pub link_performance_info: Option<Todo>,
//     pub endpoint_identifier: Option<EndpointId>,
//     pub graceful_service_degradation_mode_control: Option<Todo>,
// }

/// 20.3.5.4.1c TL-CONFIGURE primitive
/// TL-CONFIGURE request, confirm: this primitive shall be used to set up and configure the layer 2 according to the
/// chosen cell parameters and the current state of the MS. It may also be used to provide the LLC and MAC with
/// retransmission strategy in graceful service degradation mode. The parameters shall be as defined in table 20.36.
#[derive(Debug, Clone)]
pub struct TlmcConfigureConf {
    /// Threshold values (clause 20.2.4.69).
    pub threshold_values: Option<Todo>,
    /// Distribution on the 18th frame (clause 20.2.4.18).
    pub distribution_on_18th_frame: Option<Todo>,
    /// SCCH information (clause 20.2.4.59).
    pub scch_information: Option<Todo>,
    /// Energy economy group (clause 20.2.4.23).
    pub energy_economy_group: Option<Todo>,
    /// Energy economy startpoint (clause 20.2.4.24).
    pub energy_economy_startpoint: Option<Todo>,
    /// Dual watch energy economy group (clause 20.2.4.19).
    pub dual_watch_energy_economy_group: Option<Todo>,
    /// Dual watch startpoint (clause 20.2.4.20).
    pub dual_watch_startpoint: Option<Todo>,
    /// Operating mode (clause 20.2.4.49).
    pub operating_mode: Option<Todo>,
    /// Call release (clause 20.2.4.3).
    pub call_release: Option<Todo>,
    /// Valid addresses (clause 20.2.4.75).
    pub valid_addresses: Option<Todo>,
    /// MS default data priority (clause 20.2.4.44).
    pub ms_default_data_priority: Option<Todo>,
    /// Layer 2 data priority lifetime (clause 20.2.4.32).
    pub layer_2_data_priority_lifetime: Option<Todo>,
    /// Layer 2 data priority signalling delay (clause 20.2.4.33).
    pub layer_2_data_priority_signalling_delay: Option<Todo>,
    /// Data priority random access delay factor (clause 20.2.4.17).
    pub data_priority_random_access_delay_factor: Option<Todo>,
    /// Schedule repetition information (clause 20.2.4.61).
    pub schedule_repetition_information: Option<Todo>,
    /// Data class activity information (clause 20.2.4.14).
    pub data_class_activity_information: Option<Todo>,
    /// Endpoint identifier (clause 20.2.4.22).
    pub endpoint_id: Option<Todo>,
}

/// TL-MEASUREMENT indication (clause 20.3.5.4.2): quality of the link of the current channel on
/// the serving cell.
#[derive(Debug, Clone)]
pub struct TlmcMeasurementInd;

/// TL-MONITOR indication (clause 20.3.5.4.3): result of the monitoring of one RF channel,
/// started by a TL-MONITOR-LIST request.
#[derive(Debug, Clone)]
pub struct TlmcMonitorInd;

/// TL-MONITOR-LIST request (clause 20.3.5.4.4): starts the monitoring of a list of RF channels.
#[derive(Debug, Clone)]
pub struct TlmcMonitorListReq;

/// TL-REPORT indication at the TLC-SAP (clause 20.3.5.4.5): reports locally to the MLE about the
/// status of a requested action, or about failures such as a usage marker mismatch or a downlink
/// or uplink failure.
#[derive(Debug, Clone)]
pub struct TlmcReportInd;

/// TL-SCAN request (clause 20.3.5.4.6): starts the scanning of an RF channel.
#[derive(Debug, Clone)]
pub struct TlmcScanReq;
/// TL-SCAN confirm (clause 20.3.5.4.6).
#[derive(Debug, Clone)]
pub struct TlmcScanConf;

/// TL-SCAN-REPORT indication (clause 20.3.5.4.7): updated path loss measurement after scanning.
#[derive(Debug, Clone)]
pub struct TlmcScanReportInd;

/// TL-SELECT request (clause 20.3.5.4.8): the MLE instructs the MAC to change channel.
#[derive(Debug, Clone)]
pub struct TlmcSelectReq;
/// TL-SELECT indication (clause 20.3.5.4.8): the MAC informs the MLE of a channel change under the
/// control of the BS.
#[derive(Debug, Clone)]
pub struct TlmcSelectInd;
/// TL-SELECT response (clause 20.3.5.4.8): used for a cell change.
#[derive(Debug, Clone)]
pub struct TlmcSelectResp;
/// TL-SELECT confirm (clause 20.3.5.4.8): confirms a channel change requested by the MLE.
#[derive(Debug, Clone)]
pub struct TlmcSelectConf;

// Clause 20.4.3

// The TMC-SAP shall be used for the transfer of local layer management information. It does not provide data transfer
// services over the air interface. The request and response primitives at the TLC-SAP shall be directly mapped as request
// and response primitives at the TMC-SAP, and the indication and confirm primitives at the TMC-SAP shall be directly
// transported to the TLC-SAP as indication and confirm primitives. The service descriptions for the TLC-SAP are
// therefore valid for the TMC-SAP and are not repeated. The LLC also may use the TMC-CONFIGURE request
// primitive.

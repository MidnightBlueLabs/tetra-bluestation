//! Requests exchanged between netcom nodes.
//!
//! Every node may send a [`NetcomRequest`] to its peer, and every request is
//! answered by exactly one [`NetcomResponse`](super::response::NetcomResponse)
//! carrying the same `handle`. Each side keeps track of the requests it sent,
//! so an incoming response always answers one of its own requests, and both
//! directions can share one connection.
//!
//! The receiver checks the request's [`NetcomRequestType::authorization`]
//! against what it granted the peer, and answers requests it does not support
//! with an error. [`NetcomRequest::GetCapabilities`] tells which requests and
//! telemetry a node supports and allows for the asking peer.

use bitcode::{Decode, Encode};
use serde::{Deserialize, Serialize};

use super::subscriber_provisioning::{SubscriberProvisioningEdit, SubscriberProvisioningVersion};
use super::telemetry::TelemetryEventType;

/// A request from one node to its peer. `handle` is chosen by the sender and returned in the
/// response, so the sender can match the two.
#[derive(Clone, Encode, Decode, Serialize, Deserialize)]
pub enum NetcomRequest {
    // --- Supported by every node -------------------------------------------
    /// Retrieve the node's type, version and the requests and telemetry it allows for the
    /// asking peer. Needs no authorization.
    GetCapabilities { handle: u32 },

    /// Subscribe to the listed telemetry event types.
    TelemetrySubscribe { handle: u32, kinds: Vec<TelemetryEventType> },
    /// Unsubscribe from the listed telemetry event types.
    TelemetryUnsubscribe { handle: u32, kinds: Vec<TelemetryEventType> },
    /// Unsubscribe from every telemetry event type.
    TelemetryUnsubscribeAll { handle: u32 },

    // --- Base station control ----------------------------------------------
    /// Send an SDS for local delivery
    SendSds {
        handle: u32,
        /// SSI the SDS appears to come from
        source_ssi: u32,
        /// ISSI or GSSI to deliver to; an ISSI must be registered on the base station
        dest_ssi: u32,
        /// `dest_ssi` is a GSSI
        dest_is_group: bool,
        /// Length of the user data in bits
        len_bits: u16,
        /// SDS type 4 user data
        payload: Vec<u8>,
    },

    /// Enter (`enter_lst = true`) or leave local site trunking
    ControlLst { handle: u32, enter_lst: bool },

    /// Retrieve the state of every call currently known to the base station.
    GetCallStates { handle: u32 },

    /// Retrieve the state of every MS registered on the base station.
    GetMsStates { handle: u32 },

    /// Retrieve the connection state of every remote endpoint of the base station.
    GetConnectivity { handle: u32 },

    // --- Subscriber service ------------------------------------------------
    /// Authorize the MS with ISSI `issi` and optionally provide additional authentication data
    AuthAuthorizeMs { handle: u32, issi: u32 },

    /// Second phase of a secure-mode authentication: the SwMI forwards the
    /// MS's answer to the challenge the authentication centre handed out in
    /// [`AuthData::Secure`](super::subscriber_service::AuthData::Secure). The SwMI never
    /// holds KS/KS', so the centre checks RES1 and, if the MS asked for mutual
    /// authentication, computes RES2.
    AuthVerifyMsResponse {
        handle: u32,
        /// ISSI of the MS being authenticated
        issi: u32,
        /// RS from the challenge
        rs: [u8; 10],
        /// RAND1 from the challenge
        rand1: [u8; 10],
        /// RES1 as answered by the MS
        res1: u32,
        /// Present when the MS requests mutual authentication.
        rand2: Option<[u8; 10]>,
    },

    /// Retrieve the subscriber provisioning. If `known` is the current version, the answer
    /// carries no snapshot.
    GetSubscriberProvisioning {
        handle: u32,
        known: Option<SubscriberProvisioningVersion>,
    },

    /// Make one edit to the subscriber provisioning
    EditSubscriberProvisioning { handle: u32, edit: SubscriberProvisioningEdit },

    /// Retrieve all CCKs known to the subscriber service, oldest first
    GetCcks { handle: u32 },

    /// List the CCK identifiers known to the subscriber service, without their keys
    ListCcks { handle: u32 },

    /// Generate a new CCK, with the identifier following that of the newest one
    GenerateCck { handle: u32 },

    // --- Extensions --------------------------------------------------------
    /// A request defined outside this crate, so a modified stack can add its own messages
    /// without changing the wire format. `kind` names the extension message, for example
    /// `"acme.paging/1"`, and `raw_data` is its payload in an encoding the extension chooses,
    /// such as JSON. Answered with a [`NetcomResponse::CustomResponse`](super::response::NetcomResponse::CustomResponse)
    /// carrying the same `kind`, or an error: [`NetErrorType::InvalidArgument`](super::error::NetErrorType::InvalidArgument)
    /// if the receiver has no handler for `kind`. See the crate documentation.
    CustomRequest { handle: u32, kind: String, raw_data: String },
}

/// Payload-free discriminator of a [`NetcomRequest`], used in capability lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Encode, Decode, Serialize, Deserialize)]
pub enum NetcomRequestType {
    /// [`NetcomRequest::GetCapabilities`]
    GetCapabilities,
    /// [`NetcomRequest::TelemetrySubscribe`]
    TelemetrySubscribe,
    /// [`NetcomRequest::TelemetryUnsubscribe`]
    TelemetryUnsubscribe,
    /// [`NetcomRequest::TelemetryUnsubscribeAll`]
    TelemetryUnsubscribeAll,
    /// [`NetcomRequest::SendSds`]
    SendSds,
    /// [`NetcomRequest::ControlLst`]
    ControlLst,
    /// [`NetcomRequest::GetCallStates`]
    GetCallStates,
    /// [`NetcomRequest::GetMsStates`]
    GetMsStates,
    /// [`NetcomRequest::GetConnectivity`]
    GetConnectivity,
    /// [`NetcomRequest::AuthAuthorizeMs`]
    AuthAuthorizeMs,
    /// [`NetcomRequest::AuthVerifyMsResponse`]
    AuthVerifyMsResponse,
    /// [`NetcomRequest::GetSubscriberProvisioning`]
    GetSubscriberProvisioning,
    /// [`NetcomRequest::EditSubscriberProvisioning`]
    EditSubscriberProvisioning,
    /// [`NetcomRequest::GetCcks`]
    GetCcks,
    /// [`NetcomRequest::ListCcks`]
    ListCcks,
    /// [`NetcomRequest::GenerateCck`]
    GenerateCck,
    /// [`NetcomRequest::CustomRequest`], of any `kind`
    CustomRequest,
}

//! Responses to [`NetcomRequest`](super::request::NetcomRequest)s.

use bitcode::{Decode, Encode};
use serde::{Deserialize, Serialize};

use super::error::NetErrorType;
use super::node::NodeCapabilities;
use super::subscriber_service::{AuthData, CckRecord, GroupRecord, SubscriberRecord};
use super::telemetry::{CallInfo, EndpointStatus, InboundSession, MsInfo};

/// Response to a request. Always carries the originating request's `handle`. Every
/// request produces exactly one response: a generic [`Ok`](NetcomResponse::Ok)
/// acknowledgment, a generic [`Error`](NetcomResponse::Error), or a request-specific
/// response.
#[derive(Clone, Encode, Decode, Serialize, Deserialize)]
pub enum NetcomResponse {
    /// Generic success acknowledgment.
    Ok { handle: u32 },

    /// Generic error response.
    Error { handle: u32, error: NetErrorType },

    /// Response to `GetCapabilities`.
    Capabilities { handle: u32, capabilities: NodeCapabilities },

    /// Response to `SendSds`. `success` is set if the SDS was queued for the downlink, and
    /// false if the destination is not registered.
    SendSdsResponse { handle: u32, success: bool },

    /// Response to `GetCallStates`: the full set of calls, replacing any call state the
    /// remote derived from telemetry.
    CallStates { handle: u32, calls: Vec<CallInfo> },

    /// Response to `GetMsStates`: every registered MS, replacing any MS state the remote
    /// derived from telemetry.
    MsStates { handle: u32, mses: Vec<MsInfo> },

    /// Response to `GetConnectivity`. `brew` is None if no Brew link is configured. The
    /// requesting endpoint has `is_requester` set. `inbound` lists the peers connected to
    /// the node's own servers.
    Connectivity {
        handle: u32,
        brew: Option<EndpointStatus>,
        netcom: Vec<EndpointStatus>,
        inbound: Vec<InboundSession>,
    },

    /// Response to `AuthAuthorizeMs`.
    AuthAuthorizeMs {
        handle: u32,
        /// The MS may use the network
        is_authorized: bool,
        /// Authentication material for the MS, None if no key is provisioned for it
        auth_data: Option<AuthData>,
    },

    /// Response to `AuthVerifyMsResponse`.
    AuthVerifyMsResponse {
        handle: u32,
        /// RES1 from the MS matched the expected value.
        ms_authenticated: bool,
        /// Answer to the MS's RAND2, present if mutual authentication was requested.
        res2: Option<u32>,
        /// DCK resulting from the exchange; present if `ms_authenticated`.
        dck: Option<[u8; 10]>,
    },

    /// Response to `GetGroupStore`.
    GroupStore { handle: u32, groups: Vec<GroupRecord> },

    /// Response to `GetCcks`.
    Ccks { handle: u32, ccks: Vec<CckRecord> },

    /// Response to `GetSubscribers`. Disabled subscribers are left out.
    Subscribers { handle: u32, subscribers: Vec<SubscriberRecord> },

    /// Response to `CustomRequest`. `kind` repeats the request's kind, and `raw_data` is the
    /// answer in the encoding the extension chooses.
    CustomResponse { handle: u32, kind: String, raw_data: String },
}

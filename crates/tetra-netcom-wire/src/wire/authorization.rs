//! What a node uses a peer for, and what a node allows a peer to do.

use bitcode::{Decode, Encode};
use serde::{Deserialize, Serialize};

/// Client-side enum, expressing for which purposes the remote party can be used.
/// This should fit with the capabilities granted to the client on the remote side.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Encode, Decode, Serialize, Deserialize)]
pub enum NetcomServiceUsage {
    /// Use this service as the subscriber service: for MS authentication, the subscriber
    /// provisioning and the CCKs
    SubscriberService,
}

/// Server-side list, stating what a connecting client is allowed to
/// use on the service.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Encode, Decode, Serialize, Deserialize)]
pub enum NetcomAuthorization {
    /// Authorization to force a base station into LST mode.
    ControlLst,

    /// Authorization to send an SDS message for delivery to a base station
    ControlSendSds,

    /// Authorization to subscribe to telemetry feeds
    Telemetry,

    /// SubscriberService: may request authentication handshake data
    MsAuthQuery,

    /// SubscriberService: may retrieve the subscriber provisioning (without TEIs) and follow its changes
    SubscriberProvisioningQuery,

    /// SubscriberService: may edit the subscriber provisioning, set authentication keys, see TEIs
    /// and list and generate CCKs (without seeing their keys)
    SubscriberProvisioningManage,

    /// SubscriberService: may retrieve raw network keys
    CckQuery,

    /// May send `CustomRequest`s of any kind. Custom telemetry needs `Telemetry` instead.
    CustomRequest,
}

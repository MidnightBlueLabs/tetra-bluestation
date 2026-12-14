use crate::authorization::{NetcomAuthorization, NetcomServiceUsage};
use crate::impls::Redacted;
use crate::request::{NetcomRequest, NetcomRequestType};

impl NetcomRequestType {
    /// Authorization the receiving node requires the peer to hold for this request.
    pub fn authorization(self) -> Option<NetcomAuthorization> {
        match self {
            NetcomRequestType::GetCapabilities => None,
            // Each telemetry kind needs its own authorization, checked when subscribing
            NetcomRequestType::TelemetrySubscribe
            | NetcomRequestType::TelemetryUnsubscribe
            | NetcomRequestType::TelemetryUnsubscribeAll => None,
            NetcomRequestType::GetCallStates | NetcomRequestType::GetMsStates | NetcomRequestType::GetConnectivity => {
                Some(NetcomAuthorization::Telemetry)
            }
            NetcomRequestType::SendSds => Some(NetcomAuthorization::ControlSendSds),
            NetcomRequestType::ControlLst => Some(NetcomAuthorization::ControlLst),
            NetcomRequestType::AuthAuthorizeMs | NetcomRequestType::AuthVerifyMsResponse => Some(NetcomAuthorization::MsAuthQuery),
            NetcomRequestType::GetSubscriberProvisioning => Some(NetcomAuthorization::SubscriberProvisioningQuery),
            NetcomRequestType::EditSubscriberProvisioning | NetcomRequestType::ListCcks | NetcomRequestType::GenerateCck => {
                Some(NetcomAuthorization::SubscriberProvisioningManage)
            }
            NetcomRequestType::GetCcks => Some(NetcomAuthorization::CckQuery),
            NetcomRequestType::CustomRequest => Some(NetcomAuthorization::CustomRequest),
        }
    }

    /// Service usage a base station's endpoint must be configured with before the base
    /// station sends it this request. None if the request is not routed by usage.
    pub fn usage(self) -> Option<NetcomServiceUsage> {
        match self {
            NetcomRequestType::AuthAuthorizeMs
            | NetcomRequestType::AuthVerifyMsResponse
            | NetcomRequestType::GetSubscriberProvisioning
            | NetcomRequestType::GetCcks => Some(NetcomServiceUsage::SubscriberService),
            _ => None,
        }
    }

    /// Request types the peer must allow to serve the given usage.
    pub fn for_usage(usage: NetcomServiceUsage) -> &'static [NetcomRequestType] {
        match usage {
            NetcomServiceUsage::SubscriberService => &[
                NetcomRequestType::AuthAuthorizeMs,
                NetcomRequestType::AuthVerifyMsResponse,
                NetcomRequestType::GetSubscriberProvisioning,
            ],
        }
    }
}

impl NetcomRequest {
    /// Payload-free type of this request.
    pub fn get_type(&self) -> NetcomRequestType {
        match self {
            NetcomRequest::GetCapabilities { .. } => NetcomRequestType::GetCapabilities,
            NetcomRequest::TelemetrySubscribe { .. } => NetcomRequestType::TelemetrySubscribe,
            NetcomRequest::TelemetryUnsubscribe { .. } => NetcomRequestType::TelemetryUnsubscribe,
            NetcomRequest::TelemetryUnsubscribeAll { .. } => NetcomRequestType::TelemetryUnsubscribeAll,
            NetcomRequest::SendSds { .. } => NetcomRequestType::SendSds,
            NetcomRequest::ControlLst { .. } => NetcomRequestType::ControlLst,
            NetcomRequest::GetCallStates { .. } => NetcomRequestType::GetCallStates,
            NetcomRequest::GetMsStates { .. } => NetcomRequestType::GetMsStates,
            NetcomRequest::GetConnectivity { .. } => NetcomRequestType::GetConnectivity,
            NetcomRequest::AuthAuthorizeMs { .. } => NetcomRequestType::AuthAuthorizeMs,
            NetcomRequest::AuthVerifyMsResponse { .. } => NetcomRequestType::AuthVerifyMsResponse,
            NetcomRequest::GetSubscriberProvisioning { .. } => NetcomRequestType::GetSubscriberProvisioning,
            NetcomRequest::EditSubscriberProvisioning { .. } => NetcomRequestType::EditSubscriberProvisioning,
            NetcomRequest::GetCcks { .. } => NetcomRequestType::GetCcks,
            NetcomRequest::ListCcks { .. } => NetcomRequestType::ListCcks,
            NetcomRequest::GenerateCck { .. } => NetcomRequestType::GenerateCck,
            NetcomRequest::CustomRequest { .. } => NetcomRequestType::CustomRequest,
        }
    }

    /// Handle of this request. Every request carries one and is always answered by
    /// exactly one response with the same handle.
    pub fn get_handle(&self) -> u32 {
        match self {
            NetcomRequest::GetCapabilities { handle }
            | NetcomRequest::TelemetrySubscribe { handle, .. }
            | NetcomRequest::TelemetryUnsubscribe { handle, .. }
            | NetcomRequest::TelemetryUnsubscribeAll { handle }
            | NetcomRequest::SendSds { handle, .. }
            | NetcomRequest::ControlLst { handle, .. }
            | NetcomRequest::GetCallStates { handle }
            | NetcomRequest::GetMsStates { handle }
            | NetcomRequest::GetConnectivity { handle }
            | NetcomRequest::AuthAuthorizeMs { handle, .. }
            | NetcomRequest::AuthVerifyMsResponse { handle, .. }
            | NetcomRequest::GetSubscriberProvisioning { handle, .. }
            | NetcomRequest::EditSubscriberProvisioning { handle, .. }
            | NetcomRequest::GetCcks { handle }
            | NetcomRequest::ListCcks { handle }
            | NetcomRequest::GenerateCck { handle }
            | NetcomRequest::CustomRequest { handle, .. } => *handle,
        }
    }

    /// Overwrite the handle. Used by the netcom broker to translate between handle
    /// namespaces.
    pub fn set_handle(&mut self, new_handle: u32) {
        *self.handle_mut() = new_handle;
    }

    fn handle_mut(&mut self) -> &mut u32 {
        match self {
            NetcomRequest::GetCapabilities { handle }
            | NetcomRequest::TelemetrySubscribe { handle, .. }
            | NetcomRequest::TelemetryUnsubscribe { handle, .. }
            | NetcomRequest::TelemetryUnsubscribeAll { handle }
            | NetcomRequest::SendSds { handle, .. }
            | NetcomRequest::ControlLst { handle, .. }
            | NetcomRequest::GetCallStates { handle }
            | NetcomRequest::GetMsStates { handle }
            | NetcomRequest::GetConnectivity { handle }
            | NetcomRequest::AuthAuthorizeMs { handle, .. }
            | NetcomRequest::AuthVerifyMsResponse { handle, .. }
            | NetcomRequest::GetSubscriberProvisioning { handle, .. }
            | NetcomRequest::EditSubscriberProvisioning { handle, .. }
            | NetcomRequest::GetCcks { handle }
            | NetcomRequest::ListCcks { handle }
            | NetcomRequest::GenerateCck { handle }
            | NetcomRequest::CustomRequest { handle, .. } => handle,
        }
    }

    /// Authorization the receiving node requires the peer to hold for this request.
    pub fn authorization(&self) -> Option<NetcomAuthorization> {
        self.get_type().authorization()
    }

    /// Service usage a base station's endpoint must be configured with to be sent this
    /// request.
    pub fn usage(&self) -> Option<NetcomServiceUsage> {
        self.get_type().usage()
    }
}

// Hand-written so authentication material never ends up in logs.
impl std::fmt::Debug for NetcomRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let name = format!("{:?}", self.get_type());
        let mut s = f.debug_struct(&name);
        s.field("handle", &self.get_handle());
        match self {
            NetcomRequest::GetCapabilities { .. }
            | NetcomRequest::TelemetryUnsubscribeAll { .. }
            | NetcomRequest::GetCallStates { .. }
            | NetcomRequest::GetMsStates { .. }
            | NetcomRequest::GetConnectivity { .. }
            | NetcomRequest::GetCcks { .. }
            | NetcomRequest::ListCcks { .. }
            | NetcomRequest::GenerateCck { .. } => {}
            NetcomRequest::GetSubscriberProvisioning { known, .. } => {
                s.field("known", known);
            }
            NetcomRequest::EditSubscriberProvisioning { edit, .. } => {
                s.field("edit", edit);
            }
            NetcomRequest::TelemetrySubscribe { kinds, .. } | NetcomRequest::TelemetryUnsubscribe { kinds, .. } => {
                s.field("kinds", kinds);
            }
            NetcomRequest::SendSds {
                source_ssi,
                dest_ssi,
                dest_is_group,
                len_bits,
                payload,
                ..
            } => {
                s.field("source_ssi", source_ssi)
                    .field("dest_ssi", dest_ssi)
                    .field("dest_is_group", dest_is_group)
                    .field("len_bits", len_bits)
                    .field("payload", payload);
            }
            NetcomRequest::ControlLst { enter_lst, .. } => {
                s.field("enter_lst", enter_lst);
            }
            NetcomRequest::AuthAuthorizeMs { issi, .. } => {
                s.field("issi", issi);
            }
            NetcomRequest::AuthVerifyMsResponse { issi, rand2, .. } => {
                s.field("issi", issi)
                    .field("rs", &Redacted)
                    .field("rand1", &Redacted)
                    .field("res1", &Redacted)
                    .field("rand2", &rand2.as_ref().map(|_| Redacted));
            }
            NetcomRequest::CustomRequest { kind, raw_data, .. } => {
                s.field("kind", kind).field("raw_data", raw_data);
            }
        }
        s.finish()
    }
}

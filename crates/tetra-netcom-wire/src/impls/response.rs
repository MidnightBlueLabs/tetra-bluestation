use crate::impls::Redacted;
use crate::response::NetcomResponse;

impl NetcomResponse {
    /// Handle of the request this response answers.
    pub fn get_handle(&self) -> u32 {
        match self {
            NetcomResponse::Ok { handle }
            | NetcomResponse::Error { handle, .. }
            | NetcomResponse::Capabilities { handle, .. }
            | NetcomResponse::SendSdsResponse { handle, .. }
            | NetcomResponse::CallStates { handle, .. }
            | NetcomResponse::MsStates { handle, .. }
            | NetcomResponse::Connectivity { handle, .. }
            | NetcomResponse::AuthAuthorizeMs { handle, .. }
            | NetcomResponse::AuthVerifyMsResponse { handle, .. }
            | NetcomResponse::SubscriberProvisioning { handle, .. }
            | NetcomResponse::SubscriberProvisioningEdited { handle, .. }
            | NetcomResponse::Ccks { handle, .. }
            | NetcomResponse::CckList { handle, .. }
            | NetcomResponse::CustomResponse { handle, .. } => *handle,
        }
    }

    /// Overwrite the handle. Used by the netcom broker to translate between handle
    /// namespaces.
    pub fn set_handle(&mut self, new_handle: u32) {
        let handle = match self {
            NetcomResponse::Ok { handle }
            | NetcomResponse::Error { handle, .. }
            | NetcomResponse::Capabilities { handle, .. }
            | NetcomResponse::SendSdsResponse { handle, .. }
            | NetcomResponse::CallStates { handle, .. }
            | NetcomResponse::MsStates { handle, .. }
            | NetcomResponse::Connectivity { handle, .. }
            | NetcomResponse::AuthAuthorizeMs { handle, .. }
            | NetcomResponse::AuthVerifyMsResponse { handle, .. }
            | NetcomResponse::SubscriberProvisioning { handle, .. }
            | NetcomResponse::SubscriberProvisioningEdited { handle, .. }
            | NetcomResponse::Ccks { handle, .. }
            | NetcomResponse::CckList { handle, .. }
            | NetcomResponse::CustomResponse { handle, .. } => handle,
        };
        *handle = new_handle;
    }
}

// Hand-written so key material never ends up in logs.
impl std::fmt::Debug for NetcomResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NetcomResponse::Ok { handle } => f.debug_struct("Ok").field("handle", handle).finish(),
            NetcomResponse::Error { handle, error } => f.debug_struct("Error").field("handle", handle).field("error", error).finish(),
            NetcomResponse::Capabilities { handle, capabilities } => f
                .debug_struct("Capabilities")
                .field("handle", handle)
                .field("capabilities", capabilities)
                .finish(),
            NetcomResponse::SendSdsResponse { handle, success } => f
                .debug_struct("SendSdsResponse")
                .field("handle", handle)
                .field("success", success)
                .finish(),
            NetcomResponse::CallStates { handle, calls } => {
                f.debug_struct("CallStates").field("handle", handle).field("calls", calls).finish()
            }
            NetcomResponse::MsStates { handle, mses } => f.debug_struct("MsStates").field("handle", handle).field("mses", mses).finish(),
            NetcomResponse::Connectivity {
                handle,
                brew,
                netcom,
                inbound,
            } => f
                .debug_struct("Connectivity")
                .field("handle", handle)
                .field("brew", brew)
                .field("netcom", netcom)
                .field("inbound", inbound)
                .finish(),
            NetcomResponse::AuthAuthorizeMs {
                handle,
                is_authorized,
                auth_data,
            } => f
                .debug_struct("AuthAuthorizeMs")
                .field("handle", handle)
                .field("is_authorized", is_authorized)
                .field("auth_data", auth_data)
                .finish(),
            NetcomResponse::AuthVerifyMsResponse {
                handle,
                ms_authenticated,
                res2,
                dck,
            } => f
                .debug_struct("AuthVerifyMsResponse")
                .field("handle", handle)
                .field("ms_authenticated", ms_authenticated)
                .field("res2", &res2.as_ref().map(|_| Redacted))
                .field("dck", &dck.as_ref().map(|_| Redacted))
                .finish(),
            NetcomResponse::SubscriberProvisioning {
                handle,
                snapshot,
                aie_algs,
            } => f
                .debug_struct("SubscriberProvisioning")
                .field("handle", handle)
                .field("snapshot", snapshot)
                .field("aie_algs", aie_algs)
                .finish(),
            NetcomResponse::SubscriberProvisioningEdited { handle, version } => f
                .debug_struct("SubscriberProvisioningEdited")
                .field("handle", handle)
                .field("version", version)
                .finish(),
            NetcomResponse::Ccks { handle, ccks } => f.debug_struct("Ccks").field("handle", handle).field("ccks", ccks).finish(),
            NetcomResponse::CckList { handle, ccks } => f.debug_struct("CckList").field("handle", handle).field("ccks", ccks).finish(),
            NetcomResponse::CustomResponse { handle, kind, raw_data } => f
                .debug_struct("CustomResponse")
                .field("handle", handle)
                .field("kind", kind)
                .field("raw_data", raw_data)
                .finish(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::request::NetcomRequest;

    #[test]
    fn test_debug_redacts_key_material() {
        let req = NetcomRequest::AuthVerifyMsResponse {
            handle: 1,
            issi: 7,
            rs: [17; 10],
            rand1: [17; 10],
            res1: 123456789,
            rand2: Some([17; 10]),
        };
        let resp = NetcomResponse::AuthVerifyMsResponse {
            handle: 1,
            ms_authenticated: true,
            res2: Some(123456789),
            dck: Some([17; 10]),
        };
        for s in [format!("{req:?}"), format!("{resp:?}")] {
            assert!(!s.contains("17, 17") && !s.contains("123456789"), "leaked key material: {s}");
        }
        assert!(format!("{req:?}").contains("issi: 7"));
    }
}

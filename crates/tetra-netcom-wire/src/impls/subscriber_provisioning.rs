use crate::impls::Redacted;
use crate::subscriber_provisioning::{SubscriberProvisioningChange, SubscriberProvisioningEdit, SubscriberProvisioningSnapshot};

impl SubscriberProvisioningSnapshot {
    /// Leaves out the TEIs, for peers not authorized to manage the provisioning.
    pub fn strip_teis(&mut self) {
        for ms in &mut self.mses {
            ms.tei = None;
        }
    }
}

impl SubscriberProvisioningChange {
    /// Leaves out the TEI, for peers not authorized to manage the provisioning.
    pub fn strip_teis(&mut self) {
        if let SubscriberProvisioningChange::PutMs(ms) = self {
            ms.tei = None;
        }
    }
}

// Hand-written so key material never ends up in logs.
impl std::fmt::Debug for SubscriberProvisioningEdit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SubscriberProvisioningEdit::PutTgProfile(profile) => f.debug_tuple("PutTgProfile").field(profile).finish(),
            SubscriberProvisioningEdit::DeleteTgProfile { gssi } => f.debug_struct("DeleteTgProfile").field("gssi", gssi).finish(),
            SubscriberProvisioningEdit::PutMsProfile { id, label, groups } => f
                .debug_struct("PutMsProfile")
                .field("id", id)
                .field("label", label)
                .field("groups", groups)
                .finish(),
            SubscriberProvisioningEdit::DeleteMsProfile { id } => f.debug_struct("DeleteMsProfile").field("id", id).finish(),
            SubscriberProvisioningEdit::PutMs {
                issi,
                label,
                tei,
                enabled,
                profiles,
                aie_alg,
                key,
            } => f
                .debug_struct("PutMs")
                .field("issi", issi)
                .field("label", label)
                .field("tei", tei)
                .field("enabled", enabled)
                .field("profiles", profiles)
                .field("aie_alg", aie_alg)
                .field("key", &key.as_ref().map(|_| Redacted))
                .finish(),
            SubscriberProvisioningEdit::DeleteMs { issi } => f.debug_struct("DeleteMs").field("issi", issi).finish(),
            SubscriberProvisioningEdit::SetMsKey { issi, key } => f
                .debug_struct("SetMsKey")
                .field("issi", issi)
                .field("key", &key.as_ref().map(|_| Redacted))
                .finish(),
            SubscriberProvisioningEdit::SetUnknownMsProfile { id } => f.debug_struct("SetUnknownMsProfile").field("id", id).finish(),
            SubscriberProvisioningEdit::SetDefaultTgProfile { profile } => {
                f.debug_struct("SetDefaultTgProfile").field("profile", profile).finish()
            }
        }
    }
}

use crate::impls::Redacted;
use crate::subscriber_service::{AuthData, CckRecord};

// Hand-written so key material never ends up in logs.
impl std::fmt::Debug for CckRecord {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CckRecord")
            .field("cck_id", &self.cck_id)
            .field("key", &Redacted)
            .field("valid_from", &self.valid_from)
            .finish()
    }
}

// Hand-written so key material never ends up in logs.
impl std::fmt::Debug for AuthData {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AuthData::KsKspRsTuple { .. } => f
                .debug_struct("Components")
                .field("ks", &Redacted)
                .field("ksp", &Redacted)
                .field("rs", &Redacted)
                .finish(),
            AuthData::Secure { .. } => f.debug_struct("Secure").field("rs", &Redacted).field("rand1", &Redacted).finish(),
        }
    }
}

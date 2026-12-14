//! Helpers on the wire types that do not affect their encoding, kept out of the hashed
//! `src/wire/` folder so that they can change without a new protocol version.

mod error;
mod request;
mod response;
mod subscriber_provisioning;
mod subscriber_service;
mod telemetry;

pub(crate) struct Redacted;

impl std::fmt::Debug for Redacted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("..")
    }
}

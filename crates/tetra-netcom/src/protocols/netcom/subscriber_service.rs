//! Subscriber service records, with conversions to the stack's group sets.

pub use tetra_netcom_wire::subscriber_service::*;

use tetra_core::ssiset::{InvalidSsiRange, SsiSet};

/// Conversions between a [`SubscriberRecord`]'s group ranges and an [`SsiSet`].
pub trait SubscriberRecordExt {
    fn new(issi: u32, groups: &SsiSet) -> Self;

    /// The groups this subscriber may attach to. Fails if the peer sent an
    /// inverted or out-of-range range.
    fn group_set(&self) -> Result<SsiSet, InvalidSsiRange>;
}

impl SubscriberRecordExt for SubscriberRecord {
    fn new(issi: u32, groups: &SsiSet) -> Self {
        Self {
            issi,
            groups: groups.ranges().to_vec(),
        }
    }

    fn group_set(&self) -> Result<SsiSet, InvalidSsiRange> {
        SsiSet::try_from_ranges(self.groups.iter().copied())
    }
}

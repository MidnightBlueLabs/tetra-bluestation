//! [`FullSubscriberDb`]: all subscribers known to the subscriber service, and the groups each
//! may attach to.

use std::collections::HashMap;

use tetra_core::ssiset::SsiSet;
use tetra_netcom::protocols::netcom::subscriber_service::{SubscriberRecord, SubscriberRecordExt};

/// All enabled subscribers known to the subscriber service, whether or not they are attached to
/// this base station, keyed by ISSI. Radios currently registered here are in [`super::SubscriberStore`].
#[derive(Debug, Default)]
pub struct FullSubscriberDb {
    /// Groups each subscriber may attach to
    subscribers: HashMap<u32, SsiSet>,
}

impl FullSubscriberDb {
    /// Records with invalid group ranges are left out; compare [`Self::len`] to detect this.
    pub fn from_records(records: Vec<SubscriberRecord>) -> Self {
        Self {
            subscribers: records
                .into_iter()
                .filter_map(|r| r.group_set().ok().map(|groups| (r.issi, groups)))
                .collect(),
        }
    }

    pub fn contains(&self, issi: u32) -> bool {
        self.subscribers.contains_key(&issi)
    }

    /// Groups the subscriber may attach to, None if the subscriber is unknown
    pub fn get_groups(&self, issi: u32) -> Option<&SsiSet> {
        self.subscribers.get(&issi)
    }

    pub fn len(&self) -> usize {
        self.subscribers.len()
    }

    pub fn is_empty(&self) -> bool {
        self.subscribers.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_from_records_skips_invalid_groups() {
        let db = FullSubscriberDb::from_records(vec![
            SubscriberRecord {
                issi: 1,
                groups: vec![(91, 91), (100, 199)],
            },
            SubscriberRecord {
                issi: 2,
                groups: vec![(20, 10)],
            },
            SubscriberRecord { issi: 3, groups: vec![] },
        ]);
        assert_eq!(db.len(), 2);
        assert!(db.get_groups(1).unwrap().contains(150));
        assert!(!db.contains(2));
        assert!(db.get_groups(3).unwrap().is_empty());
        assert_eq!(db.get_groups(4), None);
    }
}

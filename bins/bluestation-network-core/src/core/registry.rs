//! Location register: which base station connection each ISSI is registered on, and the
//! groups it is affiliated to.

use std::collections::{BTreeSet, HashMap};

use super::ConnId;

#[derive(Debug)]
struct Subscriber {
    conn: ConnId,
    groups: BTreeSet<u32>,
}

#[derive(Debug, Default)]
pub struct Registry {
    subscribers: HashMap<u32, Subscriber>,
}

impl Registry {
    /// Register `issi` on `conn`. A fresh registration, or a move from another connection,
    /// starts without affiliations; a re-registration on the same connection keeps them.
    /// Returns the groups the subscriber lost.
    pub fn register(&mut self, issi: u32, conn: ConnId, fresh: bool) -> BTreeSet<u32> {
        match self.subscribers.get_mut(&issi) {
            Some(sub) if sub.conn == conn && !fresh => BTreeSet::new(),
            Some(sub) => {
                sub.conn = conn;
                std::mem::take(&mut sub.groups)
            }
            None => {
                self.subscribers.insert(
                    issi,
                    Subscriber {
                        conn,
                        groups: BTreeSet::new(),
                    },
                );
                BTreeSet::new()
            }
        }
    }

    /// Remove `issi` if it is registered on `conn`. Returns the groups it was affiliated to.
    pub fn deregister(&mut self, issi: u32, conn: ConnId) -> Option<BTreeSet<u32>> {
        if self.location(issi) != Some(conn) {
            return None;
        }
        self.subscribers.remove(&issi).map(|s| s.groups)
    }

    /// Affiliate `issi`, registered on `conn`, to `groups`. Returns the groups that were added.
    pub fn affiliate(&mut self, issi: u32, conn: ConnId, groups: &[u32]) -> Vec<u32> {
        match self.subscribers.get_mut(&issi) {
            Some(sub) if sub.conn == conn => groups.iter().copied().filter(|g| sub.groups.insert(*g)).collect(),
            _ => Vec::new(),
        }
    }

    /// Deaffiliate `issi`, registered on `conn`, from `groups`. Returns the groups that were removed.
    pub fn deaffiliate(&mut self, issi: u32, conn: ConnId, groups: &[u32]) -> Vec<u32> {
        match self.subscribers.get_mut(&issi) {
            Some(sub) if sub.conn == conn => groups.iter().copied().filter(|g| sub.groups.remove(g)).collect(),
            _ => Vec::new(),
        }
    }

    pub fn location(&self, issi: u32) -> Option<ConnId> {
        self.subscribers.get(&issi).map(|s| s.conn)
    }

    /// Connections with at least one subscriber affiliated to `gssi`.
    pub fn conns_for_group(&self, gssi: u32) -> BTreeSet<ConnId> {
        self.subscribers
            .values()
            .filter(|s| s.groups.contains(&gssi))
            .map(|s| s.conn)
            .collect()
    }

    /// Remove every subscriber of `conn`. Returns the groups they were affiliated to.
    pub fn purge(&mut self, conn: ConnId) -> BTreeSet<u32> {
        let mut groups = BTreeSet::new();
        self.subscribers.retain(|_, s| {
            if s.conn == conn {
                groups.append(&mut s.groups);
                false
            } else {
                true
            }
        });
        groups
    }

    pub fn len(&self) -> usize {
        self.subscribers.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_affiliations_follow_registration() {
        let mut r = Registry::default();
        r.register(100, 1, true);
        assert_eq!(r.affiliate(100, 1, &[91, 92, 91]), vec![91, 92]);
        assert_eq!(r.conns_for_group(91), BTreeSet::from([1]));

        // Re-registration keeps affiliations, a fresh one drops them
        assert!(r.register(100, 1, false).is_empty());
        assert_eq!(r.conns_for_group(92), BTreeSet::from([1]));
        assert_eq!(r.register(100, 1, true), BTreeSet::from([91, 92]));
        assert!(r.conns_for_group(91).is_empty());
    }

    #[test]
    fn test_move_to_other_connection() {
        let mut r = Registry::default();
        r.register(100, 1, true);
        r.affiliate(100, 1, &[91]);
        assert_eq!(r.register(100, 2, false), BTreeSet::from([91]));
        assert_eq!(r.location(100), Some(2));

        // The old connection no longer controls the subscriber
        assert!(r.affiliate(100, 1, &[92]).is_empty());
        assert_eq!(r.deregister(100, 1), None);
        assert_eq!(r.location(100), Some(2));
    }

    #[test]
    fn test_purge_and_deaffiliate() {
        let mut r = Registry::default();
        r.register(100, 1, true);
        r.register(200, 2, true);
        r.affiliate(100, 1, &[91, 92]);
        r.affiliate(200, 2, &[91]);
        assert_eq!(r.deaffiliate(100, 1, &[92, 93]), vec![92]);
        assert_eq!(r.conns_for_group(91), BTreeSet::from([1, 2]));
        assert_eq!(r.purge(1), BTreeSet::from([91]));
        assert_eq!(r.conns_for_group(91), BTreeSet::from([2]));
        assert_eq!(r.len(), 1);
    }
}

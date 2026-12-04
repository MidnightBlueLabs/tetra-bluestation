//! Handle namespaces and bounded correlation tables.
//!
//! Two disjoint handle namespaces exist:
//!
//! - [`ExtHandle`] — valid only on one transport connection. Chosen by the
//!   remote endpoint for commands it issues, and by the broker for queries it
//!   issues. Two endpoints may legitimately use the same value.
//! - [`IntHandle`] — valid inside the stack, between the broker and a
//!   [`TetraEntity`](tetra_core::tetra_entities::TetraEntity). Chosen by the
//!   broker for commands it dispatches, and by the entity for queries it
//!   raises.
//!
//! The broker translates between the two in both directions, which is what
//! keeps two endpoints from stealing each other's responses.
//!
//! Correlation state lives in [`PendingMap`], which is bounded in both time
//! (entries expire after a TTL) and size (a hard cap evicts the oldest entry),
//! so a peer that never answers cannot grow the table without limit.

use std::collections::{HashMap, VecDeque};
use std::hash::Hash;
use std::time::{Duration, Instant};

/// Handle as seen on one transport connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ExtHandle(pub u32);

/// Handle as seen between the broker and a `TetraEntity`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct IntHandle(pub u32);

/// Monotonic handle source. Wraps around and skips 0, which is reserved as a
/// never-allocated sentinel.
#[derive(Debug, Default)]
pub struct HandleAllocator {
    next: u32,
}

impl HandleAllocator {
    pub fn new() -> Self {
        Self { next: 0 }
    }

    fn next_raw(&mut self) -> u32 {
        self.next = self.next.wrapping_add(1);
        if self.next == 0 {
            self.next = 1;
        }
        self.next
    }

    pub fn next_ext(&mut self) -> ExtHandle {
        ExtHandle(self.next_raw())
    }

    pub fn next_int(&mut self) -> IntHandle {
        IntHandle(self.next_raw())
    }
}

/// Bounded, self-expiring correlation table.
///
/// Insertion order and expiry order coincide because the TTL is constant, so
/// a single `VecDeque` is enough to find expired keys without scanning.
pub struct PendingMap<K, V> {
    entries: HashMap<K, V>,
    order: VecDeque<(Instant, K)>,
    ttl: Duration,
    capacity: usize,
}

impl<K: Copy + Eq + Hash, V> PendingMap<K, V> {
    pub fn new(ttl: Duration, capacity: usize) -> Self {
        Self {
            entries: HashMap::new(),
            order: VecDeque::new(),
            ttl,
            capacity,
        }
    }

    /// Insert a correlation entry. Returns the entry evicted to stay within
    /// `capacity`, if any; the caller is expected to fail it explicitly.
    #[must_use = "an evicted entry must be failed, not silently dropped"]
    pub fn insert(&mut self, key: K, value: V) -> Option<(K, V)> {
        if self.entries.insert(key, value).is_none() {
            self.order.push_back((Instant::now(), key));
        }
        if self.entries.len() > self.capacity {
            self.pop_oldest()
        } else {
            None
        }
    }

    pub fn remove(&mut self, key: &K) -> Option<V> {
        self.entries.remove(key)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Remove and return every entry older than the TTL.
    pub fn expire(&mut self) -> Vec<(K, V)> {
        let now = Instant::now();
        let mut expired = Vec::new();
        while let Some((at, key)) = self.order.front() {
            if now.duration_since(*at) < self.ttl {
                break;
            }
            let key = *key;
            self.order.pop_front();
            if let Some(value) = self.entries.remove(&key) {
                expired.push((key, value));
            }
        }
        expired
    }

    /// Remove and return every entry matching `pred`. Used to purge state
    /// belonging to a transport that just dropped its connection.
    pub fn take_matching(&mut self, pred: impl Fn(&K, &V) -> bool) -> Vec<(K, V)> {
        let keys: Vec<K> = self.entries.iter().filter(|(k, v)| pred(k, v)).map(|(k, _)| *k).collect();
        keys.into_iter().filter_map(|k| self.entries.remove(&k).map(|v| (k, v))).collect()
    }

    fn pop_oldest(&mut self) -> Option<(K, V)> {
        while let Some((_, key)) = self.order.pop_front() {
            if let Some(value) = self.entries.remove(&key) {
                return Some((key, value));
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_allocator_skips_zero_on_wrap() {
        let mut alloc = HandleAllocator { next: u32::MAX - 1 };
        assert_eq!(alloc.next_ext(), ExtHandle(u32::MAX));
        assert_eq!(alloc.next_ext(), ExtHandle(1));
    }

    #[test]
    fn test_insert_and_remove() {
        let mut map: PendingMap<u32, &str> = PendingMap::new(Duration::from_secs(10), 4);
        assert!(map.insert(1, "a").is_none());
        assert_eq!(map.remove(&1), Some("a"));
        assert!(map.remove(&1).is_none());
        assert!(map.is_empty());
    }

    #[test]
    fn test_capacity_evicts_oldest() {
        let mut map: PendingMap<u32, u32> = PendingMap::new(Duration::from_secs(10), 2);
        assert!(map.insert(1, 10).is_none());
        assert!(map.insert(2, 20).is_none());
        assert_eq!(map.insert(3, 30), Some((1, 10)));
        assert_eq!(map.len(), 2);
        assert!(map.remove(&1).is_none());
        assert_eq!(map.remove(&3), Some(30));
    }

    #[test]
    fn test_expire_returns_stale_entries_only() {
        let mut map: PendingMap<u32, u32> = PendingMap::new(Duration::ZERO, 16);
        let _ = map.insert(1, 10);
        let expired = map.expire();
        assert_eq!(expired, vec![(1, 10)]);
        assert!(map.is_empty());

        let mut map: PendingMap<u32, u32> = PendingMap::new(Duration::from_secs(60), 16);
        let _ = map.insert(1, 10);
        assert!(map.expire().is_empty());
        assert_eq!(map.len(), 1);
    }

    #[test]
    fn test_take_matching() {
        let mut map: PendingMap<u32, u32> = PendingMap::new(Duration::from_secs(60), 16);
        let _ = map.insert(1, 7);
        let _ = map.insert(2, 8);
        let _ = map.insert(3, 7);
        let mut taken = map.take_matching(|_, v| *v == 7);
        taken.sort();
        assert_eq!(taken, vec![(1, 7), (3, 7)]);
        assert_eq!(map.len(), 1);
    }

    #[test]
    fn test_removed_key_does_not_resurface_on_expire() {
        let mut map: PendingMap<u32, u32> = PendingMap::new(Duration::ZERO, 16);
        let _ = map.insert(1, 10);
        assert_eq!(map.remove(&1), Some(10));
        assert!(map.expire().is_empty());
    }
}

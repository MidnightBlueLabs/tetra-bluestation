//! Correlating a query sent to the network with the answer that arrives later.
//!
//! An entity that cannot finish handling something until a remote service
//! answers parks the work here, keyed by the handle it put on the query, and
//! picks it back up when the matching [`NetcomResponse`] arrives.
//!
//! [`NetcomResponse`]: tetra_netcom::protocols::netcom::response::NetcomResponse
//!
//! The table is bounded in both time and size, so a service that never answers
//! cannot wedge the entity or grow its memory without limit. Anything that
//! falls out either way surfaces through [`QueryTracker::take_lost`], which the
//! caller is expected to drain regularly — typically once per tick.

use std::time::Duration;

use crate::netcom::handles::PendingMap;

pub struct QueryTracker<C> {
    next_handle: u32,
    inflight: PendingMap<u32, C>,
    /// Contexts evicted by the size cap, waiting to be reported.
    lost: Vec<C>,
}

impl<C> QueryTracker<C> {
    pub fn new(ttl: Duration, capacity: usize) -> Self {
        Self {
            next_handle: 0,
            inflight: PendingMap::new(ttl, capacity),
            lost: Vec::new(),
        }
    }

    /// Allocate a handle for a query about to be sent, and remember how to
    /// resume once its answer arrives.
    pub fn start(&mut self, context: C) -> u32 {
        self.next_handle = self.next_handle.wrapping_add(1);
        if self.next_handle == 0 {
            self.next_handle = 1;
        }
        let handle = self.next_handle;

        if let Some((_, evicted)) = self.inflight.insert(handle, context) {
            self.lost.push(evicted);
        }
        handle
    }

    /// Match an answer back to the context that was waiting for it. `None`
    /// means the handle is unknown, which is either a duplicate answer or one
    /// that arrived after the context was given up on.
    pub fn finish(&mut self, handle: u32) -> Option<C> {
        self.inflight.remove(&handle)
    }

    /// Drain the contexts whose answer will never come: the ones that outlived
    /// the TTL, plus any pushed out by the size cap.
    pub fn take_lost(&mut self) -> Vec<C> {
        let mut lost = std::mem::take(&mut self.lost);
        lost.extend(self.inflight.expire().into_iter().map(|(_, context)| context));
        lost
    }

    pub fn len(&self) -> usize {
        self.inflight.len()
    }

    pub fn is_empty(&self) -> bool {
        self.inflight.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TTL: Duration = Duration::from_secs(60);

    #[test]
    fn test_round_trip() {
        let mut tracker: QueryTracker<&str> = QueryTracker::new(TTL, 8);
        let a = tracker.start("first");
        let b = tracker.start("second");
        assert_ne!(a, b);
        assert_eq!(tracker.len(), 2);

        assert_eq!(tracker.finish(b), Some("second"));
        assert_eq!(tracker.finish(a), Some("first"));
        assert!(tracker.is_empty());
    }

    #[test]
    fn test_unknown_or_duplicate_answer_is_refused() {
        let mut tracker: QueryTracker<&str> = QueryTracker::new(TTL, 8);
        let handle = tracker.start("ctx");
        assert_eq!(tracker.finish(handle), Some("ctx"));
        assert_eq!(tracker.finish(handle), None, "duplicate answer");
        assert_eq!(tracker.finish(handle + 99), None, "unknown handle");
    }

    #[test]
    fn test_expired_context_is_reported_once() {
        let mut tracker: QueryTracker<&str> = QueryTracker::new(Duration::ZERO, 8);
        tracker.start("ctx");

        assert_eq!(tracker.take_lost(), vec!["ctx"]);
        assert!(tracker.take_lost().is_empty(), "already reported");
        assert!(tracker.is_empty());
    }

    #[test]
    fn test_overflow_is_reported_not_dropped() {
        let mut tracker: QueryTracker<u32> = QueryTracker::new(TTL, 2);
        tracker.start(1);
        tracker.start(2);
        tracker.start(3);

        assert_eq!(tracker.take_lost(), vec![1], "oldest gives way");
        assert_eq!(tracker.len(), 2);
    }

    #[test]
    fn test_nothing_lost_while_answers_are_prompt() {
        let mut tracker: QueryTracker<u32> = QueryTracker::new(TTL, 2);
        for i in 0..10 {
            let handle = tracker.start(i);
            assert_eq!(tracker.finish(handle), Some(i));
        }
        assert!(tracker.take_lost().is_empty());
    }
}

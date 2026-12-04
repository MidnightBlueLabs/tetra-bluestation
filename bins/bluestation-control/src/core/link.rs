//! Request path from the core to one node session: a bounded outbound queue, and the
//! per-handle reply slots that route each response back to its waiter.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use crossbeam_channel::{Receiver, Sender, TrySendError, bounded};
use tetra_netcom::protocols::netcom::request::NetcomRequest;
use tetra_netcom::protocols::netcom::response::NetcomResponse;

use crate::core::error::ControlError;

/// Requests queued for a node beyond this are refused rather than buffered.
pub const LINK_QUEUE_CAPACITY: usize = 64;

/// Process-wide handle generator, so handles never collide across sessions.
static HANDLE_COUNTER: AtomicU32 = AtomicU32::new(1);

pub fn next_handle() -> u32 {
    HANDLE_COUNTER.fetch_add(1, Ordering::Relaxed)
}

type Pending = Arc<Mutex<HashMap<u32, Sender<NetcomResponse>>>>;

/// Sending side, held by the core while the session is up.
#[derive(Clone)]
pub struct Link {
    tx: Sender<NetcomRequest>,
    pending: Pending,
}

/// Session side: drains the queue onto the wire and fulfils reply slots.
pub struct LinkRx {
    rx: Receiver<NetcomRequest>,
    pending: Pending,
}

pub fn link() -> (Link, LinkRx) {
    let (tx, rx) = bounded(LINK_QUEUE_CAPACITY);
    let pending = Pending::default();
    (
        Link {
            tx,
            pending: pending.clone(),
        },
        LinkRx { rx, pending },
    )
}

impl Link {
    /// Queue a request and return its handle and the receiver of its single response.
    pub fn request(&self, make: impl FnOnce(u32) -> NetcomRequest) -> Result<(u32, Receiver<NetcomResponse>), ControlError> {
        let handle = next_handle();
        let (tx, rx) = bounded(1);
        self.pending.lock().unwrap().insert(handle, tx);
        match self.tx.try_send(make(handle)) {
            Ok(()) => Ok((handle, rx)),
            Err(e) => {
                self.cancel(handle);
                Err(match e {
                    TrySendError::Full(_) => ControlError::Busy,
                    TrySendError::Disconnected(_) => ControlError::Disconnected,
                })
            }
        }
    }

    /// Release a reply slot whose waiter gave up. A late response is then dropped.
    pub fn cancel(&self, handle: u32) {
        self.pending.lock().unwrap().remove(&handle);
    }
}

impl LinkRx {
    pub fn drain(&self, out: &mut Vec<NetcomRequest>) {
        out.extend(self.rx.try_iter());
    }

    /// Hand a response to its waiter. Returns false if nobody waits for this handle.
    pub fn fulfill(&self, resp: NetcomResponse) -> bool {
        match self.pending.lock().unwrap().remove(&resp.get_handle()) {
            Some(tx) => {
                let _ = tx.send(resp);
                true
            }
            None => false,
        }
    }

    /// Session ended: drop every reply slot so waiters see a disconnect.
    pub fn close(&self) {
        self.pending.lock().unwrap().clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn response_reaches_its_waiter_once() {
        let (link, rx) = link();
        let (handle, reply) = link.request(|handle| NetcomRequest::GetMsStates { handle }).unwrap();
        let mut sent = Vec::new();
        rx.drain(&mut sent);
        assert_eq!(sent.len(), 1);
        assert!(rx.fulfill(NetcomResponse::Ok { handle }));
        assert!(matches!(reply.recv().unwrap(), NetcomResponse::Ok { .. }));
        assert!(!rx.fulfill(NetcomResponse::Ok { handle }), "slot is released");
    }

    #[test]
    fn queue_is_bounded_and_failed_requests_release_their_slot() {
        let (link, rx) = link();
        for _ in 0..LINK_QUEUE_CAPACITY {
            link.request(|handle| NetcomRequest::GetMsStates { handle }).unwrap();
        }
        assert!(matches!(
            link.request(|handle| NetcomRequest::GetMsStates { handle }),
            Err(ControlError::Busy)
        ));
        assert_eq!(link.pending.lock().unwrap().len(), LINK_QUEUE_CAPACITY);
        rx.close();
        assert!(link.pending.lock().unwrap().is_empty());
    }

    #[test]
    fn close_disconnects_waiters() {
        let (link, rx) = link();
        let (_, reply) = link.request(|handle| NetcomRequest::GetMsStates { handle }).unwrap();
        rx.close();
        assert!(reply.recv().is_err());
    }
}

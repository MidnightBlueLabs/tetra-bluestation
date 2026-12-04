//! Thread-safe front of the core. Every connection thread feeds its messages in here and gets
//! its outbound queue from here; the core's outbox is delivered while the lock is held, so the
//! order of messages towards each connection is preserved.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, TrySendError};
use tracing::warn;

use crate::config::ClientProfile;
use crate::core::{ConnId, Core};

/// Messages queued towards one base station before further ones are dropped.
const PORT_CAPACITY: usize = 1024;

pub struct Switch {
    core: Core,
    ports: HashMap<ConnId, Sender<Vec<u8>>>,
    next_conn: ConnId,
}

pub type SharedSwitch = Arc<Mutex<Switch>>;

/// Lock the switch, carrying on after a panic in another connection thread.
pub fn lock(switch: &SharedSwitch) -> MutexGuard<'_, Switch> {
    switch.lock().unwrap_or_else(|e| e.into_inner())
}

impl Switch {
    pub fn new(core: Core) -> Self {
        Self {
            core,
            ports: HashMap::new(),
            next_conn: 1,
        }
    }

    /// Attach a newly authenticated base station; returns its id and outbound queue.
    pub fn connect(&mut self, profile: Arc<ClientProfile>) -> (ConnId, Receiver<Vec<u8>>) {
        let conn = self.next_conn;
        self.next_conn += 1;
        let (tx, rx) = crossbeam_channel::bounded(PORT_CAPACITY);
        self.ports.insert(conn, tx);
        self.core.attach(conn, profile);
        (conn, rx)
    }

    pub fn disconnect(&mut self, conn: ConnId) {
        self.ports.remove(&conn);
        self.core.detach(conn);
        self.dispatch();
    }

    pub fn handle(&mut self, conn: ConnId, data: &[u8], now: Instant) {
        self.core.handle(conn, data, now);
        self.dispatch();
    }

    pub fn tick(&mut self, now: Instant) {
        self.core.tick(now);
        self.dispatch();
    }

    fn dispatch(&mut self) {
        for (conn, data) in self.core.take_outbox() {
            let Some(port) = self.ports.get(&conn) else { continue };
            if let Err(TrySendError::Full(_)) = port.try_send(data) {
                warn!("conn {}: outbound queue full, dropping message", conn);
            }
        }
    }
}

/// Run the core's timers every `interval`, forever, on a background thread.
pub fn spawn_ticker(switch: SharedSwitch, interval: Duration) {
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(interval);
            lock(&switch).tick(Instant::now());
        }
    });
}

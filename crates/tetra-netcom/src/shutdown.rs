//! Closing connections at shutdown.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// How long [`NetcomShutdown::close`] waits for the workers to close their connections.
pub const CLOSE_TIMEOUT: Duration = Duration::from_secs(1);

/// Closes a set of connections before the process exits: the transport workers of a netcom
/// client, or the sessions of a server. Each peer then sees a WebSocket close instead of a
/// dropped connection; the threads are detached otherwise, and would be killed mid-connection.
/// Cloning shares the set.
#[derive(Clone, Default)]
pub struct NetcomShutdown {
    requested: Arc<AtomicBool>,
    workers: Arc<Mutex<Vec<JoinHandle<()>>>>,
}

impl NetcomShutdown {
    pub fn is_requested(&self) -> bool {
        self.requested.load(Ordering::Relaxed)
    }

    /// Track a connection's thread, which ends once it closed its connection after
    /// [`Self::close`]. Threads that already ended are forgotten.
    pub fn add_worker(&self, handle: JoinHandle<()>) {
        let mut workers = self.workers.lock().unwrap_or_else(|e| e.into_inner());
        workers.retain(|w| !w.is_finished());
        workers.push(handle);
    }

    /// Ask every thread to close its connection, and wait up to [`CLOSE_TIMEOUT`] for them.
    pub fn close(&self) {
        self.requested.store(true, Ordering::Relaxed);
        let deadline = Instant::now() + CLOSE_TIMEOUT;
        let workers = self.workers.lock().unwrap_or_else(|e| e.into_inner());
        while Instant::now() < deadline && !workers.iter().all(JoinHandle::is_finished) {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

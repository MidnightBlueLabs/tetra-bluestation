//! Ways of interfacing with the core. Each frontend depends only on the [`ControlCore`] facade.

#[cfg(feature = "web")]
pub mod web;

use std::sync::{Arc, Condvar, Mutex};

use crate::core::ControlCore;

/// Process-wide stop signal, shared by all frontends.
#[derive(Clone, Default)]
pub struct Shutdown(Arc<(Mutex<bool>, Condvar)>);

impl Shutdown {
    pub fn trigger(&self) {
        *self.0.0.lock().unwrap() = true;
        self.0.1.notify_all();
    }

    pub fn wait(&self) {
        let mut stopped = self.0.0.lock().unwrap();
        while !*stopped {
            stopped = self.0.1.wait(stopped).unwrap();
        }
    }
}

pub trait Frontend: Send {
    fn name(&self) -> &'static str;

    /// Run until the frontend ends on its own or `shutdown` is triggered.
    fn run(self: Box<Self>, core: ControlCore, shutdown: Shutdown) -> std::io::Result<()>;
}

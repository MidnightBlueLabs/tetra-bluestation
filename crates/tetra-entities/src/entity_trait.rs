//! [`TetraEntityTrait`], the interface between an entity and the [`MessageRouter`](crate::MessageRouter).

use crate::MessageQueue;
use as_any::AsAny;
use tetra_config::bluestation_bs::SharedConfig;
use tetra_core::tetra_entities::TetraEntity;
use tetra_saps::SapMsg;

/// An entity that the [`MessageRouter`](crate::MessageRouter) runs. The entity sends primitives
/// by queueing them on the [`MessageQueue`] passed to each callback.
pub trait TetraEntityTrait: AsAny {
    /// Which entity this is. The router delivers the primitives addressed to it here.
    fn entity(&self) -> TetraEntity;

    /// Handles a primitive addressed to this entity.
    fn rx_prim(&mut self, queue: &mut MessageQueue, message: SapMsg);

    /// Replaces the configuration. Not called by the router.
    #[allow(dead_code)]
    fn set_config(&mut self, _config: SharedConfig) {}

    /// Called at the start of each tick. Read the current downlink time from the `StackState`.
    fn tick_start(&mut self, _queue: &mut MessageQueue) {}

    /// Called at the end of each tick, before the router advances the shared network time.
    fn tick_end(&mut self, _queue: &mut MessageQueue) {}
}

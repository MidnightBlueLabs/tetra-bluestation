//! The [`MessageRouter`], which runs the entities of a stack and delivers the primitives they
//! queue. See the [crate documentation](crate#ticks) for the steps of a tick.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use tetra_config::bluestation_bs::{SharedConfig, StackState};
use tetra_core::{TdmaTime, tetra_entities::TetraEntity};
use tetra_saps::SapMsg;

use crate::TetraEntityTrait;

/// Where [`MessageQueue::push_prio`] puts a primitive.
#[derive(Default)]
pub enum MessagePrio {
    /// At the front: delivered next, before everything already queued.
    Immediate,
    /// At the back, as [`MessageQueue::push_back`] does.
    #[default]
    Normal,
}

/// The queue of primitives waiting for delivery. Entities queue the primitives they send here;
/// the router delivers them in queue order.
pub struct MessageQueue {
    messages: VecDeque<SapMsg>,
}

impl MessageQueue {
    pub fn new() -> Self {
        Self { messages: VecDeque::new() }
    }

    /// Queues a primitive behind all queued ones.
    pub fn push_back(&mut self, message: SapMsg) {
        self.messages.push_back(message);
    }

    /// Queues a primitive at the front or the back. An entity uses [`MessagePrio::Immediate`]
    /// when the primitive must reach its destination before primitives already queued, for
    /// example to configure LMAC before it decodes the next block of the same burst.
    pub fn push_prio(&mut self, message: SapMsg, prio: MessagePrio) {
        match prio {
            MessagePrio::Immediate => {
                // Insert at the front for immediate processing
                self.messages.push_front(message);
            }
            MessagePrio::Normal => {
                // Insert at the back for normal processing
                self.messages.push_back(message);
            }
        }
    }

    /// Takes the next primitive to deliver.
    pub fn pop_front(&mut self) -> Option<SapMsg> {
        self.messages.pop_front()
    }
}

/// Runs the entities of one stack on the calling thread: drives their tick callbacks and
/// delivers the primitives they queue. Holds at most one entity per [`TetraEntity`].
pub struct MessageRouter {
    /// While currently unused by the MessageRouter, this may change in the future
    /// As such, we provide the MessageRouter with a copy of the SharedConfig
    _config: SharedConfig,
    entities: HashMap<TetraEntity, Box<dyn TetraEntityTrait>>,
    msg_queue: MessageQueue,

    state: StackState,
}

impl MessageRouter {
    /// Creates a router without entities. `state` must be the [`StackState`] the entities share,
    /// as the router advances its downlink time.
    pub fn new(config: SharedConfig, state: StackState) -> Self {
        Self {
            entities: HashMap::new(),
            msg_queue: MessageQueue { messages: VecDeque::new() },
            _config: config,
            state,
        }
    }

    /// Sets the shared downlink time, including recovered monitor slot times.
    pub fn set_dl_time(&mut self, ts: TdmaTime) {
        self.state.set_dl_time(ts);
    }

    /// Adds an entity, replacing any registered entity of the same [`TetraEntity`].
    pub fn register_entity(&mut self, entity: Box<dyn TetraEntityTrait>) {
        let comp_type = entity.entity();
        tracing::debug!("register_entity {:?}", comp_type);
        self.entities.insert(comp_type, entity);
    }

    /// Returns a mut ref to a component of the requested type
    pub fn get_entity(&mut self, comp: TetraEntity) -> Option<&mut dyn TetraEntityTrait> {
        self.entities.get_mut(&comp).map(|entity| entity.as_mut())
    }

    /// Queues a primitive from outside the stack, behind all queued ones.
    pub fn submit_message(&mut self, message: SapMsg) {
        tracing::debug!(
            "submit_message {:?}: {:?} -> {:?}",
            message.get_sap(),
            message.get_source(),
            message.get_dest()
        );
        self.msg_queue.push_back(message);
    }

    /// Delivers the next queued primitive, if any, to its destination entity. A primitive for an
    /// entity that is not registered is logged and dropped.
    pub fn deliver_message(&mut self) {
        let message = self.msg_queue.pop_front();
        if let Some(message) = message {
            tracing::debug!(
                "deliver_message: got {:?}: {:?} -> {:?}",
                message.get_sap(),
                message.get_source(),
                message.get_dest()
            );

            // Determine the destination entity
            let dest = message.get_dest();

            // Check if the destination entity registered and deliver if found
            if let Some(entity) = self.entities.get_mut(dest) {
                entity.rx_prim(&mut self.msg_queue, message);
            } else {
                tracing::warn!(
                    "deliver_message: entity {:?} not found for {:?}: {:?} -> {:?}",
                    dest,
                    message.get_sap(),
                    message.get_source(),
                    message.get_dest()
                );
            }
        }
    }

    /// Delivers primitives until the queue is empty, including those queued during delivery.
    pub fn deliver_all_messages(&mut self) {
        while !self.msg_queue.messages.is_empty() {
            self.deliver_message();
        }
    }

    /// Number of queued primitives.
    pub fn get_msgqueue_len(&self) -> usize {
        self.msg_queue.messages.len()
    }

    /// Calls [`tick_start`](TetraEntityTrait::tick_start) on every entity, in no particular
    /// order. Primitives they queue are not delivered yet.
    pub fn tick_start(&mut self) {
        tracing::info!("--- tick dl {} ----------------------------", self.state.get_dl_time());

        // Call tick on all entities
        for entity in self.entities.values_mut() {
            entity.tick_start(&mut self.msg_queue);
        }
    }

    /// Ends the tick: calls [`tick_end`](TetraEntityTrait::tick_end) on the LLC, then on the
    /// UMAC, then on all other entities in no particular order, delivering all queued primitives
    /// after each of these stages. Then advances the downlink time by one timeslot.
    pub fn tick_end(&mut self) {
        tracing::debug!("############################ end-of-tick ############################");

        // Llc should send down outstanding BL-ACKs
        let target = TetraEntity::Llc;
        if let Some(entity) = self.entities.get_mut(&target) {
            tracing::trace!("tick_end for entity {:?}", target);
            entity.tick_end(&mut self.msg_queue);
        }
        self.deliver_all_messages();

        // Umac should finalize any resources and send down to Lmac
        let target = TetraEntity::Umac;
        if let Some(entity) = self.entities.get_mut(&target) {
            tracing::trace!("tick_end for entity {:?}", target);
            entity.tick_end(&mut self.msg_queue);
        }
        self.deliver_all_messages();

        // Then call tick_end on all other entities
        for entity in self.entities.values_mut() {
            let entity_id = entity.entity();
            if entity_id == TetraEntity::Llc || entity_id == TetraEntity::Umac {
                continue;
            }
            entity.tick_end(&mut self.msg_queue);
        }
        self.deliver_all_messages();

        // Advance only after all callbacks and messages have used this tick's time.
        self.state.set_dl_time(self.state.get_dl_time().add_timeslots(1));
    }

    /// Runs ticks, each a [`tick_start`](Self::tick_start), delivery of all queued primitives
    /// and a [`tick_end`](Self::tick_end): `num_ticks` of them, or forever if None. If `running`
    /// is given, the loop also exits before the next tick once the flag is false (e.g. set by a
    /// Ctrl+C handler), allowing entities to be dropped cleanly. Ticks are not paced.
    pub fn run_stack(&mut self, num_ticks: Option<usize>, running: Option<Arc<AtomicBool>>) {
        let mut ticks: usize = 0;

        loop {
            // Check if we've been asked to stop (e.g. Ctrl+C)
            if let Some(ref flag) = running {
                if !flag.load(Ordering::Relaxed) {
                    // Not eprintln!: it panics if the output is gone, e.g. a `| tee` killed by the
                    // same Ctrl-C, which would end the process before its connections are closed.
                    tracing::info!("shutting down");
                    break;
                }
            }

            // Send tick_start event
            self.tick_start();

            // Deliver messages until queue empty
            while self.get_msgqueue_len() > 0 {
                self.deliver_all_messages();
            }

            // Send tick_end event and process final messages
            self.tick_end();

            // Check if we should stop
            ticks += 1;
            if let Some(num_ticks) = num_ticks {
                if ticks >= num_ticks {
                    break;
                }
            }
        }
    }
}

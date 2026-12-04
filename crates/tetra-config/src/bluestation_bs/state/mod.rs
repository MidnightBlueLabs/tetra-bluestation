//! [`StackState`]: the mutable state shared by the entities of a stack.
//!
//! It is single-threaded (`Rc<RefCell<..>>`), and clones share the same state. Code outside the
//! stack thread reads the downlink time through [`GlobalState::dl_time_mirror`].
//!
//! Components and their access:
//!
//! - [`GlobalState`], [`CryptoState`], [`CircuitStore`], [`SubscriberStore`]: `with_*` takes the
//!   component out for the duration of the closure, so other components can be accessed inside
//!   it, but taking the same component again panics. `take_*` and `put_*` do the same in two
//!   steps.
//! - [`GroupStore`], [`FullSubscriberDb`]: retrieved from the subscriber service, `None` until
//!   then. Their `with_*` accessors hold a shared borrow of the whole state, as does
//!   [`StackState::read`], so the accessors of the other components panic inside them.

use std::{cell::RefCell, rc::Rc};

use tetra_core::TdmaTime;

pub use circuits::*;
pub use full_subscriber_db::FullSubscriberDb;
pub use global_state::GlobalState;
pub use groups::GroupStore;
pub use subscribers::{Subscriber, SubscriberStore};
pub use timeslot_alloc::*;

use crate::bluestation_bs::{SharedConfig, crypto::CryptoState};

pub mod circuits;
pub mod crypto;
pub mod full_subscriber_db;
pub mod global_state;
pub mod groups;
pub mod subscribers;
pub mod timeslot_alloc;

/// The components behind a [`StackState`].
#[derive(Debug)]
pub struct InternalStateInner {
    /// Assorted stack state information such as LST bit
    pub global_state: Option<GlobalState>,

    /// Network security class and keystores
    pub crypto: Option<CryptoState>,

    /// Circuits and calls
    pub circuits: Option<CircuitStore>,

    /// Subscribers and attached groups
    pub subscribers: Option<SubscriberStore>,

    /// Groups retrieved from the subscriber service. Unlike the other components, None means
    /// not (yet) retrieved, so this one is accessed through `set_groups` and `with_groups`.
    pub groups: Option<GroupStore>,

    /// All subscribers known to the subscriber service. Like `groups`, None means not (yet)
    /// retrieved; accessed through `set_full_subscriber_db` and `with_full_subscriber_db`.
    pub full_subscriber_db: Option<FullSubscriberDb>,
}

impl Default for InternalStateInner {
    fn default() -> Self {
        Self {
            global_state: Some(GlobalState::default()),
            crypto: Some(CryptoState::default()),
            circuits: Some(CircuitStore::default()),
            subscribers: Some(SubscriberStore::default()),
            groups: None,
            full_subscriber_db: None,
        }
    }
}

/// Mutable state shared by the entities of a stack; see the [module docs](self).
#[derive(Debug, Clone)]
pub struct StackState {
    shared: Rc<RefCell<InternalStateInner>>,
}

impl StackState {
    pub fn from_initial_state(initial: InternalStateInner) -> StackState {
        let shared = Rc::new(RefCell::new(initial));
        StackState { shared }
    }

    pub fn new() -> StackState {
        let initial = InternalStateInner::default();
        Self::from_initial_state(initial)
    }

    pub fn from_config(config: SharedConfig) -> StackState {
        // Make default state
        let ret = Self::new();

        // Populate LST from config if brew is disabled
        if config.config().brew.is_none() {
            ret.with_global_state(|s| s.network_connected = config.config().cell.system_wide_services);
        }

        ret
    }

    // pub fn update<F>(&self, f: F)
    // where
    //     F: FnOnce(&mut InternalStateInner),
    // {
    //     let mut state = self.shared.borrow_mut();
    //     f(&mut state);
    // }

    pub fn read<R, F>(&self, f: F) -> R
    where
        F: FnOnce(&InternalStateInner) -> R,
    {
        let state = self.shared.borrow();
        f(&state)
    }

    pub fn get_dl_time(&self) -> TdmaTime {
        self.with_global_state(|s| s.dl_time)
    }

    pub fn set_dl_time(&self, dl_time: TdmaTime) {
        self.with_global_state(|s| {
            s.dl_time = dl_time;
            if let Some(mirror) = &s.dl_time_mirror {
                mirror.store(dl_time);
            }
        });
    }

    pub fn take_global_state(&self) -> GlobalState {
        let mut state = self.shared.borrow_mut();
        match state.global_state.take() {
            None => panic!("GlobalState could not be taken - someone else didn't put it back?"),
            Some(x) => x,
        }
    }

    pub fn put_global_state(&self, global_state: GlobalState) {
        let mut state = self.shared.borrow_mut();
        match state.global_state.replace(global_state) {
            Some(_) => panic!("GlobalState already there upon put_circuits"),
            None => {}
        }
    }

    pub fn with_global_state<R, F>(&self, f: F) -> R
    where
        F: FnOnce(&mut GlobalState) -> R,
    {
        let mut global_state = self.take_global_state();
        let out = f(&mut global_state);
        self.put_global_state(global_state);
        out
    }

    pub fn take_crypto_state(&self) -> CryptoState {
        let mut state = self.shared.borrow_mut();
        match state.crypto.take() {
            None => panic!("CryptoState could not be taken - someone else didn't put it back?"),
            Some(x) => x,
        }
    }

    pub fn put_crypto_state(&self, crypto_state: CryptoState) {
        let mut state = self.shared.borrow_mut();
        match state.crypto.replace(crypto_state) {
            Some(_) => panic!("CryptoState already there upon put_crypto_state"),
            None => {}
        }
    }

    pub fn with_crypto_state<R, F>(&self, f: F) -> R
    where
        F: FnOnce(&mut CryptoState) -> R,
    {
        let mut global_state = self.take_crypto_state();
        let out = f(&mut global_state);
        self.put_crypto_state(global_state);
        out
    }

    pub fn take_circuits(&self) -> CircuitStore {
        let mut state = self.shared.borrow_mut();
        match state.circuits.take() {
            None => panic!("CircuitStore could not be taken - someone else didn't put it back?"),
            Some(x) => x,
        }
    }

    pub fn put_circuits(&self, circuits: CircuitStore) {
        let mut state = self.shared.borrow_mut();
        match state.circuits.replace(circuits) {
            Some(_) => panic!("CircuitStore already there upon put_circuits"),
            None => {}
        }
    }

    pub fn with_circuits<R, F>(&self, f: F) -> R
    where
        F: FnOnce(&mut CircuitStore) -> R,
    {
        let mut circuits = self.take_circuits();
        let out = f(&mut circuits);
        self.put_circuits(circuits);
        out
    }

    pub fn take_subscribers(&self) -> SubscriberStore {
        let mut state = self.shared.borrow_mut();
        match state.subscribers.take() {
            None => panic!("SubscriberStore could not be taken - someone else didn't put it back?"),
            Some(x) => x,
        }
    }

    pub fn put_subscribers(&self, subscribers: SubscriberStore) {
        let mut state = self.shared.borrow_mut();
        match state.subscribers.replace(subscribers) {
            Some(_) => panic!("SubscriberStore already there upon put_circuits"),
            None => {}
        }
    }

    pub fn with_subscribers<R, F>(&self, f: F) -> R
    where
        F: FnOnce(&mut SubscriberStore) -> R,
    {
        let mut subscribers = self.take_subscribers();
        let out = f(&mut subscribers);
        self.put_subscribers(subscribers);
        out
    }

    pub fn set_groups(&self, groups: GroupStore) {
        self.shared.borrow_mut().groups = Some(groups);
    }

    /// Read access to the groups, None if not (yet) retrieved. Other state components
    /// can't be accessed from within `f`.
    pub fn with_groups<R, F>(&self, f: F) -> R
    where
        F: FnOnce(Option<&GroupStore>) -> R,
    {
        let state = self.shared.borrow();
        f(state.groups.as_ref())
    }

    pub fn set_full_subscriber_db(&self, db: FullSubscriberDb) {
        self.shared.borrow_mut().full_subscriber_db = Some(db);
    }

    /// Read access to the full subscriber database, None if not (yet) retrieved. Other state
    /// components can't be accessed from within `f`.
    pub fn with_full_subscriber_db<R, F>(&self, f: F) -> R
    where
        F: FnOnce(Option<&FullSubscriberDb>) -> R,
    {
        let state = self.shared.borrow();
        f(state.full_subscriber_db.as_ref())
    }
}

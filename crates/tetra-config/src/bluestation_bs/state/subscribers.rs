//! [`SubscriberStore`]: the MSes registered on this cell and the groups they attached to.

use std::collections::{HashMap, HashSet};
use std::time::SystemTime;

use tetra_crypto::components::aie::{AieAlg, keys::Dck};
use tetra_pdus::mm::{enums::energy_saving_mode::EnergySavingMode, fields::class_of_ms::ClassOfMs};

/// A subscriber accepted onto the cell. Subscribers still going through
/// registration (and authentication) are tracked by MM and only enter the
/// store once accepted.
#[derive(Debug)]
pub struct Subscriber {
    pub issi: u32,
    pub attached_groups: HashSet<u32>,
    pub energy_saving_mode: EnergySavingMode,
    pub class_of_ms: Option<ClassOfMs>,
    /// The last accepted registration was authenticated.
    pub authenticated: bool,
    /// Wall-clock time the subscriber first registered; kept across re-registrations.
    pub registered_at: SystemTime,
    /// Negotiated air-interface cipher; None for class 1 operation.
    cipher: Option<AieAlg>,
    /// Derived during authentication; used in class 3. Subscriber DCK key
    dck: Option<Dck>,
}

impl Subscriber {
    pub fn new(issi: u32) -> Self {
        Subscriber {
            issi,
            attached_groups: HashSet::new(),
            energy_saving_mode: EnergySavingMode::StayAlive,
            class_of_ms: None,
            authenticated: false,
            registered_at: SystemTime::now(),
            cipher: None,
            dck: None,
        }
    }

    /// Set the DCK resulting from a successful authentication of this MS
    pub fn set_dck(&mut self, dck: Dck) {
        self.dck = Some(dck);
    }

    /// Only for authenticated clients in class3 networks
    pub fn get_dck(&self) -> Option<&Dck> {
        self.dck.as_ref()
    }

    pub fn get_cipher(&self) -> Option<AieAlg> {
        self.cipher
    }

    /// DCK and cipher of the negotiated air interface encryption context, None if the MS operates
    /// in clear. The MS encrypts all its signalling with these (TS 100 392-7 clause 6.5.0).
    pub fn aie_context(&self) -> Option<(&Dck, AieAlg)> {
        Some((self.dck.as_ref()?, self.cipher?))
    }
}

#[derive(Debug, Default)]
pub struct SubscriberStore {
    /// All locally registered MSes, keyed by ISSI
    subscribers: HashMap<u32, Subscriber>,
    /// All groups that currently have locally attached MSes
    attached_groups: HashSet<u32>,
    // Likely remotely registered MSes
    // remote_subscribers: HashSet<u32>,
    // Groups that likely have remotely attached MSes
    // remote_groups: HashSet<u32>,
}

impl SubscriberStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// Registered on this cell.
    pub fn is_registered(&self, issi: u32) -> bool {
        self.subscribers.contains_key(&issi)
    }

    /// All locally registered subscribers, keyed by ISSI.
    pub fn get_subscribers(&self) -> &HashMap<u32, Subscriber> {
        &self.subscribers
    }

    /// Register a subscriber that was accepted onto the cell. An already
    /// registered subscriber keeps its state, group attachments included; a
    /// `dck` from a fresh authentication replaces the previous one.
    /// The negotiated cipher and the authenticated flag are updated on every
    /// successful registration; a registration is authenticated if it yields a `dck`.
    /// Returns true if the subscriber was not registered before.
    pub fn register(&mut self, issi: u32, dck: Option<Dck>, cipher: Option<AieAlg>) -> bool {
        let mut newly_registered = false;
        let subscriber = self.subscribers.entry(issi).or_insert_with(|| {
            newly_registered = true;
            Subscriber::new(issi)
        });
        subscriber.authenticated = dck.is_some();
        if let Some(dck) = dck {
            subscriber.dck = Some(dck);
        }
        subscriber.cipher = cipher;
        newly_registered
    }

    pub fn set_dck(&mut self, issi: u32, dck: Dck) -> bool {
        match self.get_subscriber_mut(issi) {
            Some(subscriber) => {
                subscriber.dck = Some(dck);
                true
            }
            None => false,
        }
    }

    /// Replaces the DCK and cipher of a subscriber that already has an encryption context.
    /// Returns false if it has none, or already uses this DCK.
    pub fn replace_aie_context(&mut self, issi: u32, dck: &Dck, cipher: Option<AieAlg>) -> bool {
        match self.subscribers.get_mut(&issi) {
            Some(subscriber) if subscriber.dck.as_ref().is_some_and(|old| old.key != dck.key) => {
                subscriber.dck = Some(dck.clone());
                subscriber.cipher = cipher;
                true
            }
            _ => false,
        }
    }

    /// Returns false if the subscriber is not in the store.
    pub fn set_energy_saving_mode(&mut self, issi: u32, mode: EnergySavingMode) -> bool {
        match self.get_subscriber_mut(issi) {
            Some(subscriber) => {
                subscriber.energy_saving_mode = mode;
                true
            }
            None => false,
        }
    }

    /// Returns false if the subscriber is not in the store.
    pub fn set_class_of_ms(&mut self, issi: u32, class: Option<ClassOfMs>) -> bool {
        match self.get_subscriber_mut(issi) {
            Some(subscriber) => {
                subscriber.class_of_ms = class;
                true
            }
            None => false,
        }
    }

    /// Gets a mut ref to a subscriber.
    pub fn get_subscriber_mut(&mut self, issi: u32) -> Option<&mut Subscriber> {
        self.subscribers.get_mut(&issi)
    }

    /// Gets a ref to a subscriber.
    pub fn get_subscriber(&self, issi: u32) -> Option<&Subscriber> {
        self.subscribers.get(&issi)
    }

    /// Deregisters a registered subscriber. Returns None if not found
    pub fn deregister(&mut self, issi: u32) -> Option<Subscriber> {
        if let Some(subscriber) = self.subscribers.remove(&issi) {
            for gssi in &subscriber.attached_groups {
                let still_has_members = self.subscribers.values().any(|s| s.attached_groups.contains(gssi));
                if !still_has_members {
                    self.attached_groups.remove(gssi);
                }
            }
            Some(subscriber)
        } else {
            None
        }
    }

    /// Attaches client to a group.
    /// Returns None if client not registered
    /// Returns Some(true) if newly attached
    /// Returns Some(false) if the client was already attached
    pub fn group_attach(&mut self, issi: u32, gssi: u32) -> Option<bool> {
        // Add to this subscribers attached group list
        let newly_attached = self.get_subscriber_mut(issi)?.attached_groups.insert(gssi);

        // Add to global attached groups list
        self.attached_groups.insert(gssi);
        Some(newly_attached)
    }

    /// Detaches a client from a group
    /// Returns None if client not currently registered or not attached to the group
    /// Returns Some(true)if detached but still other clients remain attached to the gssi
    /// Returns Some(false) if detached and no more clients are attached to the gssi
    pub fn group_detach(&mut self, issi: u32, gssi: u32) -> Option<bool> {
        // Get subscriber
        let subscriber = match self.get_subscriber_mut(issi) {
            None => return None,
            Some(s) => s,
        };

        // Remove from subscriber attached groups
        match subscriber.attached_groups.remove(&gssi) {
            false => return None, // not found
            true => {}
        }

        // Remove from global attached groups if no one left attached
        let still_has_members = self.subscribers.values().any(|s| s.attached_groups.contains(&gssi));
        if !still_has_members {
            self.attached_groups.remove(&gssi);
        };
        Some(still_has_members)
    }

    /// Detaches a subscriber from all attached groups.
    /// Returns None if subscriber not registered
    /// Returns Some(true) if successful
    pub fn group_detach_all(&mut self, issi: u32) -> Option<bool> {
        // Get subscriber
        let subscriber = match self.get_subscriber_mut(issi) {
            None => return None,
            Some(s) => s,
        };

        // Get copy of groups
        let groups = subscriber.attached_groups.clone();

        // Detach from all
        for gssi in groups {
            let _ = self.group_detach(issi, gssi);
        }

        Some(true)
    }

    /// Gets a copy of the groups to which user is attached
    pub fn get_attached_groups(&self, issi: u32) -> Option<HashSet<u32>> {
        // Get subscriber
        let subscriber = match self.get_subscriber(issi) {
            None => return None,
            Some(s) => s,
        };

        Some(subscriber.attached_groups.clone())
    }

    /// The group has LOCAL attached members
    pub fn group_has_local_attached_mses(&self, gssi: u32) -> bool {
        self.attached_groups.contains(&gssi)
    }
}

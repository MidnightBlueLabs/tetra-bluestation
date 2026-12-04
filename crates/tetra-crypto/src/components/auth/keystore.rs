//! In-memory store of authentication keys K that releases only derived session keys.

use std::{collections::HashMap, fmt::Debug};

use crate::{
    components::auth::keys::{K, Ks, Ksp},
    random,
};

/// Authentication keys K by ISSI, in the role of an authentication centre: K itself cannot be
/// read back, only the session keys KS and KS' derived from it with a fresh random seed RS
/// (TS 100 392-7 clause 4.1.1).
#[derive(Debug)]
pub struct AuthKeystore {
    // The MNI of the network to which this keystore pertains
    // mni: u32,
    /// All keys K, keyed by issi
    keys_k: HashMap<u32, K>,
}

impl AuthKeystore {
    /// Creates an empty keystore.
    pub fn new() -> Self {
        AuthKeystore {
            // mni,
            keys_k: HashMap::new(),
        }
    }

    /// Add a key K to the keystore
    pub fn k_insert(&mut self, issi: u32, key: K) {
        self.keys_k.insert(issi, key);
    }

    /// Remove a key K from the keystore
    pub fn k_remove(&mut self, issi: u32) -> Option<K> {
        self.keys_k.remove(&issi)
    }

    /// Retrieves KS and KS' for a randomly generated RS.
    /// Ensures key K never leaves the datastore
    ///
    /// Returns `(KS, KS', RS)`, or `None` if no K is stored for `issi`. KS comes from TA11
    /// and KS' from TA21. The caller sends RS to the MS in D-AUTHENTICATION DEMAND, so the MS
    /// can derive the same session keys.
    pub fn k_derive_auth_keys(&self, issi: u32) -> Option<(Ks, Ksp, [u8; 10])> {
        // Retrieve key K or return None
        let k = self.keys_k.get(&issi)?;

        // Randomly generate RS and compute KS, KS' using the MS key K
        let rs = random::gen_cs_rand80();
        let ks = Ks {
            key: tetra_crypto_prims::taa1::ta11(&k.key, &rs),
        };
        let ksp = Ksp {
            key: tetra_crypto_prims::taa1::ta21(&k.key, &rs),
        };
        Some((ks, ksp, rs))
    }
}

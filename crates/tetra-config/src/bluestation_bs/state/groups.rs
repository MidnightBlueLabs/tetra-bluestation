//! [`GroupStore`]: the groups known to the subscriber service, with their AIE algorithm.

use std::collections::HashMap;

use tetra_core::AieAlg;
use tetra_crypto::components::aie;
use tetra_netcom::protocols::netcom::convert::FromWire;
use tetra_netcom::protocols::netcom::subscriber_service::GroupRecord;

/// Groups known to the subscriber service, keyed by GSSI
#[derive(Debug, Default)]
pub struct GroupStore {
    groups: HashMap<u32, GroupRecord>,
}

impl GroupStore {
    pub fn from_records(records: Vec<GroupRecord>) -> Self {
        Self {
            groups: records.into_iter().map(|g| (g.gssi, g)).collect(),
        }
    }

    pub fn get(&self, gssi: u32) -> Option<&GroupRecord> {
        self.groups.get(&gssi)
    }

    /// Air interface encryption algorithm of a group, None for a clear or unknown group. A group
    /// configured with an algorithm that is not compiled into this build is treated as clear.
    pub fn aie_alg(&self, gssi: u32) -> Option<AieAlg> {
        Option::<AieAlg>::from_wire(&self.get(gssi)?.aie_alg).filter(|alg| aie::is_compiled(*alg))
    }

    pub fn len(&self) -> usize {
        self.groups.len()
    }

    pub fn is_empty(&self) -> bool {
        self.groups.is_empty()
    }
}

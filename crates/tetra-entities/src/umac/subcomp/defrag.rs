use tetra_core::{BitBuffer, SsiType, TdmaTime, TetraAddress};

const DEFRAG_BUF_INITIAL_LEN: usize = 512;

#[derive(Debug, PartialEq)]
pub enum DefragBufferState {
    Inactive,
    Active,
    Complete,
}

pub struct DefragBuffer {
    pub state: DefragBufferState,
    pub addr: TetraAddress,
    pub t_first: TdmaTime,
    pub t_last: TdmaTime,
    pub num_frags: usize,
    /// Set if the first fragment was encrypted, which applies to all fragments
    pub encrypted: bool,
    pub buffer: BitBuffer,
}

impl DefragBuffer {
    pub fn new() -> Self {
        Self {
            state: DefragBufferState::Inactive,
            addr: TetraAddress {
                ssi: 0,
                ssi_type: SsiType::Issi,
            },
            t_first: TdmaTime::default(),
            t_last: TdmaTime::default(),
            num_frags: 0,
            encrypted: false,
            buffer: BitBuffer::new_autoexpand(DEFRAG_BUF_INITIAL_LEN),
        }
    }

    pub fn reset(&mut self) {
        self.state = DefragBufferState::Inactive;
        self.addr = TetraAddress {
            ssi: 0,
            ssi_type: SsiType::Issi,
        };
        self.t_first = TdmaTime::default();
        self.t_last = TdmaTime::default();
        self.num_frags = 0;
        self.encrypted = false;
        self.buffer = BitBuffer::new_autoexpand(DEFRAG_BUF_INITIAL_LEN);
    }
}

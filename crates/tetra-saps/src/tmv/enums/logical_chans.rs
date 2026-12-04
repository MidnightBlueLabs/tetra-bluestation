//! Logical channels at the lower MAC boundary.

use std::fmt;

/// Logical channels as defined in the standard
///
/// Phase modulation logical channels (clause 19.2.4) as used at the TMV-SAP, with the signalling
/// channel split into its half slot and full slot variants.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LogicalChannel {
    /// Access Assignment CHannel
    Aach,

    /// Signalling Channel (half slot, downlink)
    SchHd,
    /// Signalling Channel (full slot)
    SchF,
    /// STealing Channel (half slot)
    Stch,
    /// Signalling Channel (half slot, uplink)
    SchHu,

    /// Traffic Channel (Voice)
    TchS,
    /// Traffic Channel, net rate 2,4 kbit/s (TCH/2,4)
    Tch24,
    /// Traffic Channel, net rate 4,8 kbit/s (TCH/4,8)
    Tch48,
    /// Traffic Channel, net rate 7,2 kbit/s (TCH/7,2)
    Tch72,

    /// Broadcast Synchronization Channel
    Bsch,
    /// Broadcast Network Channel
    Bnch,

    /// BS Linearization CHannel (downlink)
    Blch,
    /// Common Linearization Channel (uplink)
    Clch,
}

impl LogicalChannel {
    /// Returns true if channel is a traffic channel (TCH/S, TCH/2,4, TCH/4,8 or TCH/7,2)
    pub fn is_traffic(self) -> bool {
        matches!(
            self,
            LogicalChannel::TchS | LogicalChannel::Tch24 | LogicalChannel::Tch48 | LogicalChannel::Tch72
        )
    }

    /// Returns true if channel is a control channel: AACH, BSCH, BNCH, SCH/HD, SCH/F, STCH or
    /// SCH/HU
    pub fn is_control_channel(self) -> bool {
        match self {
            LogicalChannel::Aach | // Odd one since very different decoding, but actually part of CP
            LogicalChannel::Bsch | // Also not containing regular mac blocks but still CP
            LogicalChannel::Bnch |
            LogicalChannel::SchHd |
            LogicalChannel::SchF |
            LogicalChannel::Stch |
            LogicalChannel::SchHu => true,
            _ => false,
        }
    }

    /// Returns true if channel is a linearization channel
    pub fn is_linearization_channel(self) -> bool {
        self == LogicalChannel::Clch || self == LogicalChannel::Blch
    }

    /// Returns true if channel may be encountered on the downlink
    pub fn is_dl_channel(self) -> bool {
        match self {
            LogicalChannel::Aach
            | LogicalChannel::SchHd
            | LogicalChannel::SchF
            | LogicalChannel::Stch
            | LogicalChannel::Bsch
            | LogicalChannel::Bnch
            | LogicalChannel::Blch
            | LogicalChannel::TchS
            | LogicalChannel::Tch24
            | LogicalChannel::Tch48
            | LogicalChannel::Tch72 => true,
            LogicalChannel::SchHu | LogicalChannel::Clch => false,
        }
    }

    /// Returns true if channel may be encountered on the uplink
    pub fn is_ul_channel(self) -> bool {
        match self {
            LogicalChannel::SchHu
            | LogicalChannel::SchF
            | LogicalChannel::Stch
            | LogicalChannel::Clch
            | LogicalChannel::TchS
            | LogicalChannel::Tch24
            | LogicalChannel::Tch48
            | LogicalChannel::Tch72 => true,
            LogicalChannel::Aach | LogicalChannel::SchHd | LogicalChannel::Bsch | LogicalChannel::Bnch | LogicalChannel::Blch => false,
        }
    }
}

impl fmt::Display for LogicalChannel {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let name = match self {
            LogicalChannel::Aach => "AACH",
            LogicalChannel::SchHd => "SCH (half slot, downlink)",
            LogicalChannel::SchF => "SCH (full slot)",
            LogicalChannel::Stch => "STCH",
            LogicalChannel::SchHu => "SCH (half slot, uplink)",
            LogicalChannel::TchS => "TCH (Voice)",
            LogicalChannel::Tch24 => "TCH (2.4 kbps)",
            LogicalChannel::Tch48 => "TCH (4.8 kbps)",
            LogicalChannel::Tch72 => "TCH (7.2 kbps)",
            LogicalChannel::Bsch => "BSCH",
            LogicalChannel::Bnch => "BNCH",
            LogicalChannel::Blch => "BLCH",
            LogicalChannel::Clch => "CLCH",
        };
        write!(f, "{}", name)
    }
}

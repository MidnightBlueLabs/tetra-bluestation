use crate::telemetry::{TelemetryEvent, TelemetryEventType};

impl TelemetryEventType {
    /// Bit position in the `SubscriptionRegistry` bitmap of `tetra-netcom`. Must be unique
    /// per variant and below 64.
    #[inline]
    pub const fn bit(self) -> u64 {
        1u64 << self.bit_index()
    }

    #[inline]
    const fn bit_index(self) -> u32 {
        match self {
            TelemetryEventType::MsState => 0,
            TelemetryEventType::SystemState => 1,
            TelemetryEventType::CallState => 2,
            TelemetryEventType::Connectivity => 3,
            TelemetryEventType::Custom => 4,
        }
    }
}

impl TelemetryEvent {
    /// Subscription type this event belongs to.
    pub fn get_type(&self) -> TelemetryEventType {
        match self {
            TelemetryEvent::MsRegistration { .. }
            | TelemetryEvent::MsDeregistration { .. }
            | TelemetryEvent::MsGroupAttach { .. }
            | TelemetryEvent::MsGroupDetach { .. } => TelemetryEventType::MsState,
            TelemetryEvent::SystemState(_) => TelemetryEventType::SystemState,
            TelemetryEvent::CallStarted { .. } | TelemetryEvent::CallUpdated { .. } | TelemetryEvent::CallEnded { .. } => {
                TelemetryEventType::CallState
            }
            TelemetryEvent::EndpointStateChanged { .. } | TelemetryEvent::InboundSessionChanged { .. } => TelemetryEventType::Connectivity,
            TelemetryEvent::Custom { .. } => TelemetryEventType::Custom,
        }
    }
}

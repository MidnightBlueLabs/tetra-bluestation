// PDU fields
pub mod basic_slotgrant;
pub mod channel_allocation;
pub mod sysinfo_default_def_for_access_code_a;
pub mod sysinfo_ext_services;
pub mod ts_common_frames;

/// 10-bit event label, used in MAC PDUs instead of an address.
pub type EventLabel = u16;

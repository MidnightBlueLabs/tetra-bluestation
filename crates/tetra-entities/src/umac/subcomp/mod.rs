//! Components of the UMAC entities.

/// Air interface encryption in UMAC: key selection, and encryption and decryption of MAC PDUs.
pub mod aie;
/// Reassembly of fragmented uplink TM-SDUs, per timeslot and SSI.
pub mod bs_defrag;
/// Fragmentation of a downlink TM-SDU into MAC-RESOURCE, MAC-FRAG and MAC-END.
pub mod bs_frag;
/// The base station's channel scheduler: uplink reservations and grants, downlink queues, and
/// the building of each downlink timeslot.
pub mod bs_sched;
/// The reassembly buffer used by [`bs_defrag`] and [`ms_defrag`].
pub mod defrag;

/// Reassembly of fragmented downlink TM-SDUs in an MS.
pub mod ms_defrag;

/// Assignment of event labels to addresses. Not used yet.
pub mod event_label_store;
/// Fill bits: how many to add and writing them, and counting those of a received PDU.
pub mod fillbits;

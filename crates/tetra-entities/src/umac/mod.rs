//! Upper MAC (EN 300 392-2 clauses 21 and 23).
//!
//! UMAC carries the TM-SDUs of LLC in MAC PDUs over the logical channels of LMAC, and the
//! speech of traffic channels. In the base station, [`UmacBs`](umac_bs::UmacBs) also controls
//! the use of the channel: random access, uplink slot grants and the downlink schedule, built
//! by [`BsChannelScheduler`](subcomp::bs_sched::BsChannelScheduler). It also does the air
//! interface encryption of the cell. [`UmacMs`](umac_ms::UmacMs) only receives the downlink.

pub mod subcomp;
pub mod umac_bs;
pub mod umac_ms;

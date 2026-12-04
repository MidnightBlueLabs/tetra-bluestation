//! Types shared by all SAPs: the [`Sap`](sap::Sap) identifiers, the [`SapMsg`](sapmsg::SapMsg)
//! envelope, common parameter types, PHY block descriptions and transmit receipts.

pub mod phy_types;
pub mod sap;
pub mod sap_fields;
pub mod sapmsg;
pub mod tx_receipt;

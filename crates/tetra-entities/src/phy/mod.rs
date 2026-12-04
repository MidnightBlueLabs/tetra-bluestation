//! Physical layer: bursts and the radio device.
//!
//! [`PhyBs`](phy_bs::PhyBs) is the PHY entity of the base station. For every timeslot LMAC
//! hands it, it builds the downlink burst and passes it to an
//! [`RxTxDev`](tetra_pdus::phy::traits::rxtx_dev::RxTxDev), which returns the uplink bursts it
//! received. `PhyBs` splits those into blocks for LMAC. The SoapySDR device,
//! [`RxTxDevSoapySdr`](components::soapy_dev::RxTxDevSoapySdr), does the modulation and
//! demodulation. The monitor uses it in receive-only mode.

pub mod components;

pub mod phy_bs;

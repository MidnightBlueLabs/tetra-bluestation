//! Building blocks of the PHY: burst layout, modem, filters and the SoapySDR device.

/// Bit lengths and offsets of the fields of each burst type.
pub mod burst_consts;
/// Training sequences and other fixed bit sequences of the bursts.
pub mod train_consts;

/// Demodulator for downlink and uplink bursts.
pub mod demodulator;
pub mod dsp_types;
/// Fast-convolution analysis and synthesis filter banks (FFT based).
pub mod fcfb;
/// FIR filter for complex signals with symmetric real taps.
pub mod fir;
/// History of the last N samples.
pub mod history;
pub mod modem_common;
/// DQPSK modulator for the downlink.
pub mod modulator;
pub mod soapy_settings;
/// SoapySDR tick and nanosecond time conversion.
pub mod soapy_time;
/// SoapySDR device setup and sample streaming.
pub mod soapyio;

mod rx_buffer;
pub mod soapy_dev;
// pub mod _rxtxdev_buffer;

/// Builds downlink bursts from their blocks.
pub mod slotter;

/// Files for recording transmitted or received bursts, and for replaying a downlink.
pub mod phy_io_file;

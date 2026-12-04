//! Monitor configuration file format.
//!
//! The monitor uses its own, compact TOML format rather than the base-station stack config. It
//! describes the carrier to watch (its downlink/uplink frequencies and cell identity), the SDR
//! device, and the pcap capture output. Internally it is translated into a [`StackConfig`] so the existing
//! PHY and LMAC can be reused unchanged.

use std::collections::HashMap;

use serde::Deserialize;
use tetra_config::bluestation_bs::{StackConfig, parsing};
use tetra_entities::lmac::components::scrambler;

/// Top-level monitor configuration.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MonConfig {
    pub sdr: SdrSection,
    pub cell: CellSection,
    #[serde(default)]
    pub capture: CaptureSection,
    #[serde(default)]
    pub decode: DecodeSection,
    pub debug_log: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SdrSection {
    /// Downlink carrier frequency in Hz.
    pub dl_freq: f64,
    /// Uplink carrier frequency in Hz.
    pub ul_freq: f64,
    /// PPM frequency error correction.
    #[serde(default)]
    pub ppm_err: f64,
    /// SoapySDR device argument string. If omitted, the first supported device is used.
    pub device: Option<String>,
    /// Wideband receive sample rate in Hz; otherwise use the device's monitor default.
    pub sample_rate: Option<f64>,
    pub rx_antenna: Option<String>,
    pub rx_channel: Option<usize>,
    /// Device-specific gain stages, e.g. `rx_gains = { pga = 50.0 }` for a USRP.
    #[serde(default)]
    pub rx_gains: HashMap<String, f64>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CellSection {
    pub mcc: u16,
    pub mnc: u16,
    /// Colour code, used with MCC/MNC to derive the scrambling code.
    #[serde(default)]
    pub colour_code: u8,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CaptureSection {
    /// Write decoded Type-1 blocks to this Wireshark pcap file while monitoring.
    pub out: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecodeSection {
    /// Decode the downlink (infrastructure to radio).
    #[serde(default = "default_true")]
    pub downlink: bool,
    /// Decode the uplink (radio to infrastructure).
    #[serde(default = "default_true")]
    pub uplink: bool,
}

impl Default for DecodeSection {
    fn default() -> Self {
        Self {
            downlink: true,
            uplink: true,
        }
    }
}

fn default_true() -> bool {
    true
}

impl MonConfig {
    pub fn from_toml_str(toml_str: &str) -> Result<Self, Box<dyn std::error::Error>> {
        Ok(toml::from_str(toml_str)?)
    }

    pub fn from_file(path: &str) -> Result<Self, Box<dyn std::error::Error>> {
        let contents = std::fs::read_to_string(path)?;
        Self::from_toml_str(&contents)
    }

    /// Scrambling code of the monitored cell, derived from MCC/MNC/colour code.
    pub fn scrambling_code(&self) -> u32 {
        scrambler::tetra_scramb_get_init(self.cell.mcc, self.cell.mnc, self.cell.colour_code)
    }

    /// Translate into a base-station-style [`StackConfig`] for the PHY and decode LMAC. The SDR is
    /// configured RX-only in monitor mode; the DL/UL frequencies drive the per-carrier
    /// demodulators. Cell geometry fields that the monitor does not use are left at zero.
    pub fn to_stack_config(&self) -> Result<StackConfig, Box<dyn std::error::Error>> {
        for (name, freq) in [("dl_freq", self.sdr.dl_freq), ("ul_freq", self.sdr.ul_freq)] {
            if !freq.is_finite() || freq <= 0.0 {
                return Err(format!("sdr.{name} must be finite and positive").into());
            }
        }
        if !self.sdr.ppm_err.is_finite() || self.sdr.ppm_err <= -1_000_000.0 {
            return Err("sdr.ppm_err must be finite and greater than -1000000".into());
        }
        if let Some(fs) = self.sdr.sample_rate {
            if !fs.is_finite() || fs < 72_000.0 || fs % 2_000.0 != 0.0 {
                return Err("sdr.sample_rate must be at least 72000 Hz and a multiple of 2000 Hz".into());
            }
        }
        if self.sdr.rx_gains.values().any(|gain| !gain.is_finite()) {
            return Err("sdr.rx_gains must be finite".into());
        }
        if self.cell.mcc > 1023 || self.cell.mnc > 16383 || self.cell.colour_code > 63 {
            return Err("cell identity requires mcc <= 1023, mnc <= 16383 and colour_code <= 63".into());
        }
        // rx_freq maps to the uplink and tx_freq to the downlink (base-station convention).
        let toml = format!(
            r#"config_version = "0.7"
stack_mode = "Mon"
[phy_io]
backend = "SoapySdr"
[phy_io.soapysdr]
rx_freq = {ul_freq}
tx_freq = {dl_freq}
ppm_err = {ppm}
[net_info]
mcc = {mcc}
mnc = {mnc}
[cell_info]
main_carrier = 0
freq_band = 0
freq_offset = 0
duplex_spacing = 0
reverse_operation = false
location_area = 0
colour_code = {cc}
"#,
            ul_freq = self.sdr.ul_freq,
            dl_freq = self.sdr.dl_freq,
            ppm = self.sdr.ppm_err,
            mcc = self.cell.mcc,
            mnc = self.cell.mnc,
            cc = self.cell.colour_code,
        );
        let mut cfg = parsing::from_toml_str(&toml)?;
        let soapy = cfg.phy_io.soapysdr.as_mut().unwrap();
        // Assign strings directly so device arguments and antenna names retain TOML escaping.
        soapy.device = self.sdr.device.clone();
        soapy.fs = self.sdr.sample_rate;
        soapy.rx_ant = self.sdr.rx_antenna.clone();
        soapy.rx_ch = self.sdr.rx_channel;
        soapy.rx_gains = self.sdr.rx_gains.iter().map(|(k, v)| (k.to_lowercase(), *v)).collect();
        cfg.validate()?;
        Ok(cfg)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXAMPLE: &str = r#"
[sdr]
dl_freq = 425025000.0
ul_freq = 415025000.0
ppm_err = -1.5
device = "driver=uhd"

[cell]
mcc = 204
mnc = 1337
colour_code = 1

[capture]
out = "cap.pcap"

[decode]
downlink = true
"#;

    #[test]
    fn test_parse_and_translate() {
        let cfg = MonConfig::from_toml_str(EXAMPLE).unwrap();
        assert_eq!(cfg.sdr.dl_freq, 425025000.0);
        assert_eq!(cfg.capture.out.as_deref(), Some("cap.pcap"));
        assert!(cfg.decode.downlink);
        assert!(cfg.decode.uplink);

        let stack = cfg.to_stack_config().unwrap();
        stack.validate().unwrap();
        let soapy = stack.phy_io.soapysdr.as_ref().unwrap();
        assert_eq!(soapy.dl_freq, 425025000.0);
        assert_eq!(soapy.ul_freq, 415025000.0);
        assert_eq!(stack.net.mcc, 204);

        // Scrambling code matches the stack's own derivation from the same identity.
        assert_eq!(cfg.scrambling_code(), scrambler::tetra_scramb_get_init(204, 1337, 1));
    }

    #[test]
    fn test_defaults() {
        let cfg = MonConfig::from_toml_str("[sdr]\ndl_freq = 1.0\nul_freq = 2.0\n[cell]\nmcc = 1\nmnc = 2\n").unwrap();
        assert_eq!(cfg.sdr.ppm_err, 0.0);
        assert_eq!(cfg.cell.colour_code, 0);
        assert!(cfg.decode.downlink, "downlink decoding defaults on");
        assert!(cfg.capture.out.is_none());
    }

    #[test]
    fn test_monitor_config_does_not_relax_bs_frequency_validation() {
        let mut stack = MonConfig::from_toml_str(EXAMPLE).unwrap().to_stack_config().unwrap();
        tetra_config::bluestation_bs::SharedConfig::from_parts(stack.clone());
        stack.stack_mode = tetra_config::bluestation_bs::StackMode::Bs;
        assert!(stack.validate().unwrap_err().contains("Invalid cell info frequency settings"));
    }

    #[test]
    fn test_rx_options_and_invalid_monitor_settings() {
        let mut cfg = MonConfig::from_toml_str(EXAMPLE).unwrap();
        cfg.sdr.device = Some("driver=uhd,label=\"test\"".into());
        cfg.sdr.sample_rate = Some(16_384_000.0);
        cfg.sdr.rx_channel = Some(1);
        cfg.sdr.rx_antenna = Some("RX2".into());
        cfg.sdr.rx_gains.insert("PGA".into(), 42.0);
        let stack = cfg.to_stack_config().unwrap();
        let sdr = stack.phy_io.soapysdr.unwrap();
        assert_eq!(sdr.device, cfg.sdr.device);
        assert_eq!(sdr.fs, cfg.sdr.sample_rate);
        assert_eq!(sdr.rx_ch, Some(1));
        assert_eq!(sdr.rx_ant.as_deref(), Some("RX2"));
        assert_eq!(sdr.rx_gains["pga"], 42.0);

        cfg.sdr.dl_freq = f64::NAN;
        assert!(cfg.to_stack_config().is_err());
        cfg.sdr.dl_freq = 425025000.0;
        cfg.cell.colour_code = 64;
        assert!(cfg.to_stack_config().is_err());
    }

    #[test]
    fn test_example_monitor_config() {
        let cfg = MonConfig::from_toml_str(include_str!("../../../example_configs/mon/mon.toml")).unwrap();
        assert!(cfg.decode.downlink && cfg.decode.uplink);
        cfg.to_stack_config().unwrap().validate().unwrap();
    }
}

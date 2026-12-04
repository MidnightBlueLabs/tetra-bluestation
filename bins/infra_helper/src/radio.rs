//! Per-base-station radio settings, shared by provisioning and config generation.

use serde::{Deserialize, Serialize};
use tetra_core::freqs::FreqInfo;

use crate::{Result, ask, ask_yes_no};

#[derive(Deserialize, Serialize)]
pub(crate) struct RadioSettings {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
    pub freq_band: u8,
    pub main_carrier: u16,
    pub freq_offset: i16,
    pub duplex_spacing: u8,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub custom_duplex_spacing: Option<u32>,
    pub reverse_operation: bool,
}

impl RadioSettings {
    pub fn frequencies(&self) -> Result<(u32, u32)> {
        // Check user input before calling the stack helper, which asserts these limits.
        if self.freq_band > 8 || self.main_carrier >= 4000 || self.duplex_spacing > 7 {
            return Err("Supported ranges: band 0-8, carrier 0-3999, duplex spacing index 0-7".into());
        }
        if FreqInfo::freq_offset_hz_to_id(self.freq_offset).is_none() {
            return Err("Frequency offset must be 0, 6250, -6250 or 12500 Hz".into());
        }
        let info = FreqInfo::from_components(
            self.freq_band,
            self.main_carrier,
            self.freq_offset,
            self.reverse_operation,
            self.duplex_spacing,
            self.custom_duplex_spacing,
        )?;
        // Prevent signed wraparound or unsigned overflow in get_freqs().
        let downlink = i64::from(self.freq_band) * 100_000_000 + i64::from(self.main_carrier) * 25_000 + i64::from(self.freq_offset);
        let delta = i64::from(info.duplex_spacing_val);
        let uplink = downlink + if self.reverse_operation { delta } else { -delta };
        if !(1..=i64::from(u32::MAX)).contains(&downlink) || !(1..=i64::from(u32::MAX)).contains(&uplink) {
            return Err("Selected frequencies must be positive and fit in 32-bit Hz values".into());
        }
        Ok(info.get_freqs())
    }
}

fn number(label: &str, default: i64, minimum: i64, maximum: i64) -> Result<i64> {
    loop {
        let reply = ask(&format!("{label} [{default}]:"), &default.to_string())?;
        if let Ok(value) = reply.parse::<i64>() {
            if (minimum..=maximum).contains(&value) {
                return Ok(value);
            }
        }
        println!("[i] Enter an integer from {minimum} to {maximum}.");
    }
}

pub(crate) fn prompt() -> Result<RadioSettings> {
    println!("    Select an SDR using SoapySDR arguments (SoapySDRUtil --find on the BS host lists devices).");
    println!("    Examples: driver=lime,serial=123456789 or driver=plutosdr,uri=ip:192.168.42.42");
    let device = ask("SDR device arguments [automatic selection]:", "")?;
    let device = (!device.is_empty()).then_some(device);
    loop {
        let freq_band = number("Frequency band (100 MHz units, supported 0-8)", 4, 0, 8)? as u8;
        let main_carrier = number("Main carrier number (25 kHz steps, 0-3999)", 1521, 0, 3999)? as u16;
        let freq_offset = loop {
            let offset = number("Carrier offset in Hz (0, 6250, -6250, 12500)", 0, -6250, 12500)? as i16;
            if FreqInfo::freq_offset_hz_to_id(offset).is_some() {
                break offset;
            }
            println!("[i] Choose 0, 6250, -6250 or 12500 Hz.");
        };
        println!("    Standard duplex spacing (UL/DL delta) for band {freq_band}:");
        for index in 0..8 {
            if let Some(delta) = FreqInfo::get_default_duplex_spacing(freq_band, index) {
                println!("      index {index}: {delta} Hz");
            }
        }
        let default_index = if FreqInfo::get_default_duplex_spacing(freq_band, 4).is_some() {
            4
        } else {
            2
        };
        let duplex_spacing = number("Duplex spacing index (0-7)", default_index, 0, 7)? as u8;
        let custom_duplex_spacing = loop {
            let reply = ask(
                "Custom duplex delta in Hz (requires matching radio programming) [standard table]:",
                "",
            )?;
            if reply.is_empty() {
                break None;
            }
            if let Ok(delta) = reply.parse::<u32>() {
                break Some(delta);
            }
            println!("[i] Enter a non-negative integer in Hz, or leave blank for the standard table.");
        };
        let reverse_operation = loop {
            match ask("Reverse operation (uplink above downlink)? [y/N]:", "n")?
                .to_ascii_lowercase()
                .as_str()
            {
                "y" | "yes" => break true,
                "n" | "no" => break false,
                _ => println!("[i] Enter yes or no."),
            }
        };
        let settings = RadioSettings {
            device: device.clone(),
            freq_band,
            main_carrier,
            freq_offset,
            duplex_spacing,
            custom_duplex_spacing,
            reverse_operation,
        };
        match settings.frequencies() {
            Ok((downlink, uplink)) => {
                println!("    Downlink: {downlink} Hz");
                println!("    Uplink: {uplink} Hz");
                if ask_yes_no("Use these uplink and downlink frequencies?")? {
                    return Ok(settings);
                }
                println!("[i] Select the frequency settings again.");
            }
            Err(error) => println!("[i] {error}. Select the frequency settings again."),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_frequency_combinations_return_errors() {
        let mut settings = RadioSettings {
            device: None,
            freq_band: 0,
            main_carrier: 0,
            freq_offset: -6250,
            duplex_spacing: 2,
            custom_duplex_spacing: None,
            reverse_operation: false,
        };
        assert!(settings.frequencies().is_err()); // Negative downlink.
        settings.freq_band = 4;
        settings.main_carrier = 1521;
        settings.freq_offset = 0;
        settings.custom_duplex_spacing = Some(u32::MAX);
        assert!(settings.frequencies().is_err()); // Uplink underflow.
        settings.reverse_operation = true;
        assert!(settings.frequencies().is_err()); // Uplink overflow.
        settings.custom_duplex_spacing = None;
        settings.duplex_spacing = 7;
        assert!(settings.frequencies().is_err()); // Undefined standard spacing.
    }
}

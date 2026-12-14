//! Settings shared by all base stations: the network identity (MCC/MNC) and the frequency plan
//! (band, carrier offset, duplex spacing and reverse operation). Each base station only adds its
//! main carrier.

use std::path::Path;

use serde::{Deserialize, Serialize};
use tetra_core::freqs::FreqInfo;
use toml_edit::{DocumentMut, value};

use crate::infra::{NodeType, Secrets};
use crate::{Result, ask, ask_number, ask_yes_no, ask_yes_no_default};

pub(crate) const MISSING: &str = "Missing network settings in secrets.toml; run 'infra_helper network' first";

#[derive(Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct NetworkSettings {
    pub mcc: u16,
    pub mnc: u16,
    pub freq_band: u8,
    pub freq_offset: i16,
    pub duplex_spacing: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_duplex_spacing: Option<u32>,
    pub reverse_operation: bool,
}

impl NetworkSettings {
    pub fn validate(&self) -> Result<()> {
        if self.mcc > 1023 || self.mnc > 16383 {
            return Err("Invalid network settings: MCC must be 0-1023 and MNC must be 0-16383".into());
        }
        // Check user input before calling the stack helpers, which assert these limits.
        if self.freq_band > 8 || self.duplex_spacing > 7 {
            return Err("Supported ranges: band 0-8, duplex spacing index 0-7".into());
        }
        if FreqInfo::freq_offset_hz_to_id(self.freq_offset).is_none() {
            return Err("Frequency offset must be 0, 6250, -6250 or 12500 Hz".into());
        }
        if self.custom_duplex_spacing.is_none() && FreqInfo::get_default_duplex_spacing(self.freq_band, self.duplex_spacing).is_none() {
            return Err(format!(
                "Band {} has no standard duplex spacing at index {}",
                self.freq_band, self.duplex_spacing
            )
            .into());
        }
        Ok(())
    }

    /// Downlink and uplink frequency in Hz of a base station on `carrier`.
    pub fn frequencies(&self, carrier: u16) -> Result<(u32, u32)> {
        self.validate()?;
        if carrier >= 4000 {
            return Err("Supported carrier range: 0-3999".into());
        }
        let info = FreqInfo::from_components(
            self.freq_band,
            carrier,
            self.freq_offset,
            self.reverse_operation,
            self.duplex_spacing,
            self.custom_duplex_spacing,
        )?;
        // Prevent signed wraparound or unsigned overflow in get_freqs().
        let downlink = i64::from(self.freq_band) * 100_000_000 + i64::from(carrier) * 25_000 + i64::from(self.freq_offset);
        let delta = i64::from(info.duplex_spacing_val);
        let uplink = downlink + if self.reverse_operation { delta } else { -delta };
        if !(1..=i64::from(u32::MAX)).contains(&downlink) || !(1..=i64::from(u32::MAX)).contains(&uplink) {
            return Err("Selected frequencies must be positive and fit in 32-bit Hz values".into());
        }
        Ok(info.get_freqs())
    }

    /// How the frequencies of a base station on `carrier` follow from these settings.
    pub fn explain(&self, carrier: u16) -> Result<String> {
        let (downlink, uplink) = self.frequencies(carrier)?;
        let spacing = match self.custom_duplex_spacing {
            Some(delta) => format!("custom duplex spacing {delta} Hz"),
            None => format!(
                "duplex spacing index {} of band {}: {} Hz",
                self.duplex_spacing,
                self.freq_band,
                FreqInfo::get_default_duplex_spacing(self.freq_band, self.duplex_spacing).expect("validated")
            ),
        };
        let delta = downlink.abs_diff(uplink);
        let (sign, direction) = if self.reverse_operation {
            ('+', "uplink above downlink: reverse operation")
        } else {
            ('-', "uplink below downlink")
        };
        let offset_sign = if self.freq_offset < 0 { '-' } else { '+' };
        Ok(format!(
            "    Downlink = band x 100 MHz + carrier x 25 kHz + carrier offset\n\
             \x20            = {} x 100000000 + {carrier} x 25000 {offset_sign} {} = {downlink} Hz ({} MHz)\n\
             \x20   Uplink   = downlink {sign} duplex spacing ({spacing}; {direction})\n\
             \x20            = {downlink} {sign} {delta} = {uplink} Hz ({} MHz)",
            self.freq_band,
            self.freq_offset.unsigned_abs(),
            mhz(downlink),
            mhz(uplink),
        ))
    }

    fn describe(&self) -> String {
        let spacing = match self.custom_duplex_spacing {
            Some(delta) => format!("custom duplex spacing {delta} Hz"),
            None => format!("duplex spacing index {}", self.duplex_spacing),
        };
        format!(
            "MCC {}, MNC {}, band {}, carrier offset {} Hz, {spacing}, {}",
            self.mcc,
            self.mnc,
            self.freq_band,
            self.freq_offset,
            if self.reverse_operation {
                "reverse operation"
            } else {
                "normal operation"
            }
        )
    }
}

/// A frequency in MHz without trailing zeros, e.g. 438.03125.
fn mhz(hz: u32) -> String {
    let text = format!("{}.{:06}", hz / 1_000_000, hz % 1_000_000);
    text.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// One line for 'show'.
pub(crate) fn describe(network: Option<NetworkSettings>) -> String {
    match network {
        Some(network) => format!("Network: {}", network.describe()),
        None => "Network: not set (run 'infra_helper network')".to_string(),
    }
}

fn prompt(current: Option<NetworkSettings>) -> Result<NetworkSettings> {
    let mcc = ask_number("Mobile Country Code (MCC) (0-1023)", current.map_or(204, |c| c.mcc).into(), 0, 1023)? as u16;
    let mnc = ask_number(
        "Mobile Network Code (MNC) (0-16383)",
        current.map_or(1337, |c| c.mnc).into(),
        0,
        16383,
    )? as u16;
    let freq_band = ask_number(
        "Frequency band (100 MHz units, supported 0-8)",
        current.map_or(4, |c| c.freq_band).into(),
        0,
        8,
    )? as u8;
    let freq_offset = loop {
        let offset = ask_number(
            "Carrier offset in Hz (0, 6250, -6250, 12500)",
            current.map_or(0, |c| c.freq_offset).into(),
            -6250,
            12500,
        )? as i16;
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
    let default_index = match current {
        Some(current) if current.freq_band == freq_band => current.duplex_spacing,
        _ if FreqInfo::get_default_duplex_spacing(freq_band, 4).is_some() => 4,
        _ => 2,
    };
    let duplex_spacing = ask_number("Duplex spacing index (0-7)", default_index.into(), 0, 7)? as u8;
    let custom_duplex_spacing = loop {
        let current = current.and_then(|c| c.custom_duplex_spacing);
        let reply = match current {
            Some(delta) => ask(
                &format!("Custom duplex delta in Hz (requires matching radio programming; 'none' for the standard table) [{delta}]:"),
                &delta.to_string(),
            )?,
            None => ask(
                "Custom duplex delta in Hz (requires matching radio programming) [standard table]:",
                "",
            )?,
        };
        if reply.is_empty() || reply.eq_ignore_ascii_case("none") {
            break None;
        }
        if let Ok(delta) = reply.parse::<u32>() {
            break Some(delta);
        }
        println!("[i] Enter a non-negative integer in Hz, or leave blank for the standard table.");
    };
    let reverse_operation = ask_yes_no_default(
        "Reverse operation (uplink above downlink)?",
        current.is_some_and(|c| c.reverse_operation),
    )?;
    Ok(NetworkSettings {
        mcc,
        mnc,
        freq_band,
        freq_offset,
        duplex_spacing,
        custom_duplex_spacing,
        reverse_operation,
    })
}

/// Write the network settings and the frequencies of a base station on `carrier` into its config.
pub(crate) fn write_bs_config(doc: &mut DocumentMut, network: &NetworkSettings, carrier: u16) -> Result<()> {
    doc["net_info"]["mcc"] = value(i64::from(network.mcc));
    doc["net_info"]["mnc"] = value(i64::from(network.mnc));
    let (downlink, uplink) = network.frequencies(carrier)?;
    doc["phy_io"]["soapysdr"]["tx_freq"] = value(i64::from(downlink));
    doc["phy_io"]["soapysdr"]["rx_freq"] = value(i64::from(uplink));
    doc["cell_info"]["freq_band"] = value(i64::from(network.freq_band));
    doc["cell_info"]["main_carrier"] = value(i64::from(carrier));
    doc["cell_info"]["freq_offset"] = value(i64::from(network.freq_offset));
    doc["cell_info"]["duplex_spacing"] = value(i64::from(network.duplex_spacing));
    doc["cell_info"]["reverse_operation"] = value(network.reverse_operation);
    if let Some(delta) = network.custom_duplex_spacing {
        doc["cell_info"]["custom_duplex_spacing"] = value(i64::from(delta));
    } else if let Some(cell) = doc["cell_info"].as_table_mut() {
        cell.remove("custom_duplex_spacing");
    }
    Ok(())
}

/// `network`: set or change the network settings in secrets.toml. Configs are only written by
/// `generate-configs`.
pub fn configure(directory: &Path) -> Result<()> {
    let (_lock, mut secrets) = Secrets::load_for_update(directory)?;
    if secrets.ca.is_none() {
        return Err("secrets.toml has no CA; run 'infra_helper init' first".into());
    }
    let stations: Vec<(String, u16)> = secrets
        .nodes
        .iter()
        .filter(|(_, node)| node.kind == NodeType::BaseStation)
        .filter_map(|(id, node)| Some((id.clone(), node.radio.as_ref()?.main_carrier)))
        .collect();
    let previous = secrets.network;
    let network = loop {
        // Defaults stay the saved settings, so input that ends early cannot loop on rejected ones.
        let network = prompt(previous)?;
        if let Err(error) = network.validate() {
            println!("[i] {error}. Enter the network settings again.");
            continue;
        }
        if stations.is_empty() {
            break network;
        }
        println!("    Resulting frequencies of the existing base stations:");
        let mut valid = true;
        for (id, carrier) in &stations {
            match network.frequencies(*carrier) {
                Ok((downlink, uplink)) => {
                    println!("      {id} (carrier {carrier}): downlink {downlink} Hz, uplink {uplink} Hz")
                }
                Err(error) => {
                    println!("      {id} (carrier {carrier}): {error}");
                    valid = false;
                }
            }
        }
        if valid && ask_yes_no("Use these network settings?")? {
            break network;
        }
        println!("[i] Enter the network settings again.");
    };
    if previous == Some(network) {
        println!("[i] Network settings unchanged.");
        return Ok(());
    }
    secrets.network = Some(network);
    secrets.save(directory)?;
    println!("[+] Updated {}", directory.join("secrets.toml").display());

    let identity_changed = previous.is_some_and(|p| (p.mcc, p.mnc) != (network.mcc, network.mnc));
    let approved = secrets.aie.is_some() || secrets.nodes.values().any(|node| node.aie.is_some());
    if identity_changed && approved {
        println!(
            "[!] Approvals of air interface encryption are bound to the MCC and MNC and no longer apply; \
             run 'infra_helper approve-aie' again."
        );
    }
    if stations.is_empty() {
        println!("[i] Next, add your base stations with 'infra_helper add bs'.");
    } else {
        println!(
            "[i] Run 'infra_helper generate-configs' to apply the new settings to the base station configs; \
             it asks before overwriting existing ones."
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings() -> NetworkSettings {
        NetworkSettings {
            mcc: 204,
            mnc: 1337,
            freq_band: 4,
            freq_offset: 0,
            duplex_spacing: 4,
            custom_duplex_spacing: None,
            reverse_operation: false,
        }
    }

    #[test]
    fn invalid_frequency_combinations_return_errors() {
        let mut network = NetworkSettings {
            freq_band: 0,
            freq_offset: -6250,
            duplex_spacing: 2,
            ..settings()
        };
        assert!(network.frequencies(0).is_err()); // Negative downlink.
        network = settings();
        assert!(network.frequencies(4000).is_err());
        network.custom_duplex_spacing = Some(u32::MAX);
        assert!(network.frequencies(1521).is_err()); // Uplink underflow.
        network.reverse_operation = true;
        assert!(network.frequencies(1521).is_err()); // Uplink overflow.
        network.custom_duplex_spacing = None;
        network.duplex_spacing = 7;
        assert!(network.validate().is_err()); // Undefined standard spacing.
    }

    #[test]
    fn explanation_shows_each_step_of_the_derivation() {
        let text = settings().explain(1521).unwrap();
        assert!(
            text.contains("= 4 x 100000000 + 1521 x 25000 + 0 = 438025000 Hz (438.025 MHz)"),
            "{text}"
        );
        assert!(
            text.contains("duplex spacing index 4 of band 4: 5000000 Hz; uplink below downlink"),
            "{text}"
        );
        assert!(text.contains("= 438025000 - 5000000 = 433025000 Hz (433.025 MHz)"), "{text}");
        let reverse = NetworkSettings {
            freq_offset: -6250,
            custom_duplex_spacing: Some(7_600_000),
            reverse_operation: true,
            ..settings()
        };
        let text = reverse.explain(1000).unwrap();
        assert!(text.contains("+ 1000 x 25000 - 6250 = 424993750 Hz (424.99375 MHz)"), "{text}");
        assert!(text.contains("= 424993750 + 7600000 = 432593750 Hz"), "{text}");
    }
}

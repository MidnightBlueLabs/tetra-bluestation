//! Per-base-station radio settings: the SDR and the main carrier. The rest of the frequency plan
//! is shared by all base stations, see [`crate::network`].

use serde::{Deserialize, Serialize};

use crate::network::NetworkSettings;
use crate::{Result, ask, ask_number, ask_yes_no};

#[derive(Deserialize, Serialize)]
pub(crate) struct RadioSettings {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
    pub main_carrier: u16,
}

pub(crate) fn prompt(network: &NetworkSettings) -> Result<RadioSettings> {
    println!("    Select an SDR using SoapySDR arguments (SoapySDRUtil --find on the BS host lists devices).");
    println!("    Examples: driver=lime,serial=123456789 or driver=plutosdr,uri=ip:192.168.42.42");
    let device = ask("SDR device arguments [automatic selection]:", "")?;
    let device = (!device.is_empty()).then_some(device);
    loop {
        let main_carrier = ask_number("Main carrier number (25 kHz steps, 0-3999)", 1521, 0, 3999)? as u16;
        match network.explain(main_carrier) {
            Ok(explanation) => {
                println!("{explanation}");
                println!(
                    "[i] Band, carrier offset, duplex spacing and reverse operation are network settings: \
                     if any of them is incorrect, run 'infra_helper network' again."
                );
                if ask_yes_no("Use these downlink and uplink frequencies?")? {
                    return Ok(RadioSettings { device, main_carrier });
                }
            }
            Err(error) => println!("[i] {error}."),
        }
        if !ask_yes_no("Choose another main carrier?")? {
            return Err("No base station added. Run 'infra_helper network' to change the network settings, \
                        then 'infra_helper add bs' again."
                .into());
        }
    }
}

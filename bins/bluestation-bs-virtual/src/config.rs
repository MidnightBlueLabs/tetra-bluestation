//! Virtual base station configuration file format.
//!
//! The virtual base station has no radio, so its TOML only holds the network links and the
//! subscribers that are virtually registered to the cell. The `[brew]` and `[[netcom]]` sections
//! use the same format as the `bluestation-bs` config, and may likewise be kept in a separate
//! `remote_servers_file`. Internally it is translated into a
//! [`StackConfig`] so the existing Brew entity and netcom broker can be reused unchanged.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Deserializer};
use tetra_config::bluestation_bs::{
    CfgBrewDto, CfgNetcom, StackConfig, apply_brew_patch, deserialize_netcom_section, parsing, resolve_ca_cert_path, resolve_config_path,
    validate_netcom_endpoints,
};
use toml::Value;

/// Largest value of a 24-bit SSI
const SSI_MAX: u32 = 0xFF_FFFF;

/// CMCE releases an individual call that is not answered within about 60 s of alerting, so a
/// pickup delay must stay below that.
const PICKUP_DELAY_MAX_SECS: f64 = 55.0;

/// Top-level virtual base station configuration.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VirtualBsConfig {
    pub debug_log: Option<String>,
    /// ISSIs virtually registered to this cell, each with the GSSIs it is attached to
    #[serde(default)]
    pub subscribers: Vec<(u32, Vec<u32>)>,
    /// Time a virtual subscriber rings before it picks up an individual call with on/off hook
    /// signalling, in seconds in the file. Default: at once
    #[serde(default, deserialize_with = "deserialize_pickup_delay")]
    pub incoming_private_call_pickup_delay: Duration,
    /// Play the voice of calls from the backend on a sound card, when present
    pub audio: Option<AudioConfig>,
    /// Required, here or in `remote_servers_file`
    brew: Option<CfgBrewDto>,
    #[serde(default, deserialize_with = "deserialize_netcom_section")]
    netcom: Vec<CfgNetcom>,
    /// File with further `[brew]` and `[[netcom]]` sections, relative to this config
    remote_servers_file: Option<String>,
}

/// Voice playback settings
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AudioConfig {
    /// Output device: a case-insensitive part of its name. Default: the system default device
    pub output_device: Option<String>,
}

impl VirtualBsConfig {
    /// Parse a config; a `remote_servers_file` is resolved relative to the working directory.
    #[cfg(test)]
    pub fn from_toml_str(toml_str: &str) -> Result<Self, Box<dyn std::error::Error>> {
        Self::parse(toml_str, None)
    }

    pub fn from_file(path: &str) -> Result<Self, Box<dyn std::error::Error>> {
        let contents = std::fs::read_to_string(path)?;
        Self::parse(&contents, Some(Path::new(path)))
    }

    /// Relative file references resolve against the directory of the file that holds them.
    fn parse(toml_str: &str, path: Option<&Path>) -> Result<Self, Box<dyn std::error::Error>> {
        let mut cfg: Self = toml::from_str(toml_str)?;
        if let Some(path) = path {
            if let Some(brew) = &mut cfg.brew {
                resolve_ca_cert_path(&mut brew.ca_cert, path);
            }
            for endpoint in &mut cfg.netcom {
                resolve_ca_cert_path(&mut endpoint.ca_cert, path);
            }
        }
        if let Some(mut file) = cfg.remote_servers_file.take() {
            if let Some(path) = path {
                resolve_config_path(&mut file, path);
            }
            let (brew, netcom) = parsing::load_remote_servers(&file)?;
            if let Some(brew) = brew {
                if cfg.brew.is_some() {
                    return Err(format!("[brew] is configured both in the main config and in '{file}'").into());
                }
                cfg.brew = Some(brew);
            }
            cfg.netcom.extend(netcom);
            validate_netcom_endpoints(&cfg.netcom)?;
        }
        Ok(cfg)
    }

    /// Translate into a base-station [`StackConfig`] without a PHY. Cell settings are not used
    /// without a radio and are left at their defaults, except that no SSI is local: everything
    /// this cell's subscribers do involves the Brew backend.
    pub fn to_stack_config(self) -> Result<StackConfig, Box<dyn std::error::Error>> {
        validate_subscribers(&self.subscribers)?;
        let brew = self.brew.ok_or("[brew] is required, in the config or in its remote_servers_file")?;
        if !brew.extra.is_empty() {
            return Err(format!("Unrecognized fields in brew: {:?}", sorted_keys(&brew.extra)).into());
        }

        let mut cfg = parsing::from_toml_str(
            r#"config_version = "0.7"
stack_mode = "Bs"
[phy_io]
backend = "None"
[net_info]
mcc = 0
mnc = 0
[cell_info]
main_carrier = 0
freq_band = 0
freq_offset = 0
duplex_spacing = 0
reverse_operation = false
location_area = 0
local_ssi_ranges = []
"#,
        )?;
        cfg.debug_log = self.debug_log;
        cfg.brew = Some(apply_brew_patch(brew));
        cfg.netcom = self.netcom;
        cfg.validate()?;
        Ok(cfg)
    }
}

fn deserialize_pickup_delay<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Duration, D::Error> {
    let secs = f64::deserialize(deserializer)?;
    if !(0.0..=PICKUP_DELAY_MAX_SECS).contains(&secs) {
        return Err(serde::de::Error::custom(format!(
            "incoming_private_call_pickup_delay must be between 0 and {PICKUP_DELAY_MAX_SECS} seconds, got {secs}"
        )));
    }
    Ok(Duration::from_secs_f64(secs))
}

fn validate_subscribers(subscribers: &[(u32, Vec<u32>)]) -> Result<(), String> {
    let mut seen = HashSet::new();
    for (issi, groups) in subscribers {
        if !(1..=SSI_MAX).contains(issi) {
            return Err(format!("subscribers: ISSI {issi} is not a valid 24-bit SSI"));
        }
        if !seen.insert(*issi) {
            return Err(format!("subscribers: duplicate ISSI {issi}"));
        }
        if let Some(gssi) = groups.iter().find(|gssi| !(1..=SSI_MAX).contains(*gssi)) {
            return Err(format!("subscribers: GSSI {gssi} of ISSI {issi} is not a valid 24-bit SSI"));
        }
    }
    Ok(())
}

fn sorted_keys(map: &HashMap<String, Value>) -> Vec<&str> {
    let mut v: Vec<&str> = map.keys().map(|s| s.as_str()).collect();
    v.sort_unstable();
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    const BREW: &str = "[brew]\nhost = \"127.0.0.1\"\nport = 9005\ntls = false\nusername = \"1000001\"\npassword = \"pw\"\n";

    fn stack_config(toml: &str) -> Result<StackConfig, Box<dyn std::error::Error>> {
        VirtualBsConfig::from_toml_str(toml)?.to_stack_config()
    }

    #[test]
    fn test_example_config() {
        let cfg = VirtualBsConfig::from_toml_str(include_str!("../../../example_configs/bs-virtual/bs-virtual.toml")).unwrap();
        assert!(!cfg.subscribers.is_empty());
        let stack = cfg.to_stack_config().unwrap();
        assert!(stack.brew.is_some());
    }

    #[test]
    fn test_translation() {
        let toml = format!(
            "subscribers = [[1000001, [91, 92]], [1000002, []]]\n{BREW}\
             [[netcom]]\nhost = \"127.0.0.1\"\nport = 9001\nauthorizations = [\"Telemetry\"]\n"
        );
        let cfg = VirtualBsConfig::from_toml_str(&toml).unwrap();
        assert_eq!(cfg.subscribers, vec![(1000001, vec![91, 92]), (1000002, vec![])]);
        assert!(cfg.audio.is_none(), "playback is off without [audio]");
        assert_eq!(
            cfg.incoming_private_call_pickup_delay,
            Duration::ZERO,
            "picked up at once by default"
        );

        let stack = cfg.to_stack_config().unwrap();
        let brew = stack.brew.unwrap();
        assert_eq!(
            (brew.host.as_str(), brew.port, brew.username.as_deref()),
            ("127.0.0.1", 9005, Some("1000001"))
        );
        assert!(!brew.use_digest_auth, "Basic auth is the default");
        assert_eq!(stack.netcom.len(), 1);
        assert_eq!(stack.netcom[0].port, 9001);
        assert!(!stack.cell.local_ssi_ranges.contains(1), "no SSI is handled locally");
    }

    #[test]
    fn test_remote_servers_file() {
        let directory = std::env::temp_dir().join(format!("bs-virtual-config-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&directory).unwrap();
        let config = directory.join("bs-virtual.toml");
        std::fs::write(&config, "remote_servers_file = 'servers.toml'\n").unwrap();
        let servers = directory.join("servers.toml");
        std::fs::write(&servers, BREW.replace("tls = false", "tls = true\nca_cert = 'ca.pem'")).unwrap();
        let cfg = VirtualBsConfig::from_file(config.to_str().unwrap()).unwrap();
        let brew = cfg.to_stack_config().unwrap().brew.unwrap();
        assert_eq!(Path::new(brew.ca_cert.as_deref().unwrap()), directory.join("ca.pem"));

        std::fs::write(&config, format!("remote_servers_file = 'servers.toml'\n{BREW}")).unwrap();
        assert!(
            VirtualBsConfig::from_file(config.to_str().unwrap()).is_err(),
            "[brew] in both files"
        );
        std::fs::write(&servers, "").unwrap();
        std::fs::write(&config, "remote_servers_file = 'servers.toml'\n").unwrap();
        let cfg = VirtualBsConfig::from_file(config.to_str().unwrap()).unwrap();
        assert!(cfg.to_stack_config().is_err(), "[brew] is required");
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn test_audio_section() {
        let cfg = VirtualBsConfig::from_toml_str(&format!("{BREW}[audio]\n")).unwrap();
        assert!(cfg.audio.unwrap().output_device.is_none());
        let cfg = VirtualBsConfig::from_toml_str(&format!("{BREW}[audio]\noutput_device = \"USB\"\n")).unwrap();
        assert_eq!(cfg.audio.unwrap().output_device.as_deref(), Some("USB"));
        assert!(VirtualBsConfig::from_toml_str(&format!("{BREW}[audio]\nvolume = 1\n")).is_err());
    }

    #[test]
    fn test_pickup_delay() {
        let delay = |value: &str| {
            VirtualBsConfig::from_toml_str(&format!("incoming_private_call_pickup_delay = {value}\n{BREW}"))
                .map(|c| c.incoming_private_call_pickup_delay)
        };
        assert_eq!(delay("2").unwrap(), Duration::from_secs(2));
        assert_eq!(delay("2.5").unwrap(), Duration::from_millis(2500));
        assert_eq!(delay("0").unwrap(), Duration::ZERO);
        for invalid in ["-1", "56", "nan", "inf", "\"2s\""] {
            assert!(delay(invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn test_invalid_configs_are_refused() {
        // Brew is required, and unknown fields are refused at every level
        assert!(stack_config("subscribers = []\n").is_err());
        assert!(stack_config(&format!("cell_info = {{}}\n{BREW}")).is_err());
        assert!(stack_config(&format!("{BREW}jitter = 1\n")).is_err());
        assert!(stack_config(&format!("{BREW}[[netcom]]\nhost = \"h\"\nport = 1\nfoo = 1\n")).is_err());
        // Netcom validation of the base station config applies
        assert!(
            stack_config(&format!(
                "{BREW}[[netcom]]\nhost = \"h\"\nport = 1\n[[netcom]]\nhost = \"h\"\nport = 1\n"
            ))
            .is_err()
        );

        for subscribers in ["[[0, []]]", "[[16777216, []]]", "[[1, [16777216]]]", "[[5, [1]], [5, [2]]]"] {
            assert!(
                stack_config(&format!("subscribers = {subscribers}\n{BREW}")).is_err(),
                "{subscribers}"
            );
        }
    }
}

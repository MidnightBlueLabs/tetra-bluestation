//! Reading a stack config from TOML into a [`StackConfig`].
//!
//! Only the current `config_version` is accepted, and unknown fields are rejected. The `[brew]`
//! and `[[netcom]]` sections of a `remote_servers_file` are merged into the config. Relative
//! paths in a `remote_servers_file` resolve against that file; those in the main config resolve
//! against its directory when read with [`from_file`], and against the working directory
//! otherwise.
//!
//! Checks that span sections are in [`StackConfig::validate`], which runs when building a
//! [`SharedConfig`](super::SharedConfig).

use std::collections::HashMap;
use std::io::{BufReader, Read};
use std::path::Path;

use serde::Deserialize;
use tetra_netcom::client::config::{RemoteServers, resolve_ca_cert_path, resolve_config_path};
use toml::Value;

use crate::bluestation_bs::{
    CellInfoDto, CfgNetcom, CfgNetcomDto, NetInfoDto, cell_dto_to_cfg, net_dto_to_cfg, parse_netcom_section, validate_netcom_endpoints,
};

use super::config::{StackConfig, StackMode};
use super::sec_brew::{CfgBrewDto, apply_brew_patch};
use super::sec_security::{CfgSecurity, SecurityDto, security_dto_to_cfg};
use super::{PhyIoDto, phy_dto_to_cfg};

/// Build `StackConfig` from a TOML configuration file. A `remote_servers_file` is
/// resolved relative to the working directory.
pub fn from_toml_str(toml_str: &str) -> Result<StackConfig, Box<dyn std::error::Error>> {
    parse(toml_str, None)
}

/// Parse a configuration located at `path`, if known: its relative file references
/// resolve against the directory of the file that holds them.
fn parse(toml_str: &str, path: Option<&Path>) -> Result<StackConfig, Box<dyn std::error::Error>> {
    let root: TomlConfigRoot = toml::from_str(toml_str)?;

    // Various sanity checks
    let expected_config_version = "0.7";
    if root.config_version == "0.6" {
        return Err(format!(
            "config_version 0.6 is outdated, expect {expected_config_version}: move cell_info.security_class \
             to a [security] section, replace cell_info.restrict_tea_version with security.aie_enabled_algs, \
             and set config_version = \"{expected_config_version}\". Encryption also needs node_id and an \
             approval, see `bluestation-bs --approve-aie`."
        )
        .into());
    }
    if !root.config_version.eq(expected_config_version) {
        return Err(format!(
            "Unrecognized config_version: {}, expect {}",
            root.config_version, expected_config_version
        )
        .into());
    }
    if !root.extra.is_empty() {
        return Err(format!("Unrecognized top-level fields: {:?}", sorted_keys(&root.extra)).into());
    }

    if !root.phy_io.extra.is_empty() {
        return Err(format!("Unrecognized fields: phy_io::{:?}", sorted_keys(&root.phy_io.extra)).into());
    }
    if let Some(ref soapy) = root.phy_io.soapysdr {
        let extra_keys = sorted_keys(&soapy.extra);
        let extra_keys_filtered = extra_keys
            .iter()
            .filter(|key| !(key.starts_with("rx_gain_") || key.starts_with("tx_gain_")))
            .collect::<Vec<&&str>>();
        if !extra_keys_filtered.is_empty() {
            return Err(format!("Unrecognized fields: phy_io.soapysdr::{:?}", extra_keys_filtered).into());
        }
    }
    if !root.net_info.extra.is_empty() {
        return Err(format!("Unrecognized fields in net_info: {:?}", sorted_keys(&root.net_info.extra)).into());
    }
    for (old, new) in [
        ("security_class", "security.security_class"),
        ("restrict_tea_version", "security.aie_enabled_algs"),
    ] {
        if root.cell_info.extra.contains_key(old) {
            return Err(format!("cell_info.{old} is no longer supported, use {new}").into());
        }
    }
    if !root.cell_info.extra.is_empty() {
        return Err(format!("Unrecognized fields in cell_info: {:?}", sorted_keys(&root.cell_info.extra)).into());
    }

    if let Some(ref security) = root.security {
        if !security.extra.is_empty() {
            return Err(format!("Unrecognized fields in security: {:?}", sorted_keys(&security.extra)).into());
        }
    }

    // Optional brew section
    if let Some(ref brew) = root.brew {
        check_brew(brew)?;
    }

    // Build config from required and optional values
    let mut cfg = StackConfig {
        stack_mode: root.stack_mode,
        debug_log: root.debug_log,
        node_id: root.node_id,
        phy_io: phy_dto_to_cfg(root.phy_io),
        net: net_dto_to_cfg(root.net_info),
        cell: cell_dto_to_cfg(root.cell_info)?,
        security: match root.security {
            Some(security) => security_dto_to_cfg(security)?,
            None => CfgSecurity::default(),
        },
        brew: None,
        netcom: Vec::new(),
    };

    if let Some(brew) = root.brew {
        cfg.brew = Some(apply_brew_patch(brew));
    }

    if let Some(netcom) = root.netcom {
        cfg.netcom = parse_netcom_section(netcom)?;
    }

    if let Some(path) = path {
        if let Some(brew) = &mut cfg.brew {
            resolve_ca_cert_path(&mut brew.ca_cert, path);
        }
        for endpoint in &mut cfg.netcom {
            resolve_ca_cert_path(&mut endpoint.ca_cert, path);
        }
    }

    if let Some(mut file) = root.remote_servers_file {
        if let Some(path) = path {
            resolve_config_path(&mut file, path);
        }
        let (brew, netcom) = load_remote_servers(&file)?;
        if let Some(brew) = brew {
            if cfg.brew.is_some() {
                return Err(format!("[brew] is configured both in the main config and in '{file}'").into());
            }
            cfg.brew = Some(apply_brew_patch(brew));
        }
        cfg.netcom.extend(netcom);
        validate_netcom_endpoints(&cfg.netcom)?;
    }

    Ok(cfg)
}

fn check_brew(brew: &CfgBrewDto) -> Result<(), String> {
    if brew.ca_cert.is_some() && !brew.tls {
        return Err("brew: ca_cert requires tls = true".into());
    }
    if !brew.extra.is_empty() {
        return Err(format!("Unrecognized fields in brew config: {:?}", sorted_keys(&brew.extra)));
    }
    Ok(())
}

/// Load a base station's `remote_servers_file`: its `[brew]` section, if any, and its
/// `[[netcom]]` entries, with CA certificate paths resolved relative to the file.
pub fn load_remote_servers(path: &str) -> Result<(Option<CfgBrewDto>, Vec<CfgNetcom>), Box<dyn std::error::Error>> {
    let servers = RemoteServers::load(path)?;
    let brew = match servers.brew {
        Some(table) => {
            let mut brew: CfgBrewDto = Value::Table(table).try_into().map_err(|e| format!("'{path}': [brew]: {e}"))?;
            check_brew(&brew).map_err(|e| format!("'{path}': {e}"))?;
            resolve_ca_cert_path(&mut brew.ca_cert, Path::new(path));
            Some(brew)
        }
        None => None,
    };
    Ok((brew, servers.netcom))
}

/// Build `StackConfig` from any reader, like [`from_toml_str`].
pub fn from_reader<R: Read>(reader: R) -> Result<StackConfig, Box<dyn std::error::Error>> {
    let mut contents = String::new();
    let mut reader = BufReader::new(reader);
    reader.read_to_string(&mut contents)?;
    from_toml_str(&contents)
}

/// Build `StackConfig` from a file path, resolving file references relative to its directory.
pub fn from_file<P: AsRef<Path>>(path: P) -> Result<StackConfig, Box<dyn std::error::Error>> {
    let path = path.as_ref();
    let contents = std::fs::read_to_string(path)?;
    parse(&contents, Some(path))
}

fn sorted_keys(map: &HashMap<String, Value>) -> Vec<&str> {
    let mut v: Vec<&str> = map.keys().map(|s| s.as_str()).collect();
    v.sort_unstable();
    v
}

/// ----------------------- DTOs for input shape -----------------------

#[derive(Deserialize)]
struct TomlConfigRoot {
    config_version: String,
    stack_mode: StackMode,
    debug_log: Option<String>,
    /// Names this base station, e.g. "bs01"; part of its AIE approval
    node_id: Option<String>,

    phy_io: PhyIoDto,
    net_info: NetInfoDto,
    cell_info: CellInfoDto,
    security: Option<SecurityDto>,

    brew: Option<CfgBrewDto>,
    netcom: Option<Vec<CfgNetcomDto>>,
    /// File with further `[brew]` and `[[netcom]]` sections, relative to this config
    remote_servers_file: Option<String>,

    #[serde(flatten)]
    extra: HashMap<String, Value>,
}

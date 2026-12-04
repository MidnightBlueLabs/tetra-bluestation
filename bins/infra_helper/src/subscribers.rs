//! Mobile station provisioning for the subscriber-service database.

use std::io::{self, Write};
use std::path::Path;

use serde::{Deserialize, Serialize};
use tetra_core::ssiset::{MAX_SSI, deserialize_ssiset};

use crate::Result;
use crate::infra::{NodeType, Secrets};

#[derive(Deserialize, Serialize)]
pub(crate) struct Subscriber {
    pub ssi: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tei: Option<u64>,
    pub enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key_k: Option<String>,
    pub groups: toml::Value,
}

impl Subscriber {
    pub fn validate(&self) -> Result<()> {
        if self.ssi > MAX_SSI {
            return Err("SSI must fit in 24 bits".into());
        }
        if self.tei.is_some_and(|tei| tei > i64::MAX as u64) {
            return Err("TEI must fit in a non-negative TOML integer".into());
        }
        if self.key_k.as_ref().is_some_and(|key| !valid_key(key)) {
            return Err("Authentication key K must be exactly 32 hex digits".into());
        }
        deserialize_ssiset(self.groups.clone()).map_err(|_| "Invalid allowed groups")?;
        Ok(())
    }
}

fn valid_key(key: &str) -> bool {
    key.len() == 32 && key.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Unlike optional defaults in init/add, an interrupted subscriber entry must not be saved.
fn prompt<T>(label: &str, parse: impl Fn(&str) -> Option<T>) -> Result<T> {
    loop {
        print!("[?] {label} ");
        io::stdout().flush()?;
        let mut line = String::new();
        if io::stdin().read_line(&mut line)? == 0 {
            return Err("Input ended; mobile station was not added".into());
        }
        if let Some(value) = parse(line.trim()) {
            return Ok(value);
        }
        println!("[i] Invalid value; please try again.");
    }
}

pub(crate) fn add_ms(directory: &Path) -> Result<()> {
    let (_lock, mut secrets) = Secrets::load_for_update(directory)?;
    if !secrets.nodes.values().any(|node| node.kind == NodeType::SubscriberService) {
        return Err("No subscriber service configured; add-ms requires a subscriber-service node".into());
    }
    let ssi = prompt("Subscriber SSI (decimal, 0-16777215):", |s| {
        s.parse::<u32>().ok().filter(|ssi| *ssi <= MAX_SSI)
    })?;
    if secrets.subscribers.iter().any(|subscriber| subscriber.ssi == ssi) {
        return Err(format!("SSI {ssi} already exists; refusing to replace it").into());
    }
    let tei = prompt("Terminal Equipment Identity (decimal or 0x hex) [unset]:", |s| {
        if s.is_empty() {
            return Some(None);
        }
        let number = match s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
            Some(hex) => u64::from_str_radix(hex, 16),
            None => s.parse(),
        };
        number.ok().filter(|n| *n <= i64::MAX as u64).map(Some)
    })?;
    let enabled = prompt("Enable this subscriber? [Y/n]:", |s| match s.to_ascii_lowercase().as_str() {
        "" | "y" | "yes" => Some(true),
        "n" | "no" => Some(false),
        _ => None,
    })?;
    let key_k = prompt("Authentication key K (32 hex digits, must match the radio) [unset]:", |s| {
        if s.is_empty() {
            Some(None)
        } else {
            valid_key(s).then(|| Some(s.to_string()))
        }
    })?;
    let groups = prompt("Allowed groups: all, [91, 2000001], [[100, 199]], or [] [all]:", |s| {
        let input = if s.is_empty() || s == "all" { "\"all\"" } else { s };
        let table = toml::from_str::<toml::Table>(&format!("groups = {input}")).ok()?;
        let groups = table.get("groups")?.clone();
        deserialize_ssiset(groups.clone()).ok()?;
        Some(groups)
    })?;
    let subscriber = Subscriber {
        ssi,
        tei,
        enabled,
        key_k,
        groups,
    };
    subscriber.validate()?;
    secrets.subscribers.push(subscriber);
    secrets.save(directory)?;
    println!("[+] Added mobile station {ssi}. Run 'infra_helper generate-configs' to export it.");
    Ok(())
}

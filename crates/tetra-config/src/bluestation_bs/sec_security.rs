//! The `[security]` section, and the operator's approval of air interface encryption (AIE).
//!
//! TEA is compiled into regular builds, but a base station only uses it in security class 3
//! with an `aie_approval` in its config. The approval is a hash over the notice the operator
//! accepted and the settings it applies to (node ID, MCC, MNC and enabled algorithms), so it
//! survives updates and moving the config to another machine, but changing any of those
//! settings revokes it.

use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs;
use std::io::{self, BufRead, Write};
use std::path::Path;
use tetra_core::{AieAlg, SecurityClass};
use toml::Value;
use toml_edit::{Array, DocumentMut, Item, Table};

/// Version of the notice in [`AIE_NOTICE`], part of every approval.
pub const AIE_NOTICE_VERSION: &str = "v1";

/// Never edit this text: approvals hash it, so any change, even whitespace, revokes all of
/// them. A new notice needs a new [`AIE_NOTICE_VERSION`].
pub const AIE_NOTICE: &str = "\
TETRA BlueStation: air interface encryption approval
====================================================

BlueStation supports TETRA authentication out of the box. Air interface
encryption with the TETRA Encryption Algorithms (TEA1, TEA2, TEA3) is only
used after you explicitly approve it for your set of base stations.

Especially relevant is that on a HAM radio license, operating using 
encryption is generally forbidden. Authentication may be fine. 

By approving, you confirm that:
- You are aware of limitations on the use of encryption in refuses
- You can legally use the TEA algorithm(s)

Please note:
Use of TetraPack with an encryption-enabled configuration is disabled: a base
station configured with security class 3 refuses to connect to the TetraPack
Brew endpoint (core.tetrapack.online).

You can run this command again to change or withdraw use of AIE algorithms.";

/// The operator types this to approve.
pub const AIE_CONSENT_PHRASE: &str = "I am licensed to use the selected TETRA encryption algorithms";

/// Algorithms enabled when `aie_enabled_algs` is omitted.
pub const DEFAULT_AIE_ALGS: [AieAlg; 2] = [AieAlg::Tea1, AieAlg::Tea3];

#[derive(Debug, Clone)]
pub struct CfgSecurity {
    pub security_class: SecurityClass,
    /// Algorithms the base station may use in class 3, sorted and without duplicates.
    pub aie_enabled_algs: Vec<AieAlg>,
    /// Approval of air interface encryption, see [`AieApprovalBinding`].
    pub aie_approval: Option<String>,
}

impl Default for CfgSecurity {
    fn default() -> Self {
        Self {
            security_class: SecurityClass::Class1,
            aie_enabled_algs: DEFAULT_AIE_ALGS.to_vec(),
            aie_approval: None,
        }
    }
}

#[derive(Default, Deserialize)]
pub struct SecurityDto {
    pub security_class: Option<u8>,
    pub aie_enabled_algs: Option<Vec<String>>,
    pub aie_approval: Option<String>,

    #[serde(flatten)]
    pub extra: HashMap<String, Value>,
}

pub fn security_dto_to_cfg(dto: SecurityDto) -> Result<CfgSecurity, String> {
    let security_class = match SecurityClass::try_from(dto.security_class.unwrap_or(1)) {
        Ok(SecurityClass::Class1) => SecurityClass::Class1,
        Ok(SecurityClass::Class2) => return Err("security: security class 2 currently unsupported".to_string()),
        Ok(SecurityClass::Class3) => SecurityClass::Class3,
        Err(_) => return Err("security: security_class should be 1, 2 or 3".to_string()),
    };
    let aie_enabled_algs = match dto.aie_enabled_algs {
        Some(names) => parse_aie_algs(&names).map_err(|e| format!("security: aie_enabled_algs: {e}"))?,
        None => DEFAULT_AIE_ALGS.to_vec(),
    };
    Ok(CfgSecurity {
        security_class,
        aie_enabled_algs,
        aie_approval: dto.aie_approval,
    })
}

/// Config name of an algorithm, e.g. "TEA1".
pub fn aie_alg_name(alg: AieAlg) -> &'static str {
    match alg {
        AieAlg::Tea1 => "TEA1",
        AieAlg::Tea2 => "TEA2",
        AieAlg::Tea3 => "TEA3",
        AieAlg::Tea4 => "TEA4",
        AieAlg::Tea5 => "TEA5",
        AieAlg::Tea6 => "TEA6",
        AieAlg::Tea7 => "TEA7",
    }
}

/// Comma separated config names, e.g. "TEA1, TEA3".
pub fn aie_alg_list(algs: &[AieAlg]) -> String {
    algs.iter().map(|alg| aie_alg_name(*alg)).collect::<Vec<_>>().join(", ")
}

/// Parse algorithm names (case-insensitive), returning them sorted and without duplicates.
pub fn parse_aie_algs<S: AsRef<str>>(names: &[S]) -> Result<Vec<AieAlg>, String> {
    let mut algs = Vec::new();
    for name in names {
        let alg = match name.as_ref().trim().to_ascii_uppercase().as_str() {
            "TEA1" => AieAlg::Tea1,
            "TEA2" => AieAlg::Tea2,
            "TEA3" => AieAlg::Tea3,
            _ => return Err(format!("unknown algorithm '{}', expected TEA1, TEA2 or TEA3", name.as_ref())),
        };
        if !algs.contains(&alg) {
            algs.push(alg);
        }
    }
    if algs.is_empty() {
        return Err("list at least one algorithm".to_string());
    }
    algs.sort_by_key(|alg| alg.to_pdu_ksg_number());
    Ok(algs)
}

/// A node ID names a base station (e.g. "bs01") and is part of its AIE approval.
pub fn validate_node_id(node_id: &str) -> Result<(), String> {
    let valid_chars = node_id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    if node_id.is_empty() || node_id.len() > 64 || !valid_chars {
        return Err(format!(
            "node_id '{node_id}' must be 1-64 characters of letters, digits, '-' and '_'"
        ));
    }
    Ok(())
}

/// The settings an AIE approval applies to. Changing any of them revokes the approval.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AieApprovalBinding {
    pub node_id: String,
    pub mcc: u16,
    pub mnc: u16,
    /// Sorted and without duplicates, as returned by [`parse_aie_algs`]
    pub algs: Vec<AieAlg>,
}

impl AieApprovalBinding {
    /// The `aie_approval` value for these settings: the notice version and a SHA-256 hash over
    /// the notice and the settings.
    pub fn approval(&self) -> String {
        let algs = self
            .algs
            .iter()
            .map(|alg| aie_alg_name(*alg).to_ascii_lowercase())
            .collect::<Vec<_>>()
            .join(",");
        let input = format!(
            "bluestation-aie-approval|{AIE_NOTICE_VERSION}|{AIE_NOTICE}|{}|{}|{}|{algs}",
            self.node_id, self.mcc, self.mnc
        );
        let hash: String = Sha256::digest(input.as_bytes()).iter().map(|b| format!("{b:02x}")).collect();
        format!("{AIE_NOTICE_VERSION}:{hash}")
    }

    pub fn describe(&self) -> String {
        format!(
            "node {}, MCC {}, MNC {}, {}",
            self.node_id,
            self.mcc,
            self.mnc,
            aie_alg_list(&self.algs)
        )
    }
}

/// Show the notice and what the approval applies to, and ask the operator to type
/// [`AIE_CONSENT_PHRASE`]. Returns whether they did.
pub fn ask_aie_consent(input: &mut impl BufRead, output: &mut impl Write, binding: &AieApprovalBinding) -> io::Result<bool> {
    ask_aie_consent_for(input, output, &binding.describe())
}

/// [`ask_aie_consent`] for an approval described by `scope`, e.g. one covering several nodes.
pub fn ask_aie_consent_for(input: &mut impl BufRead, output: &mut impl Write, scope: &str) -> io::Result<bool> {
    writeln!(output, "{AIE_NOTICE}\n")?;
    writeln!(output, "This approval applies to {scope}.")?;
    writeln!(
        output,
        "Changing the node ID, MCC, MNC or enabled algorithms revokes it.\n\nTo approve, type exactly:\n    {AIE_CONSENT_PHRASE}"
    )?;
    write!(output, "> ")?;
    output.flush()?;
    let mut answer = String::new();
    input.read_line(&mut answer)?;
    Ok(answer.trim() == AIE_CONSENT_PHRASE)
}

/// Write `node_id`, `[security] aie_enabled_algs` and `aie_approval` for `binding` into a base
/// station config, keeping its other contents and comments.
pub fn write_aie_approval(doc: &mut DocumentMut, binding: &AieApprovalBinding) {
    set_value(doc.as_table_mut(), "node_id", binding.node_id.as_str().into());
    if !doc.get("security").is_some_and(Item::is_table) {
        doc.insert("security", Item::Table(Table::new()));
    }
    let security = doc["security"].as_table_mut().expect("[security] is a table");
    let algs: Array = binding.algs.iter().map(|alg| aie_alg_name(*alg)).collect();
    set_value(security, "aie_enabled_algs", algs.into());
    set_value(security, "aie_approval", binding.approval().into());
}

/// [`write_aie_approval`] into the base station config file at `path`.
pub fn write_aie_approval_to_file(path: &Path, binding: &AieApprovalBinding) -> Result<(), String> {
    let text = fs::read_to_string(path).map_err(|e| format!("Cannot read {}: {e}", path.display()))?;
    let mut doc: DocumentMut = text.parse().map_err(|e| format!("Invalid TOML in {}: {e}", path.display()))?;
    write_aie_approval(&mut doc, binding);
    fs::write(path, doc.to_string()).map_err(|e| format!("Cannot write {}: {e}", path.display()))
}

/// Remove `[security] aie_approval` from the base station config file at `path`, keeping its other
/// contents and comments. Returns whether there was an approval to remove.
pub fn revoke_aie_approval_in_file(path: &Path) -> Result<bool, String> {
    let text = fs::read_to_string(path).map_err(|e| format!("Cannot read {}: {e}", path.display()))?;
    let mut doc: DocumentMut = text.parse().map_err(|e| format!("Invalid TOML in {}: {e}", path.display()))?;
    let removed = doc
        .get_mut("security")
        .and_then(Item::as_table_mut)
        .is_some_and(|security| security.remove("aie_approval").is_some());
    if removed {
        fs::write(path, doc.to_string()).map_err(|e| format!("Cannot write {}: {e}", path.display()))?;
    }
    Ok(removed)
}

/// Set `[security] security_class` in the base station config file at `path`, keeping its other
/// contents and comments. Returns whether the file changed.
pub fn set_security_class_in_file(path: &Path, class: u8) -> Result<bool, String> {
    let text = fs::read_to_string(path).map_err(|e| format!("Cannot read {}: {e}", path.display()))?;
    let mut doc: DocumentMut = text.parse().map_err(|e| format!("Invalid TOML in {}: {e}", path.display()))?;
    write_security_class(&mut doc, class);
    let changed = doc.to_string() != text;
    if changed {
        fs::write(path, doc.to_string()).map_err(|e| format!("Cannot write {}: {e}", path.display()))?;
    }
    Ok(changed)
}

/// Set `[security] security_class` in a base station config.
pub fn write_security_class(doc: &mut DocumentMut, class: u8) {
    if !doc.get("security").is_some_and(Item::is_table) {
        doc.insert("security", Item::Table(Table::new()));
    }
    let security = doc["security"].as_table_mut().expect("[security] is a table");
    set_value(security, "security_class", i64::from(class).into());
}

/// Set a value, keeping the comments around an existing one.
fn set_value(table: &mut Table, key: &str, mut new: toml_edit::Value) {
    if let Some(old) = table.get_mut(key).and_then(Item::as_value_mut) {
        *new.decor_mut() = old.decor().clone();
        *old = new;
    } else {
        table.insert(key, Item::Value(new));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn binding() -> AieApprovalBinding {
        AieApprovalBinding {
            node_id: "bs01".to_string(),
            mcc: 204,
            mnc: 1337,
            algs: vec![AieAlg::Tea1, AieAlg::Tea3],
        }
    }

    #[test]
    fn test_approval_is_stable() {
        // Changes when the notice or hash input changes, which revokes all existing approvals:
        // only acceptable together with a new AIE_NOTICE_VERSION.
        assert_eq!(
            binding().approval(),
            "v1:cba145284dc21c057e11764a31409a15162e2ef7d4436f711a0f00596f085c55"
        );
    }

    #[test]
    fn test_approval_binds_all_settings() {
        let approval = binding().approval();
        let changed = [
            AieApprovalBinding {
                node_id: "bs02".into(),
                ..binding()
            },
            AieApprovalBinding { mcc: 205, ..binding() },
            AieApprovalBinding { mnc: 1338, ..binding() },
            AieApprovalBinding {
                algs: vec![AieAlg::Tea1],
                ..binding()
            },
            AieApprovalBinding {
                algs: vec![AieAlg::Tea1, AieAlg::Tea2, AieAlg::Tea3],
                ..binding()
            },
        ];
        for other in changed {
            assert_ne!(other.approval(), approval, "{other:?}");
        }
    }

    #[test]
    fn test_parse_aie_algs() {
        assert_eq!(parse_aie_algs(&["tea3", "TEA1", "Tea3"]).unwrap(), vec![AieAlg::Tea1, AieAlg::Tea3]);
        assert!(parse_aie_algs::<&str>(&[]).is_err());
        assert!(parse_aie_algs(&["TEA4"]).is_err());
    }

    #[test]
    fn test_consent_requires_exact_phrase() {
        let mut output = Vec::new();
        let phrase = format!("{AIE_CONSENT_PHRASE}\n");
        assert!(ask_aie_consent(&mut phrase.as_bytes(), &mut output, &binding()).unwrap());
        assert!(
            String::from_utf8(output)
                .unwrap()
                .contains("node bs01, MCC 204, MNC 1337, TEA1, TEA3")
        );
        for answer in ["yes\n", "", "I am licensed\n"] {
            assert!(!ask_aie_consent(&mut answer.as_bytes(), &mut Vec::new(), &binding()).unwrap());
        }
    }

    #[test]
    fn test_write_aie_approval_keeps_comments() {
        let mut doc: DocumentMut =
            "config_version = \"0.7\"\n\n# Name\nnode_id = \"old\" # Node\n\n[security]\n# Class\nsecurity_class = 3\n# Algs\naie_enabled_algs = [\"TEA2\"]\n"
                .parse()
                .unwrap();
        write_aie_approval(&mut doc, &binding());
        let text = doc.to_string();
        assert!(text.contains("\n\n# Name\nnode_id = \"bs01\" # Node\n"), "{text}");
        assert!(text.contains("# Class\nsecurity_class = 3"), "{text}");
        assert!(text.contains("# Algs\naie_enabled_algs = [\"TEA1\", \"TEA3\"]"), "{text}");
        assert!(text.contains(&format!("aie_approval = \"{}\"", binding().approval())), "{text}");

        let mut doc: DocumentMut = "config_version = \"0.7\"\n".parse().unwrap();
        write_aie_approval(&mut doc, &binding());
        let parsed: toml::Table = doc.to_string().parse().unwrap();
        assert_eq!(parsed["node_id"].as_str(), Some("bs01"));
        assert_eq!(parsed["security"]["aie_approval"].as_str(), Some(binding().approval().as_str()));
    }
}

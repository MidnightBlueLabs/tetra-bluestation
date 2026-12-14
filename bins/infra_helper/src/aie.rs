//! Approval of air interface encryption (TEA) for base stations, recorded in secrets.toml.
//! `generate-configs` writes it into their configs.

use std::io;
use std::path::Path;

use serde::{Deserialize, Serialize};
use tetra_config::bluestation_bs::{AieApprovalBinding, aie_alg_list, aie_alg_name, ask_aie_consent_for, parse_aie_algs};
use tetra_core::AieAlg;

use crate::Result;
use crate::infra::{NodeType, Secrets};
use crate::network::NetworkSettings;

/// An operator's approval of air interface encryption for one base station.
#[derive(Deserialize, Serialize)]
pub(crate) struct AieConsent {
    /// Enabled algorithms, e.g. ["TEA1", "TEA3"]
    pub algs: Vec<String>,
    /// The `aie_approval` for this node, its network and `algs`
    pub approval: String,
}

/// The settings of the infrastructure-wide approval: it is bound to this ID, which is no valid node ID.
const INFRA_ID: &str = "*";

impl AieConsent {
    fn new(binding: &AieApprovalBinding) -> Self {
        Self {
            algs: binding.algs.iter().map(|alg| aie_alg_name(*alg).to_string()).collect(),
            approval: binding.approval(),
        }
    }

    /// The approval's settings, if it still matches the node ID and network.
    pub fn binding(&self, id: &str, network: NetworkSettings) -> Result<Option<AieApprovalBinding>> {
        let binding = binding(id, network, parse_aie_algs(&self.algs)?);
        Ok((binding.approval() == self.approval).then_some(binding))
    }
}

/// Algorithms of the infrastructure-wide approval, if that is still valid; none otherwise.
pub(crate) fn approved_algs(secrets: &Secrets) -> Vec<AieAlg> {
    let Some(network) = secrets.network else {
        return Vec::new();
    };
    match secrets.aie.as_ref().map(|aie| aie.binding(INFRA_ID, network)) {
        Some(Ok(Some(binding))) => binding.algs,
        _ => Vec::new(),
    }
}

/// The approval for new base station `id` from the infrastructure-wide approval, if that is still valid.
pub(crate) fn carried_forward(secrets: &Secrets, id: &str) -> Option<AieConsent> {
    let network = secrets.network?;
    let infra = secrets.aie.as_ref()?.binding(INFRA_ID, network).ok()??;
    Some(AieConsent::new(&binding(id, network, infra.algs)))
}

fn binding(id: &str, network: NetworkSettings, algs: Vec<AieAlg>) -> AieApprovalBinding {
    AieApprovalBinding {
        node_id: id.to_string(),
        mcc: network.mcc,
        mnc: network.mnc,
        algs,
    }
}

/// Parse an algorithm selection: "none" (nothing, an empty list) or algorithm names.
fn parse_selection<S: AsRef<str>>(names: &[S]) -> std::result::Result<Vec<AieAlg>, String> {
    match names {
        [name] if name.as_ref().trim().eq_ignore_ascii_case("none") => Ok(Vec::new()),
        _ => parse_aie_algs(names),
    }
}

/// Ask for the algorithms to enable; none by default, which returns an empty list.
fn prompt_algs() -> Result<Vec<AieAlg>> {
    loop {
        let reply = crate::ask(
            "Algorithms to enable: none (default) or list of supported algorithms (TEA1,TEA2,TEA3) [none]:",
            "none",
        )?;
        match parse_selection(&reply.split(',').collect::<Vec<_>>()) {
            Ok(algs) => return Ok(algs),
            Err(e) => println!("[i] {e}."),
        }
    }
}

/// `approve-aie`: choose the algorithms for all base stations, now and added later, and record the
/// approval in secrets.toml. Choosing none revokes it. Configs are only written by `generate-configs`.
pub fn approve(directory: &Path, algs: Option<Vec<String>>) -> Result<()> {
    let (_lock, mut secrets) = Secrets::load_for_update(directory)?;
    let network = secrets.network.ok_or(crate::network::MISSING)?;
    let ids: Vec<String> = secrets
        .nodes
        .iter()
        .filter(|(_, node)| node.kind == NodeType::BaseStation)
        .map(|(id, _)| id.clone())
        .collect();
    let algs = match algs {
        Some(names) => parse_selection(&names).map_err(|e| format!("--aie-algs: {e}"))?,
        None => prompt_algs()?,
    };
    if algs.is_empty() {
        return revoke(directory, secrets);
    }

    let stations = if ids.is_empty() {
        "no base stations yet".to_string()
    } else {
        ids.join(", ")
    };
    let scope = format!(
        "all base stations of this infrastructure ({stations}) and those added later, MCC {}, MNC {}, {}",
        network.mcc,
        network.mnc,
        aie_alg_list(&algs)
    );
    println!();
    if !ask_aie_consent_for(&mut io::stdin().lock(), &mut io::stdout(), &scope)? {
        return Err("Not approved; nothing changed.".into());
    }
    secrets.aie = Some(AieConsent::new(&binding(INFRA_ID, network, algs.clone())));
    let bindings: Vec<_> = ids.iter().map(|id| binding(id, network, algs.clone())).collect();
    for binding in &bindings {
        secrets.nodes.get_mut(&binding.node_id).expect("listed above").aie = Some(AieConsent::new(binding));
    }
    secrets.save(directory)?;
    println!("[+] Approved air interface encryption for {scope}");

    warn_without_subscriber_service(&secrets);
    if secrets.tetrapack.is_some() {
        println!("[!] This network uses TetraPack; a base station with security class 3 refuses to connect to it.");
    }
    hint_generate_configs(&secrets);
    Ok(())
}

/// Remove the approval from `secrets`.
fn revoke(directory: &Path, mut secrets: Secrets) -> Result<()> {
    secrets.aie = None;
    for node in secrets.nodes.values_mut() {
        node.aie = None;
    }
    secrets.save(directory)?;
    println!("[+] No algorithms selected: air interface encryption is not approved for any base station.");
    hint_generate_configs(&secrets);
    Ok(())
}

/// The approval changes the base station configs (`aie_approval`, `security_class`) and the
/// subscriber service config (`aie_enabled_algs`), which only `generate-configs` writes.
fn hint_generate_configs(secrets: &Secrets) {
    if secrets
        .nodes
        .values()
        .any(|node| matches!(node.kind, NodeType::BaseStation | NodeType::SubscriberService))
    {
        println!(
            "[i] Run 'infra_helper generate-configs' to update the base station and subscriber service configs, \
             then restart the nodes it lists."
        );
    }
}

/// Security class 3 needs the CCKs, which only the subscriber service provides.
pub(crate) fn warn_without_subscriber_service(secrets: &Secrets) {
    if !secrets.nodes.values().any(|node| node.kind == NodeType::SubscriberService) {
        println!(
            "[!] Security class 3 needs a subscriber service, which provides the CCKs: \
             add one with 'infra_helper add subscriber-service'."
        );
    }
}

/// Tell which algorithms a newly added base station `id` will have enabled.
pub(crate) fn report_for_new(secrets: &Secrets, id: &str) -> Option<AieConsent> {
    let consent = carried_forward(secrets, id);
    match &consent {
        Some(consent) => println!(
            "[i] Air interface encryption algorithms enabled for {id}: {} (approved for all base stations)",
            consent.algs.join(", ")
        ),
        None => println!("[i] Air interface encryption algorithms enabled for {id}: none. See 'infra_helper approve-aie'."),
    }
    consent
}
/// Describe a node's approval for 'show'.
pub(crate) fn describe(consent: &AieConsent, id: &str, network: Option<NetworkSettings>) -> String {
    let valid = network.is_some_and(|network| consent.binding(id, network).is_ok_and(|b| b.is_some()));
    let algs = parse_aie_algs(&consent.algs).map(|algs| aie_alg_list(&algs)).unwrap_or_default();
    if valid {
        format!("  (encryption approved: {algs})")
    } else {
        "  (encryption approval revoked: run 'infra_helper approve-aie')".to_string()
    }
}

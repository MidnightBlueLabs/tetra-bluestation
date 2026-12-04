//! `bluestation-bs --approve-aie`: the operator's approval of air interface encryption, written
//! into the base station config.

use std::io::{self, BufRead, Write};
use std::path::Path;

use tetra_config::bluestation_bs::{
    AieApprovalBinding, aie_alg_list, ask_aie_consent, parse_aie_algs, parsing, validate_node_id, write_aie_approval_to_file,
};
use tetra_core::SecurityClass;
use tetra_crypto::components::aie;

pub fn approve_aie(config_path: &str, algs: Option<Vec<String>>) -> Result<(), String> {
    let cfg = parsing::from_file(config_path).map_err(|e| format!("Failed to load configuration from {config_path}: {e}"))?;
    let stdin = io::stdin();
    let mut input = stdin.lock();
    let mut output = io::stdout();

    let node_id = match cfg.node_id.clone() {
        Some(node_id) => node_id,
        None => prompt_node_id(&mut input, &mut output).map_err(|e| e.to_string())?,
    };
    validate_node_id(&node_id)?;
    let algs = match algs {
        Some(names) => parse_aie_algs(&names).map_err(|e| format!("--aie-algs: {e}"))?,
        None => cfg.security.aie_enabled_algs.clone(),
    };
    let binding = AieApprovalBinding {
        node_id,
        mcc: cfg.net.mcc,
        mnc: cfg.net.mnc,
        algs,
    };

    if cfg.security.aie_approval.as_deref() == Some(binding.approval().as_str()) && cfg.node_id.is_some() {
        println!("Air interface encryption is already approved for {}.", binding.describe());
        return Ok(());
    }
    if !ask_aie_consent(&mut input, &mut output, &binding).map_err(|e| e.to_string())? {
        return Err("Not approved; the config is unchanged.".to_string());
    }
    write_aie_approval_to_file(Path::new(config_path), &binding)?;
    println!("Approved: wrote node_id, security.aie_enabled_algs and security.aie_approval to {config_path}.");

    let missing: Vec<_> = binding.algs.iter().copied().filter(|alg| !aie::is_compiled(*alg)).collect();
    if !missing.is_empty() {
        println!("Note: this build does not include {}.", aie_alg_list(&missing));
    }
    if cfg.security.security_class != SecurityClass::Class3 {
        println!("Set security_class = 3 in its [security] section to use air interface encryption.");
    }
    Ok(())
}

fn prompt_node_id(input: &mut impl BufRead, output: &mut impl Write) -> io::Result<String> {
    write!(output, "The config has no node_id. Name this base station (e.g. bs01): ")?;
    output.flush()?;
    let mut node_id = String::new();
    input.read_line(&mut node_id)?;
    Ok(node_id.trim().to_string())
}

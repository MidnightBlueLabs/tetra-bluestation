//! The subscriber service's admission policy, asked when the service is added and written as the
//! `[bootstrap]` section of its main config. The service applies it only when it creates a new
//! database; later changes are made in the control dashboard.

use serde::{Deserialize, Serialize};
use tetra_core::AieAlg;
use tetra_core::ssiset::SsiSet;
use toml_edit::{DocumentMut, InlineTable, Item, value};

use crate::{Result, ask, ask_yes_no_default};

/// Label of the talkgroup profile of GSSIs without one of their own.
const DEFAULT_TG_LABEL: &str = "Default";

/// `[subscriber_service]` in secrets.toml: the settings of a new subscriber service database.
#[derive(Clone, Default, Deserialize, Serialize)]
pub(crate) struct SubscriberServiceSettings {
    /// Groups radios without an MS record may use: "all", or comma-separated GSSIs and ranges such
    /// as "91, 2000000-2000099". None refuses such radios.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unknown_ms_groups: Option<String>,
    /// Settings of GSSIs without a talkgroup profile. None makes such GSSIs unusable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_tg_profile: Option<DefaultTgProfile>,
}

#[derive(Clone, Deserialize, Serialize)]
pub(crate) struct DefaultTgProfile {
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aie_alg: Option<AieAlg>,
}

impl SubscriberServiceSettings {
    pub fn validate(&self) -> Result<()> {
        if let Some(groups) = &self.unknown_ms_groups {
            parse_groups(groups).map_err(|e| format!("Invalid subscriber_service.unknown_ms_groups in secrets.toml: {e}"))?;
        }
        if let Some(profile) = &self.default_tg_profile {
            if profile.label.trim().is_empty() {
                return Err("Empty subscriber_service.default_tg_profile label in secrets.toml".into());
            }
            if profile
                .aie_alg
                .is_some_and(|alg| !matches!(alg, AieAlg::Tea1 | AieAlg::Tea2 | AieAlg::Tea3))
            {
                return Err("subscriber_service.default_tg_profile.aie_alg must be Tea1, Tea2 or Tea3".into());
            }
        }
        Ok(())
    }

    /// Replace the `[bootstrap]` section of the subscriber service config `doc` by these settings,
    /// leaving it out when they keep the service's defaults. It goes last, after the comments that
    /// end the example.
    /// A default talkgroup encryption not among the approved `algs` is left out.
    pub fn write_bootstrap(&self, doc: &mut DocumentMut, algs: &[AieAlg]) -> Result<()> {
        doc.remove("bootstrap");
        if self.unknown_ms_groups.is_none() && self.default_tg_profile.is_none() {
            return Ok(());
        }
        let mut bootstrap = toml_edit::Table::new();
        let mut prefix = doc.trailing().as_str().unwrap_or_default().trim_end().to_string();
        if !prefix.is_empty() {
            prefix.push('\n');
        }
        doc.set_trailing("");
        bootstrap.decor_mut().set_prefix(format!(
            "{prefix}\n# Initial settings of a new database, from infra_helper. Ignored once the database exists:\n\
             # then change them in the control service dashboard.\n"
        ));
        if let Some(groups) = &self.unknown_ms_groups {
            bootstrap["unknown_ms_groups"] = value(parse_groups(groups)?.to_string().parse::<toml_edit::Value>()?);
        }
        if let Some(profile) = &self.default_tg_profile {
            let mut table = InlineTable::new();
            table.insert("label", profile.label.as_str().into());
            if let Some(alg) = profile.aie_alg.filter(|alg| algs.contains(alg)) {
                table.insert(
                    "aie_alg",
                    toml::Value::try_from(alg)?.as_str().ok_or("Invalid algorithm name")?.into(),
                );
            }
            bootstrap["default_tg_profile"] = value(table);
        }
        doc["bootstrap"] = Item::Table(bootstrap);
        Ok(())
    }
}

/// Set `aie_enabled_algs` of the subscriber service config `doc` to `algs`, and take a default
/// talkgroup encryption they don't allow out of its `[bootstrap]`, which the service would refuse.
pub(crate) fn write_aie_enabled_algs(doc: &mut DocumentMut, algs: &[AieAlg]) {
    let names: toml_edit::Array = algs.iter().map(|alg| tetra_config::bluestation_bs::aie_alg_name(*alg)).collect();
    match doc.get_mut("aie_enabled_algs").and_then(Item::as_value_mut) {
        Some(existing) => {
            let decor = existing.decor().clone();
            *existing = names.into();
            *existing.decor_mut() = decor;
        }
        None => {
            doc.insert("aie_enabled_algs", value(names));
        }
    }
    let Some(profile) = doc
        .get_mut("bootstrap")
        .and_then(|b| b.get_mut("default_tg_profile"))
        .and_then(Item::as_value_mut)
        .and_then(toml_edit::Value::as_inline_table_mut)
    else {
        return;
    };
    let allowed = profile
        .get("aie_alg")
        .and_then(toml_edit::Value::as_str)
        .is_none_or(|name| algs.iter().any(|alg| format!("{alg:?}").eq_ignore_ascii_case(name)));
    if !allowed {
        profile.remove("aie_alg");
    }
    if algs.is_empty() {
        profile.remove("etee");
    }
}

/// Parse "all", or comma-separated GSSIs and inclusive ranges such as "91, 2000000-2000099", into
/// the config format: "all", or a list of GSSIs and [start, end] ranges.
fn parse_groups(input: &str) -> std::result::Result<toml::Value, String> {
    let input = input.trim();
    if input.eq_ignore_ascii_case("all") {
        return Ok(toml::Value::String("all".into()));
    }
    let gssi = |s: &str| s.trim().parse::<u32>().map_err(|_| format!("'{}' is not a GSSI", s.trim()));
    let mut ranges = Vec::new();
    let mut entries = Vec::new();
    for entry in input.split(',') {
        let (start, end) = match entry.split_once('-') {
            Some((start, end)) => (gssi(start)?, gssi(end)?),
            None => {
                let gssi = gssi(entry)?;
                (gssi, gssi)
            }
        };
        ranges.push((start, end));
        entries.push(if start == end {
            toml::Value::Integer(start.into())
        } else {
            toml::Value::Array(vec![toml::Value::Integer(start.into()), toml::Value::Integer(end.into())])
        });
    }
    SsiSet::try_from_ranges(ranges).map_err(|e| e.to_string())?;
    Ok(toml::Value::Array(entries))
}

fn parse_alg(input: &str) -> Option<Option<AieAlg>> {
    match input.trim().to_ascii_lowercase().as_str() {
        "none" => Some(None),
        "tea1" => Some(Some(AieAlg::Tea1)),
        "tea2" => Some(Some(AieAlg::Tea2)),
        "tea3" => Some(Some(AieAlg::Tea3)),
        _ => None,
    }
}

/// Ask for the admission policy of a new subscriber service. The default talkgroup profile may
/// require one of the approved `algs`; with none, it is clear.
pub(crate) fn prompt(algs: &[AieAlg]) -> Result<SubscriberServiceSettings> {
    println!(
        "[i] The following settings only seed the subscriber service's new database. Afterwards, manage radios,\n    \
         MS and talkgroup profiles in the control service dashboard."
    );
    let mut settings = SubscriberServiceSettings::default();
    if ask_yes_no_default("Admit radios without an MS record?", false)? {
        settings.unknown_ms_groups = Some(loop {
            let reply = ask(
                "Which groups may they use? ('all' or GSSIs/ranges like 91, 2000000-2000099) [all]:",
                "all",
            )?;
            match parse_groups(&reply) {
                Ok(_) => break reply,
                Err(e) => println!("[i] {e}."),
            }
        });
    }
    println!(
        "[i] A GSSI can only be used if it has a talkgroup profile, created in the control service dashboard,\n    \
         or if a default talkgroup profile applies to GSSIs without one."
    );
    if ask_yes_no_default(
        "Should GSSIs without an explicitly defined talkgroup profile be usable (default talkgroup profile)?",
        false,
    )? {
        let aie_alg = if algs.is_empty() {
            println!("[i] Air interface encryption is not approved ('infra_helper approve-aie'), so these groups are clear.");
            None
        } else {
            let names = tetra_config::bluestation_bs::aie_alg_list(algs);
            loop {
                let reply = ask(&format!("Encryption of these groups: none or one of {names} [none]:"), "none")?;
                match parse_alg(&reply) {
                    Some(alg) if alg.is_none_or(|alg| algs.contains(&alg)) => break alg,
                    _ => println!("[i] Enter none or one of {names}."),
                }
            }
        };
        settings.default_tg_profile = Some(DefaultTgProfile {
            label: DEFAULT_TG_LABEL.into(),
            aie_alg,
        });
    }
    Ok(settings)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_accept_all_gssis_and_ranges() {
        assert_eq!(parse_groups(" ALL ").unwrap(), toml::Value::String("all".into()));
        assert_eq!(parse_groups("91, 2000000-2000099").unwrap().to_string(), "[91, [2000000, 2000099]]");
        for invalid in ["", "91,", "x", "20-10", "16777216"] {
            assert!(parse_groups(invalid).is_err(), "{invalid}");
        }
    }
}

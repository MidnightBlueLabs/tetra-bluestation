use tetra_config::bluestation_bs::{AieApprovalBinding, AieApprovalState, SharedConfig, StackConfig, parsing};
use tetra_core::AieAlg;

const BASE: &str = r#"
config_version = "0.7"
stack_mode = "Bs"
node_id = "bs01"

[phy_io]
backend = "None"

[net_info]
mcc = 204
mnc = 1337

[[netcom]]
host = "127.0.0.1"
port = 9003
usage = ["SubscriberService"]

[cell_info]
main_carrier = 1521
freq_band = 4
freq_offset = 0
duplex_spacing = 4
reverse_operation = false
location_area = 2
"#;

fn approval(node_id: &str, algs: &[AieAlg]) -> String {
    AieApprovalBinding {
        node_id: node_id.to_string(),
        mcc: 204,
        mnc: 1337,
        algs: algs.to_vec(),
    }
    .approval()
}

fn parse(base: &str, security: &str) -> StackConfig {
    parsing::from_toml_str(&format!("{base}\n[security]\n{security}")).unwrap()
}

#[test]
fn class3_starts_with_valid_approval() {
    let cfg = parse(
        BASE,
        &format!(
            "security_class = 3\naie_approval = \"{}\"",
            approval("bs01", &[AieAlg::Tea1, AieAlg::Tea3])
        ),
    );
    assert_eq!(cfg.security.aie_enabled_algs, vec![AieAlg::Tea1, AieAlg::Tea3]);
    assert_eq!(cfg.aie_approval_state(), AieApprovalState::Approved);
    assert_eq!(
        cfg.security_summary(),
        "Security: class 3, AIE enabled with TEA1, TEA3 (approved for node bs01, MCC 204, MNC 1337)"
    );
    SharedConfig::try_from_parts(cfg).unwrap();
}

#[test]
fn class3_refused_without_valid_approval() {
    let algs = "aie_enabled_algs = [\"TEA1\", \"TEA3\"]";
    let cases = [
        (BASE.to_string(), format!("security_class = 3\n{algs}"), "requires approval"),
        (
            BASE.replace("node_id = \"bs01\"\n", ""),
            format!(
                "security_class = 3\naie_approval = \"{}\"",
                approval("bs01", &[AieAlg::Tea1, AieAlg::Tea3])
            ),
            "requires node_id",
        ),
        // Changing the node ID, MCC, MNC or algorithms revokes an approval
        (
            BASE.replace("node_id = \"bs01\"", "node_id = \"bs02\""),
            format!(
                "security_class = 3\naie_approval = \"{}\"",
                approval("bs01", &[AieAlg::Tea1, AieAlg::Tea3])
            ),
            "does not match",
        ),
        (
            BASE.replace("mcc = 204", "mcc = 205"),
            format!(
                "security_class = 3\naie_approval = \"{}\"",
                approval("bs01", &[AieAlg::Tea1, AieAlg::Tea3])
            ),
            "does not match",
        ),
        (
            BASE.replace("mnc = 1337", "mnc = 1338"),
            format!(
                "security_class = 3\naie_approval = \"{}\"",
                approval("bs01", &[AieAlg::Tea1, AieAlg::Tea3])
            ),
            "does not match",
        ),
        (
            BASE.to_string(),
            format!(
                "security_class = 3\naie_enabled_algs = [\"TEA1\", \"TEA2\", \"TEA3\"]\naie_approval = \"{}\"",
                approval("bs01", &[AieAlg::Tea1, AieAlg::Tea3])
            ),
            "does not match",
        ),
    ];
    for (base, security, expected) in cases {
        let cfg = parse(&base, &security);
        let error = SharedConfig::try_from_parts(cfg).err().unwrap();
        assert!(error.contains(expected), "{error}");
        assert!(error.contains("--approve-aie"), "{error}");
    }
}

#[test]
fn class1_ignores_approval_and_reports_its_state() {
    let cfg = parse(BASE, "security_class = 1");
    assert_eq!(cfg.security_summary(), "Security: class 1, AIE disabled");
    let cfg = parse(
        BASE,
        &format!("aie_approval = \"{}\"", approval("bs02", &[AieAlg::Tea1, AieAlg::Tea3])),
    );
    assert_eq!(cfg.aie_approval_state(), AieApprovalState::Mismatch);
    assert!(cfg.security_summary().contains("revoked"));
    SharedConfig::try_from_parts(cfg).unwrap();
}

#[test]
fn invalid_security_settings_rejected() {
    for (toml, expected) in [
        (format!("{BASE}\n[security]\naie_enabled_algs = []"), "list at least one algorithm"),
        (format!("{BASE}\n[security]\naie_enabled_algs = [\"TEA4\"]"), "unknown algorithm"),
        (format!("{BASE}\n[security]\nsecurity_class = 2"), "class 2 currently unsupported"),
        (format!("{BASE}\n[security]\nunknown = 1"), "Unrecognized fields in security"),
        (format!("{BASE}security_class = 3"), "use security.security_class"),
        (format!("{BASE}restrict_tea_version = 2"), "use security.aie_enabled_algs"),
        (BASE.replace("\"0.7\"", "\"0.6\""), "config_version 0.6 is outdated"),
    ] {
        let error = parsing::from_toml_str(&toml).err().unwrap().to_string();
        assert!(error.contains(expected), "{error}");
    }

    let cfg = parsing::from_toml_str(&BASE.replace("\"bs01\"", "\"bs 01\"")).unwrap();
    assert!(SharedConfig::try_from_parts(cfg).err().unwrap().contains("node_id"));

    let cfg = parse(
        &BASE.replace(
            "[[netcom]]\nhost = \"127.0.0.1\"\nport = 9003\nusage = [\"SubscriberService\"]\n",
            "",
        ),
        &format!(
            "security_class = 3\naie_approval = \"{}\"",
            approval("bs01", &[AieAlg::Tea1, AieAlg::Tea3])
        ),
    );
    assert!(
        SharedConfig::try_from_parts(cfg)
            .err()
            .unwrap()
            .contains("needs a subscriber service")
    );
}

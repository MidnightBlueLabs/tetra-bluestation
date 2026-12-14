use tetra_config::bluestation_bs::{AieApprovalBinding, DEFAULT_AIE_ALGS, SharedConfig, StackConfig, parsing};

fn config(security_class: u8, host: Option<&str>, port: u16, tls: bool) -> StackConfig {
    let approval = AieApprovalBinding {
        node_id: "bs01".to_string(),
        mcc: 204,
        mnc: 1337,
        algs: DEFAULT_AIE_ALGS.to_vec(),
    }
    .approval();
    let mut toml = format!(
        r#"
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

[security]
security_class = {security_class}
aie_approval = "{approval}"
"#,
    );
    if let Some(host) = host {
        toml.push_str(&format!(
            r#"
[brew]
host = "{host}"
port = {port}
tls = {tls}
username = "123456700"
password = "test"
"#,
        ));
    }
    parsing::from_toml_str(&toml).expect("valid TOML and Class 3 key")
}

#[test]
fn class3_rejects_tetrapack_regardless_of_dns_case_port_or_tls() {
    for host in [
        "core.tetrapack.online",
        "CORE.TETRAPACK.ONLINE",
        "core.tetrapack.online.",
        "Core.TetraPack.Online.",
    ] {
        for port in [443, 8443] {
            for tls in [true, false] {
                let cfg = config(3, Some(host), port, tls);
                let error = cfg.validate().expect_err("Class 3 must reject TetraPack");
                assert!(error.contains("security.security_class = 3"));
                assert!(error.contains("brew.host = core.tetrapack.online"));
                assert!(error.contains("Remove [brew]"));
                assert!(matches!(SharedConfig::try_from_parts(cfg), Err(e) if e == error));
            }
        }
    }
}

#[test]
fn class1_allows_tetrapack() {
    for host in [
        "core.tetrapack.online",
        "CORE.TETRAPACK.ONLINE",
        "core.tetrapack.online.",
        "Core.TetraPack.Online.",
    ] {
        let cfg = config(1, Some(host), 443, true);
        assert!(cfg.brew.as_ref().unwrap().is_tetrapack());
        assert!(SharedConfig::try_from_parts(cfg).is_ok());
    }
}

#[test]
fn class3_allows_other_hosts_or_no_brew() {
    for host in [
        None,
        Some("brew.example.org"),
        Some("core.tetrapack.online.example.org"),
        Some("other.tetrapack.online"),
    ] {
        let cfg = config(3, host, 443, true);
        assert!(!cfg.brew.as_ref().is_some_and(|brew| brew.is_tetrapack()));
        assert!(SharedConfig::try_from_parts(cfg).is_ok());
    }
}

#[test]
#[should_panic(expected = "Invalid stack configuration: security.security_class = 3 cannot be combined")]
fn infallible_constructor_also_rejects_class3_with_tetrapack() {
    SharedConfig::from_parts(config(3, Some("core.tetrapack.online"), 443, true));
}

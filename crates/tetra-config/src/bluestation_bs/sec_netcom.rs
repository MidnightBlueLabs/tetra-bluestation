//! The `[[netcom]]` section. Its types live in [`tetra_netcom::client::config`], shared with the
//! services that have no radio stack, and are re-exported here for the stack.

pub use tetra_netcom::client::config::{
    CfgNetcom, CfgNetcomDto, apply_netcom_patch, deserialize_netcom_section, parse_netcom_section, resolve_ca_cert_path,
    resolve_config_path, validate_netcom_endpoints,
};

#[cfg(test)]
mod tests {
    use crate::bluestation_bs::parsing::from_toml_str;
    use tetra_netcom::protocols::netcom::NetcomServiceUsage;

    #[test]
    fn test_netcom_usage() {
        let config = r#"
config_version = "0.7"
stack_mode = "Bs"
[phy_io]
backend = "None"
[net_info]
mcc = 204
mnc = 1337
[cell_info]
main_carrier = 1521
freq_band = 4
freq_offset = 0
duplex_spacing = 4
reverse_operation = false
location_area = 2
[[netcom]]
host = "127.0.0.1"
port = 9003
usage = ["MsAuthQuery", "GroupStoreQuery"]
"#;
        let cfg = from_toml_str(config).unwrap();
        assert_eq!(
            cfg.netcom[0].usage,
            [NetcomServiceUsage::MsAuthQuery, NetcomServiceUsage::GroupStoreQuery]
                .into_iter()
                .collect()
        );
    }

    fn config_with_netcom(netcom: &str) -> String {
        format!(
            r#"
config_version = "0.7"
stack_mode = "Bs"
[phy_io]
backend = "None"
[net_info]
mcc = 204
mnc = 1337
[cell_info]
main_carrier = 1521
freq_band = 4
freq_offset = 0
duplex_spacing = 4
reverse_operation = false
location_area = 2
{netcom}"#
        )
    }

    #[test]
    fn test_remote_servers_file() {
        use crate::bluestation_bs::parsing::from_file;
        use std::path::Path;

        let directory = std::env::temp_dir().join(format!(
            "bs-remote-servers-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(directory.join("links")).unwrap();
        let config = directory.join("bs.toml");
        let write_config = |netcom: &str| {
            let main = format!("remote_servers_file = 'links/servers.toml'\n{}", config_with_netcom(netcom));
            std::fs::write(&config, main).unwrap();
        };
        let servers = "[brew]\nhost = 'nc01'\nport = 9005\ntls = true\nca_cert = 'ca.pem'\nusername = 'bs01'\npassword = 'p'\n\
                       [[netcom]]\nhost = 'ctl01'\nport = 9002\nuse_tls = true\nca_cert = './ca.pem'\n";
        std::fs::write(directory.join("links/servers.toml"), servers).unwrap();

        write_config("[[netcom]]\nhost = 'ss01'\nport = 9003\nuse_tls = true\nca_cert = 'main-ca.pem'\n");
        let cfg = from_file(&config).unwrap();
        let brew = cfg.brew.unwrap();
        assert_eq!(brew.host, "nc01");
        assert_eq!(Path::new(brew.ca_cert.as_deref().unwrap()), directory.join("links/ca.pem"));
        let hosts: Vec<_> = cfg.netcom.iter().map(|e| e.host.as_str()).collect();
        assert_eq!(hosts, ["ss01", "ctl01"], "inline entries come first");
        assert_eq!(Path::new(cfg.netcom[0].ca_cert.as_deref().unwrap()), directory.join("main-ca.pem"));
        assert_eq!(
            Path::new(cfg.netcom[1].ca_cert.as_deref().unwrap()),
            directory.join("links/./ca.pem")
        );

        write_config("[[netcom]]\nhost = 'CTL01'\nport = 9002\n");
        assert!(from_file(&config).is_err(), "duplicate endpoint across files");
        write_config("[brew]\nhost = 'x'\ntls = false\nusername = 'u'\npassword = 'p'\n");
        assert!(from_file(&config).is_err(), "[brew] in both files");
        std::fs::write(
            directory.join("links/servers.toml"),
            "[brew]\nhost = 'x'\ntls = false\nusername = 'u'\npassword = 'p'\ntypo = 1\n",
        )
        .unwrap();
        write_config("");
        assert!(from_file(&config).is_err(), "unknown brew field");
        std::fs::remove_file(directory.join("links/servers.toml")).unwrap();
        assert!(from_file(&config).is_err(), "missing file");
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn test_netcom_endpoints_must_be_unique_and_unlabelled() {
        let ep = |host: &str, port: u16| format!("[[netcom]]\nhost = \"{host}\"\nport = {port}\n");

        assert!(from_toml_str(&config_with_netcom(&format!("{}{}", ep("auc", 9003), ep("auc", 9002)))).is_ok());
        assert!(from_toml_str(&config_with_netcom(&format!("{}{}", ep("auc", 9003), ep("AUC", 9003)))).is_err());
        let labelled = from_toml_str(&config_with_netcom(&format!("{}label = \"auc\"\n", ep("auc", 9003))));
        assert!(labelled.is_err_and(|e| e.to_string().contains("`label` is no longer supported")));
        assert!(
            from_toml_str(&config_with_netcom(&format!("{}typo = 1\n", ep("auc", 9003)))).is_err(),
            "unknown field"
        );
    }
}

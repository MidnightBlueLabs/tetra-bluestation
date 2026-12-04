use std::path::{Path, PathBuf};
use tetra_config::bluestation_bs::parsing;

struct ConfigDirectory(PathBuf);

impl Drop for ConfigDirectory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn ca_certificates_are_relative_to_the_config_file() {
    // Exercise both absolute and relative config filenames without changing the process cwd.
    for base in [std::env::temp_dir(), PathBuf::from(".")] {
        let directory = ConfigDirectory(base.join(format!("ca-path-test-{}", uuid::Uuid::new_v4())));
        std::fs::create_dir(&directory.0).unwrap();
        std::fs::create_dir(directory.0.join("certs")).unwrap();
        std::fs::write(directory.0.join("certs/ca-cert.pem"), b"test CA").unwrap();
        let absolute_ca = std::env::current_dir().unwrap().join(&directory.0).join("certs/ca-cert.pem");
        let config_path = directory.0.join("bs.toml");
        let text = format!(
            r#"config_version = "0.7"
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
[brew]
host = "brew.example.org"
tls = true
ca_cert = "certs/ca-cert.pem"
username = "bs"
password = "test"
[[netcom]]
host = "relative"
port = 9001
use_tls = true
ca_cert = "./certs/../certs/ca-cert.pem"
[[netcom]]
host = "absolute"
port = 9002
use_tls = true
ca_cert = '{}'
[[netcom]]
host = "default-roots"
port = 9003
use_tls = true
"#,
            absolute_ca.display()
        );
        std::fs::write(&config_path, &text).unwrap();
        let cfg = parsing::from_file(&config_path).unwrap();
        let brew_ca = cfg.brew.unwrap().ca_cert.unwrap();
        assert_eq!(Path::new(&brew_ca), directory.0.join("certs/ca-cert.pem"));
        assert_eq!(std::fs::read(brew_ca).unwrap(), b"test CA");
        assert_eq!(std::fs::read(cfg.netcom[0].ca_cert.as_ref().unwrap()).unwrap(), b"test CA");
        assert_eq!(cfg.netcom[1].ca_cert.as_deref(), absolute_ca.to_str());
        assert!(cfg.netcom[2].ca_cert.is_none());

        // String/reader parsing has no config directory and preserves the provided paths.
        let cfg = parsing::from_reader(text.as_bytes()).unwrap();
        assert_eq!(cfg.brew.unwrap().ca_cert.as_deref(), Some("certs/ca-cert.pem"));
        assert_eq!(cfg.netcom[0].ca_cert.as_deref(), Some("./certs/../certs/ca-cert.pem"));
    }
}

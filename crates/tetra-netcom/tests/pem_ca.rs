use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use tetra_netcom::auth::load_ca_certificates;
use tetra_netcom::client::config::{CfgNetcom, build_control_ws_config};

// Small payloads test PEM decoding; the TLS transport validates X.509 contents.
const CERT: &str = "-----BEGIN CERTIFICATE-----\nAQID\n-----END CERTIFICATE-----\n";

struct PemFile(PathBuf);

impl PemFile {
    fn new(contents: &[u8]) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "netcom-ca-{}-{}.pem",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::write(&path, contents).unwrap();
        Self(path)
    }

    fn path(&self) -> &str {
        self.0.to_str().unwrap()
    }
}

impl Drop for PemFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

#[test]
fn pem_certificates_reach_netcom_transport() {
    for count in [1, 2] {
        let file = PemFile::new(CERT.repeat(count).as_bytes());
        let mut cfg = CfgNetcom {
            host: "localhost".into(),
            port: 443,
            use_tls: true,
            ca_cert: None,
            credentials: None,
            usage: Default::default(),
            authorizations: Default::default(),
        };
        assert!(build_control_ws_config(&cfg).custom_root_certs.is_none());
        cfg.ca_cert = Some(file.path().into());
        let certs = build_control_ws_config(&cfg).custom_root_certs.unwrap();
        assert_eq!(certs.len(), count);
        assert!(certs.iter().all(|cert| cert.as_ref() == [1, 2, 3]));
    }
}

#[test]
fn empty_or_invalid_ca_files_are_rejected_with_their_path() {
    for contents in [
        Vec::new(),
        vec![0x30, 0x82, 0x01, 0x02],
        b"-----BEGIN PRIVATE KEY-----\nAQID\n-----END PRIVATE KEY-----\n".to_vec(),
        format!("{CERT}-----BEGIN CERTIFICATE-----\n!!!\n-----END CERTIFICATE-----\n").into_bytes(),
    ] {
        let file = PemFile::new(&contents);
        let error = load_ca_certificates(file.path()).unwrap_err();
        assert!(error.contains(file.path()), "{error}");
    }
}

#[test]
fn missing_ca_file_is_reported_with_its_path() {
    let file = PemFile::new(CERT.as_bytes());
    std::fs::remove_file(&file.0).unwrap();
    let error = load_ca_certificates(file.path()).unwrap_err();
    assert!(error.contains(file.path()), "{error}");
}

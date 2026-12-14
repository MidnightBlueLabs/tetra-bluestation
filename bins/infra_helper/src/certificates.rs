//! Certificate operations for the infrastructure CA and server nodes.

use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::Write;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::process::Command;

use uuid::Uuid;

use crate::Result;
use crate::infra::{Ca, Node, NodeType, ServerCertificate};

// Use the same 100-year (365-day year) validity for the CA and every server.
const CERT_VALIDITY_DAYS: &str = "36500";
// Apple platforms reject TLS server certificates valid for longer than 825 days, even from a
// private CA, so the browser-facing dashboard certificate is short-lived and renewed instead.
const WEB_CERT_VALIDITY_DAYS: &str = "825";

pub fn private_dir(path: &Path) -> Result<()> {
    let mut builder = DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

pub fn private_file(path: &Path) -> Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    Ok(options.open(path)?)
}

/// Validate the stored PEM certificate before exporting deployment files.
pub(crate) fn validate_certificate(pem: &str) -> Result<()> {
    let temp = TempDir::new()?;
    temp.write("ca-cert.pem", pem)?;
    temp.openssl(&["x509", "-inform", "PEM", "-in", "ca-cert.pem", "-noout"])?;
    Ok(())
}

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Result<Self> {
        let path = std::env::temp_dir().join(format!("infra-helper-{}", Uuid::new_v4()));
        // Do not reuse any pre-existing path, even in the unlikely event of a collision.
        let mut builder = DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&path)?;
        Ok(Self(path))
    }

    fn write(&self, name: &str, value: &str) -> Result<()> {
        private_file(&self.0.join(name))?.write_all(value.as_bytes())?;
        Ok(())
    }

    fn openssl(&self, args: &[&str]) -> Result<String> {
        openssl(Some(&self.0), args)
    }

    fn read(&self, name: &str) -> Result<String> {
        Ok(fs::read_to_string(self.0.join(name))?)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn openssl(directory: Option<&Path>, args: &[&str]) -> Result<String> {
    let mut command = Command::new("openssl");
    command.args(args);
    if let Some(directory) = directory {
        command.current_dir(directory);
    }
    let output = command
        .output()
        .map_err(|e| format!("Could not run OpenSSL (install OpenSSL 1.1.1+): {e}"))?;
    if !output.status.success() {
        return Err(format!("OpenSSL {} failed: {}", args[0], String::from_utf8_lossy(&output.stderr).trim()).into());
    }
    Ok(String::from_utf8(output.stdout)?.trim().to_string())
}

pub fn random_secret() -> Result<String> {
    random_hex(16)
}

/// `bytes` random bytes as lowercase hex digits.
pub fn random_hex(bytes: usize) -> Result<String> {
    let hex = openssl(None, &["rand", "-hex", &bytes.to_string()])?;
    if hex.len() != 2 * bytes || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("OpenSSL rand returned unexpected output".into());
    }
    Ok(hex)
}

pub fn generate_ca() -> Result<Ca> {
    let temp = TempDir::new()?;
    temp.openssl(&[
        "genpkey",
        "-algorithm",
        "EC",
        "-pkeyopt",
        "ec_paramgen_curve:P-384",
        "-out",
        "ca-key.pem",
    ])?;
    temp.openssl(&[
        "req",
        "-x509",
        "-new",
        "-key",
        "ca-key.pem",
        "-sha384",
        "-days",
        CERT_VALIDITY_DAYS,
        "-subj",
        "/CN=BlueStation private CA",
        "-addext",
        "basicConstraints=critical,CA:TRUE,pathlen:0",
        "-addext",
        "keyUsage=critical,keyCertSign,cRLSign",
        "-out",
        "ca-cert.pem",
    ])?;
    Ok(Ca {
        cert: temp.read("ca-cert.pem")?,
        key: temp.read("ca-key.pem")?,
    })
}

pub fn valid_host(host: &str) -> bool {
    if host.parse::<IpAddr>().is_ok() {
        return true;
    }
    // Numeric dotted addresses should not silently become DNS names on an IP typo.
    !host.is_empty()
        && host.len() <= 253
        && !host.bytes().all(|b| b.is_ascii_digit() || b == b'.')
        && host.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && label.as_bytes()[0].is_ascii_alphanumeric()
                && label.as_bytes()[label.len() - 1].is_ascii_alphanumeric()
                && label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

pub fn generate_server(ca: &Ca, id: &str, kind: NodeType, host: String) -> Result<Node> {
    let issued = generate_server_certificate(ca, id, &host)?;
    Ok(Node {
        kind,
        host: Some(host),
        not_after: Some(issued.not_after),
        cert: Some(issued.cert),
        key: Some(issued.key),
        radio: None,
        web_admin_password_hash: None,
        web_certificate: None,
        aie: None,
        listen_all_interfaces: false,
    })
}

/// Issue a new private key and server certificate for node `id`, reached at `host`.
pub fn generate_server_certificate(ca: &Ca, id: &str, host: &str) -> Result<ServerCertificate> {
    issue_server_certificate(ca, id, host, CERT_VALIDITY_DAYS)
}

/// Issue the control node's dashboard certificate, for the same host its clients use.
pub fn generate_web_server(ca: &Ca, id: &str, host: &str) -> Result<ServerCertificate> {
    issue_server_certificate(ca, &format!("{id} web dashboard"), host, WEB_CERT_VALIDITY_DAYS)
}

/// Whether a PEM certificate expires within `seconds` from now.
pub fn expires_within(pem: &str, seconds: u64) -> Result<bool> {
    let temp = TempDir::new()?;
    temp.write("cert.pem", pem)?;
    temp.openssl(&["x509", "-in", "cert.pem", "-noout"])?;
    // `-checkend` exits non-zero both for an expiring certificate and for errors, checked above.
    Ok(temp
        .openssl(&["x509", "-in", "cert.pem", "-noout", "-checkend", &seconds.to_string()])
        .is_err())
}

fn issue_server_certificate(ca: &Ca, common_name: &str, host: &str, days: &str) -> Result<ServerCertificate> {
    let temp = TempDir::new()?;
    temp.write("ca-cert.pem", &ca.cert)?;
    temp.write("ca-key.pem", &ca.key)?;
    let san_type = if host.parse::<IpAddr>().is_ok() { "IP" } else { "DNS" };
    temp.write("server.ext", &format!(
        "basicConstraints=critical,CA:FALSE\nkeyUsage=critical,digitalSignature\nextendedKeyUsage=serverAuth\nsubjectAltName={san_type}:{host}\nsubjectKeyIdentifier=hash\nauthorityKeyIdentifier=keyid,issuer\n"
    ))?;
    temp.openssl(&[
        "genpkey",
        "-algorithm",
        "EC",
        "-pkeyopt",
        "ec_paramgen_curve:P-384",
        "-out",
        "server-key.pem",
    ])?;
    temp.openssl(&[
        "req",
        "-new",
        "-key",
        "server-key.pem",
        "-sha384",
        "-subj",
        &format!("/CN={common_name}"),
        "-out",
        "server.csr",
    ])?;
    temp.openssl(&[
        "x509",
        "-req",
        "-in",
        "server.csr",
        "-CA",
        "ca-cert.pem",
        "-CAkey",
        "ca-key.pem",
        "-set_serial",
        &format!("0x{}", random_secret()?),
        "-days",
        days,
        "-sha384",
        "-extfile",
        "server.ext",
        "-out",
        "server.pem",
    ])?;
    temp.openssl(&["verify", "-purpose", "sslserver", "-CAfile", "ca-cert.pem", "server.pem"])?;
    let expiry = temp.openssl(&["x509", "-in", "server.pem", "-noout", "-enddate"])?;
    Ok(ServerCertificate {
        not_after: expiry
            .strip_prefix("notAfter=")
            .ok_or("OpenSSL returned no certificate expiry")?
            .to_string(),
        cert: temp.read("server.pem")?,
        key: temp.read("server-key.pem")?,
    })
}

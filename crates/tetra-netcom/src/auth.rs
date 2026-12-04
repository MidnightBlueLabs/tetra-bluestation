//! HTTP Basic Auth with salted Argon2 password hashes, shared by the Netcom and
//! Brew endpoints, plus the TLS config loaders.

use std::collections::HashMap;
use std::sync::Arc;

use rustls::pki_types::{
    CertificateDer, PrivateKeyDer,
    pem::{Error as PemError, PemObject},
};
use tungstenite::handshake::server::Request;

/// Map of username → Argon2 PHC hash string, from an authorized clients file.
pub type AuthDb = HashMap<String, String>;

/// Salted Argon2id hash of `password` as a PHC string (`$argon2id$...`).
pub fn hash_password(password: &str) -> String {
    use argon2::{Argon2, password_hash::PasswordHasher};

    Argon2::default()
        .hash_password(password.as_bytes())
        .unwrap_or_else(|e| {
            eprintln!("Failed to hash password: {}", e);
            std::process::exit(1);
        })
        .to_string()
}

/// Check that `phc_hash` is a well-formed Argon2 PHC hash string.
pub fn validate_password_hash(phc_hash: &str) -> Result<(), String> {
    use argon2::PasswordHash;

    match PasswordHash::new(phc_hash) {
        Ok(h) if h.algorithm.as_str().starts_with("argon2") => Ok(()),
        _ => Err("invalid Argon2 PHC hash".to_string()),
    }
}

/// Check `password` against an Argon2 PHC hash string.
pub fn verify_password(password: &str, phc_hash: &str) -> bool {
    use argon2::{Argon2, PasswordHash, PasswordVerifier};

    PasswordHash::new(phc_hash).is_ok_and(|hash| Argon2::default().verify_password(password.as_bytes(), &hash).is_ok())
}

/// Check the `Authorization` header of a WebSocket upgrade request.
///
/// Without an auth DB, only requests that carry no credentials are accepted:
/// credentials the server cannot verify are rejected rather than ignored.
/// With an auth DB, the request must carry Basic credentials matching an entry.
pub fn check_basic_auth(req: &Request, auth_db: Option<&AuthDb>) -> bool {
    match auth_db {
        Some(db) => basic_auth_username(req, db).is_some(),
        None => req.headers().get("Authorization").is_none(),
    }
}

/// The username of the request's `Authorization: Basic` credentials, if they match an entry of `auth_db`.
pub fn basic_auth_username(req: &Request, auth_db: &AuthDb) -> Option<String> {
    use base64::Engine;

    let header = req.headers().get("Authorization")?.to_str().ok()?;
    let encoded = header.strip_prefix("Basic ")?;
    let decoded = base64::engine::general_purpose::STANDARD.decode(encoded).ok()?;
    let credentials = String::from_utf8(decoded).ok()?;
    let (username, password) = credentials.split_once(':')?;
    let phc_hash = auth_db.get(username)?;
    verify_password(password, phc_hash).then(|| username.to_string())
}

/// Check the `cert` / `key` pair from a service's config file: either both or neither.
pub fn validate_tls_paths(cert: Option<&str>, key: Option<&str>) -> Result<(), String> {
    if cert.is_some() != key.is_some() {
        return Err("both 'cert' and 'key' must be set to enable TLS".to_string());
    }
    Ok(())
}

/// Load one or more CA certificates from a PEM file for client TLS validation.
pub fn load_ca_certificates(path: &str) -> Result<Vec<CertificateDer<'static>>, String> {
    let file = std::fs::File::open(path).map_err(|e| format!("Failed to open CA certificate file '{path}': {e}"))?;
    let certs: Vec<_> = CertificateDer::pem_reader_iter(file)
        .collect::<Result<_, _>>()
        .map_err(|e| format!("Failed to parse CA certificate PEM '{path}': {e}"))?;
    if certs.is_empty() {
        return Err(format!("No PEM CA certificates found in '{path}'"));
    }
    Ok(certs)
}

/// Build the server TLS config from the `cert` / `key` paths in a service's config file.
/// Returns `None` when neither is set (plain TCP). Expects a pair already checked by [`validate_tls_paths`].
pub fn load_server_tls(cert: Option<&str>, key: Option<&str>) -> Option<Arc<rustls::ServerConfig>> {
    match (cert, key) {
        (Some(cert), Some(key)) => Some(build_tls_config(cert, key)),
        _ => None,
    }
}

pub fn build_tls_config(cert_path: &str, key_path: &str) -> Arc<rustls::ServerConfig> {
    let cert_file = std::fs::File::open(cert_path).unwrap_or_else(|e| {
        eprintln!("Failed to open cert file '{}': {}", cert_path, e);
        std::process::exit(1);
    });
    let key_file = std::fs::File::open(key_path).unwrap_or_else(|e| {
        eprintln!("Failed to open key file '{}': {}", key_path, e);
        std::process::exit(1);
    });

    let certs: Vec<_> = CertificateDer::pem_reader_iter(cert_file)
        .collect::<Result<_, _>>()
        .unwrap_or_else(|e| {
            eprintln!("Failed to parse cert PEM '{}': {}", cert_path, e);
            std::process::exit(1);
        });

    let key = PrivateKeyDer::from_pem_reader(key_file).unwrap_or_else(|e| {
        match e {
            PemError::NoItemsFound => {
                eprintln!("No private key found in '{}'", key_path);
            }
            _ => {
                eprintln!("Failed to parse key PEM '{}': {}", key_path, e);
            }
        }
        std::process::exit(1);
    });

    let config = rustls::ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .unwrap_or_else(|e| {
            eprintln!("Invalid TLS configuration: {}", e);
            std::process::exit(1);
        });

    Arc::new(config)
}

//! The authorized clients file shared by every server: which nodes may connect inbound,
//! with their HTTP Basic Auth credentials, node type and authorizations.
//!
//! ```toml
//! [[client]]
//! username = "bs01"
//! password_hash = "$argon2id$..."
//! label = "Site A"              # optional, default: the username
//! node_type = "BaseStation"
//! authorizations = ["MsAuthQuery"]
//! ```
//!
//! The authorization names depend on the server; each passes its own type as `A`.

use std::collections::HashSet;

use crate::protocols::netcom::node::NodeType;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer};

use crate::auth::{AuthDb, validate_password_hash};

/// One node allowed to connect.
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields, bound(deserialize = "A: Deserialize<'de>"))]
pub struct ClientEntry<A> {
    /// HTTP Basic Auth username; also the node's stable key.
    #[serde(deserialize_with = "deserialize_username")]
    pub username: String,
    /// Argon2 PHC hash of the node's password.
    pub password_hash: String,
    /// Display name. Default: the username.
    #[serde(default)]
    pub label: Option<String>,
    /// What the node is.
    pub node_type: NodeType,
    /// What this server allows the node to do.
    pub authorizations: Vec<A>,
}

impl<A> ClientEntry<A> {
    pub fn label(&self) -> &str {
        self.label.as_deref().unwrap_or(&self.username)
    }
}

impl<A: std::fmt::Debug> std::fmt::Debug for ClientEntry<A> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClientEntry")
            .field("username", &self.username)
            .field("label", &self.label)
            .field("node_type", &self.node_type)
            .field("authorizations", &self.authorizations)
            .finish_non_exhaustive()
    }
}

/// Contents of an authorized clients file.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, bound(deserialize = "A: Deserialize<'de>"))]
pub struct AuthorizedClients<A> {
    #[serde(default = "Vec::new", rename = "client")]
    pub clients: Vec<ClientEntry<A>>,
}

impl<A> Default for AuthorizedClients<A> {
    fn default() -> Self {
        Self { clients: Vec::new() }
    }
}

/// Base stations historically used numeric usernames; accept them as typed.
fn deserialize_username<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Username {
        Number(u64),
        Text(String),
    }
    Ok(match Username::deserialize(d)? {
        Username::Number(n) => n.to_string(),
        Username::Text(s) => s,
    })
}

impl<A: DeserializeOwned> AuthorizedClients<A> {
    pub fn load(path: &str) -> Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("cannot read '{path}': {e}"))?;
        Self::parse(&text).map_err(|e| format!("cannot parse '{path}': {e}"))
    }

    /// Parse and check usernames (non-empty, without ':', unique) and password hashes.
    pub fn parse(text: &str) -> Result<Self, String> {
        let file: Self = toml::from_str(text).map_err(|e| e.to_string())?;
        let mut seen = HashSet::new();
        for c in &file.clients {
            if c.username.is_empty() || c.username.contains(':') {
                return Err(format!("client username '{}' must be non-empty without ':'", c.username));
            }
            if !seen.insert(c.username.as_str()) {
                return Err(format!("duplicate client username '{}'", c.username));
            }
            validate_password_hash(&c.password_hash).map_err(|e| format!("client '{}': password_hash: {e}", c.username))?;
        }
        Ok(file)
    }
}

impl<A> AuthorizedClients<A> {
    /// Basic Auth credentials (username → Argon2 PHC hash).
    pub fn credentials(&self) -> AuthDb {
        self.clients.iter().map(|c| (c.username.clone(), c.password_hash.clone())).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocols::netcom::NetcomAuthorization;

    const HASH: &str = "$argon2id$v=19$m=19456,t=2,p=1$uCljnK/fHC0nxmUdE5eLjg$kC/fDCGWxrXthoCLRdqHNZShIw1uIbKAUaxfYKmeYcY";

    fn parse(text: &str) -> Result<AuthorizedClients<NetcomAuthorization>, String> {
        AuthorizedClients::parse(text)
    }

    fn entry(name: &str, extra: &str) -> String {
        format!("[[client]]\nusername = \"{name}\"\npassword_hash = \"{HASH}\"\nnode_type = \"BaseStation\"\n{extra}\n")
    }

    #[test]
    fn test_entries() {
        let file = parse(&format!(
            "[[client]]\nusername = 1000001\npassword_hash = \"{HASH}\"\nlabel = \"Site A\"\nnode_type = \"BaseStation\"\n\
             authorizations = [\"MsAuthQuery\"]\n{}",
            entry("ss01", "authorizations = []")
        ))
        .unwrap();
        assert_eq!(file.clients[0].username, "1000001");
        assert_eq!(file.clients[0].label(), "Site A");
        assert_eq!(file.clients[0].authorizations, [NetcomAuthorization::MsAuthQuery]);
        assert_eq!(file.clients[1].label(), "ss01");
        assert_eq!(file.credentials().len(), 2);
        assert!(parse("").unwrap().clients.is_empty());
    }

    #[test]
    fn test_invalid_entries_are_rejected() {
        let ok = "authorizations = []";
        assert!(parse(&(entry("a", ok) + &entry("a", ok))).is_err(), "duplicate");
        assert!(parse(&entry("a:b", ok)).is_err(), "colon");
        assert!(parse(&entry("", ok)).is_err(), "empty");
        assert!(parse(&entry("a", "")).is_err(), "authorizations are required");
        assert!(parse(&entry("a", "authorizations = [\"Nope\"]")).is_err());
        assert!(parse(&entry("a", "authorizations = []\nissis = \"all\"")).is_err(), "unknown field");
        assert!(
            parse(&format!(
                "[[client]]\nusername = \"a\"\npassword_hash = \"{HASH}\"\nauthorizations = []"
            ))
            .is_err()
        );
        assert!(parse("[[client]]\nusername = \"a\"\npassword_hash = \"x\"\nnode_type = \"BaseStation\"\nauthorizations = []").is_err());
    }
}

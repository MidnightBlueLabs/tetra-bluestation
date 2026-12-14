use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use tetra_netcom::hash_password;

use crate::certificates::{
    generate_ca, generate_server, generate_server_certificate, generate_web_server, private_dir, private_file, random_secret, valid_host,
};
use crate::{Result, ask, ask_yes_no, ask_yes_no_default, read_reply};

#[derive(Deserialize, Serialize)]
pub struct Ca {
    pub cert: String,
    pub key: String,
}

/// A CA-signed server certificate and its private key, e.g. for the control node's HTTPS dashboard.
#[derive(Deserialize, Serialize)]
pub struct ServerCertificate {
    pub not_after: String,
    pub cert: String,
    pub key: String,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, clap::ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum NodeType {
    #[value(name = "bs")]
    BaseStation,
    SubscriberService,
    NetworkCore,
    Control,
}

impl NodeType {
    pub const ALL: [NodeType; 4] = [
        NodeType::BaseStation,
        NodeType::SubscriberService,
        NodeType::NetworkCore,
        NodeType::Control,
    ];

    /// The name services use for this type, e.g. in an authorized clients file.
    pub fn service_name(self) -> &'static str {
        match self {
            NodeType::BaseStation => "BaseStation",
            NodeType::SubscriberService => "SubscriberService",
            NodeType::NetworkCore => "NetworkCore",
            NodeType::Control => "Control",
        }
    }

    /// The executable that runs a node of this type.
    pub fn binary(self) -> &'static str {
        match self {
            NodeType::BaseStation => "bluestation-bs",
            NodeType::SubscriberService => "bluestation-subscriber-service",
            NodeType::NetworkCore => "bluestation-network-core",
            NodeType::Control => "bluestation-control-service",
        }
    }

    /// The prefix of the IDs of this type's nodes, followed by two digits, e.g. `nc01`.
    fn id_prefix(self) -> &'static str {
        match self {
            NodeType::BaseStation => "bs",
            NodeType::SubscriberService => "ss",
            NodeType::NetworkCore => "nc",
            NodeType::Control => "ctl",
        }
    }

    /// The ID of this type's node number `number`.
    fn id(self, number: u8) -> String {
        format!("{}{number:02}", self.id_prefix())
    }

    /// The type of the node with an ID as assigned by the helper.
    pub fn of_id(id: &str) -> Option<NodeType> {
        NodeType::ALL.into_iter().find(|kind| {
            id.strip_prefix(kind.id_prefix())
                .is_some_and(|number| number.len() == 2 && number.bytes().all(|b| b.is_ascii_digit()))
        })
    }

    /// Whether a node of this type connects to a server of type `server`.
    pub fn connects_to(self, server: NodeType) -> bool {
        match self {
            NodeType::BaseStation => server != NodeType::BaseStation,
            NodeType::SubscriberService | NodeType::NetworkCore => server == NodeType::Control,
            NodeType::Control => false,
        }
    }

    /// Authorizations a server of this type can grant its clients.
    pub fn grantable_authorizations(self) -> &'static [&'static str] {
        match self {
            NodeType::SubscriberService => &[
                "MsAuthQuery",
                "SubscriberProvisioningQuery",
                "SubscriberProvisioningManage",
                "CckQuery",
                "Telemetry",
                "ControlSendSds",
                "ControlLst",
            ],
            NodeType::NetworkCore => &["GroupCall", "IndividualCall", "Sds"],
            NodeType::BaseStation | NodeType::Control => &[],
        }
    }

    /// What a server of this type grants a new client: only what the client's role needs.
    fn default_authorizations(self, client: NodeType) -> Vec<String> {
        let names: &[&str] = match (self, client) {
            (NodeType::SubscriberService, NodeType::BaseStation) => &["MsAuthQuery", "SubscriberProvisioningQuery", "CckQuery"],
            (NodeType::NetworkCore, NodeType::BaseStation) => &["GroupCall", "IndividualCall", "Sds"],
            _ => &[],
        };
        names.iter().map(|name| name.to_string()).collect()
    }
}

#[derive(Deserialize, Serialize)]
pub struct Node {
    #[serde(rename = "type")]
    pub kind: NodeType,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub not_after: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cert: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub radio: Option<crate::radio::RadioSettings>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web_admin_password_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web_certificate: Option<ServerCertificate>,
    /// Base stations: the operator's approval of air interface encryption
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aie: Option<crate::aie::AieConsent>,
    /// Servers: listen on all interfaces, as some base stations run on other devices, instead of loopback only
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub listen_all_interfaces: bool,
}

/// Credentials of one client node at one server node.
#[derive(Deserialize, Serialize)]
pub(crate) struct Link {
    pub from: String,
    pub to: String,
    pub username: String,
    pub password: String,
    /// Argon2 hash of `password` for the server, stored so regenerated files stay identical.
    pub password_hash: String,
    /// What the server allows the client to do, in the server's authorization names.
    pub authorizations: Vec<String>,
}

#[derive(Deserialize, Serialize)]
pub(crate) struct TetraPack {
    pub username: String,
    pub password: String,
}

#[derive(Deserialize, Serialize)]
pub(crate) struct Secrets {
    version: u32,
    #[serde(default)]
    pub ca: Option<Ca>,
    pub nodes: BTreeMap<String, Node>,
    pub links: Vec<Link>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network: Option<crate::network::NetworkSettings>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subscriber_service: Option<crate::bootstrap::SubscriberServiceSettings>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tetrapack: Option<TetraPack>,
    /// The operator's approval of air interface encryption for all base stations, also those added later
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aie: Option<crate::aie::AieConsent>,
}

impl Secrets {
    fn open(directory: &Path) -> Result<fs::File> {
        let path = directory.join("secrets.toml");
        fs::File::open(&path).map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                format!("{} not found; run 'infra_helper init' first", path.display()).into()
            } else {
                format!("Cannot open {}: {e}", path.display()).into()
            }
        })
    }

    /// Check for an initialized store before locking, then reload under the lock
    /// so another writer's changes cannot be lost between the check and acquisition.
    pub(crate) fn load_for_update(directory: &Path) -> Result<(Lock, Self)> {
        Self::open(directory)?;
        let lock = Lock::acquire(directory)?;
        Ok((lock, Self::load(directory)?))
    }

    pub(crate) fn load(directory: &Path) -> Result<Self> {
        let mut contents = String::new();
        Self::open(directory)?.read_to_string(&mut contents)?;
        // Avoid displaying a parser error that might contain secret field values.
        let secrets: Self = toml::from_str(&contents).map_err(|_| "Invalid secrets.toml schema")?;
        if secrets.version != 1 {
            return Err("Unsupported secrets.toml version".into());
        }
        Ok(secrets)
    }

    pub(crate) fn save(&self, directory: &Path) -> Result<()> {
        // Finish an atomic update before a signal handler can release the writer lock.
        let _owned_lock = OWNED_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let path = directory.join("secrets.toml");
        let temporary = directory.join(format!(".secrets-{}.tmp", uuid::Uuid::new_v4()));
        let result = (|| -> Result<()> {
            let mut file = private_file(&temporary)?;
            file.write_all(toml::to_string_pretty(self)?.as_bytes())?;
            file.sync_all()?;
            fs::rename(&temporary, &path)?;
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(&temporary);
        }
        result
    }
}

/// Serialize writers so two interactive sessions cannot overwrite each other's keys.
pub(crate) struct Lock;

// Registration, removal, and writes share this mutex so signals cannot leave a
// newly acquired lock behind or release it while the main thread is still saving.
pub(crate) static OWNED_LOCK: Mutex<Option<PathBuf>> = Mutex::new(None);

pub fn install_exit_handler() -> Result<()> {
    ctrlc::set_handler(|| {
        let mut owned = OWNED_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        remove_owned_lock(&mut owned);
        // Keep the mutex until exit: the main thread must not start another write.
        // ctrlc runs this callback on a dedicated thread, not in a POSIX signal handler.
        crate::logo_anim::exit_after_restore();
    })?;
    Ok(())
}

fn remove_owned_lock(owned: &mut Option<PathBuf>) {
    if let Some(path) = owned.take() {
        if let Err(error) = fs::remove_file(&path) {
            eprintln!("[!] Could not remove {}: {error}", path.display());
        }
    }
}

impl Lock {
    pub(crate) fn acquire(directory: &Path) -> Result<Self> {
        let mut owned = OWNED_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let path = directory.join(".infra-helper.lock");
        private_file(&path).map_err(|e| {
            format!(
                "Cannot acquire {}: {e}. If a previous helper crashed, remove its stale lock.",
                path.display()
            )
        })?;
        *owned = Some(path);
        Ok(Self)
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        remove_owned_lock(&mut OWNED_LOCK.lock().unwrap_or_else(|e| e.into_inner()));
    }
}

pub fn init(directory: &Path) -> Result<()> {
    private_dir(directory)?;
    let _lock = Lock::acquire(directory)?;
    let mut secrets = if directory.join("secrets.toml").try_exists()? {
        Secrets::load(directory)?
    } else {
        Secrets {
            version: 1,
            ca: None,
            nodes: BTreeMap::new(),
            links: Vec::new(),
            network: None,
            subscriber_service: None,
            tetrapack: None,
            aie: None,
        }
    };
    if secrets.ca.is_some() {
        return Err(format!(
            "{} already contains a CA; refusing to replace it.",
            directory.join("secrets.toml").display()
        )
        .into());
    }
    crate::logo_anim::play()?;
    println!("    Generating your Certificate Authority..");
    secrets.ca = Some(generate_ca()?);

    for (kind, extra) in [
        (NodeType::SubscriberService, ""),
        (NodeType::NetworkCore, " Select NO if you want to use TetraPack."),
        (NodeType::Control, ""),
    ] {
        if let Some((existing, _)) = secrets.nodes.iter().find(|(_, node)| node.kind == kind) {
            println!("[i] {existing} already exists, skipping.");
            continue;
        }
        if ask_yes_no(&format!("Do you want a {} node?{extra}", service_label(kind)))? {
            add_service(&mut secrets, kind)?;
        } else if kind == NodeType::NetworkCore && ask_yes_no("Do you want to use TetraPack instead?")? {
            let username = ask("TetraPack username:", "")?;
            if username.is_empty() || username.contains(':') || username.chars().any(char::is_whitespace) {
                return Err("TetraPack username must be non-empty and contain no colons or whitespace".into());
            }
            let password = ask("TetraPack password:", "")?;
            if password.is_empty() {
                return Err("TetraPack password must be non-empty".into());
            }
            secrets.tetrapack = Some(TetraPack { username, password });
        }
    }
    create_missing_links(&mut secrets)?;
    secrets.save(directory)?;
    println!("[+] Updated {}", directory.join("secrets.toml").display());
    println!("[i] Next, set MCC/MNC and the frequency plan with 'infra_helper network'.");
    Ok(())
}

pub(crate) fn service_label(kind: NodeType) -> &'static str {
    match kind {
        NodeType::BaseStation => "base station",
        NodeType::SubscriberService => "subscriber_service",
        NodeType::NetworkCore => "network_core",
        NodeType::Control => "control",
    }
}

/// Add one node of type `kind`, with credentials for every link it takes part in.
pub fn add(directory: &Path, kind: NodeType) -> Result<()> {
    let (_lock, mut secrets) = Secrets::load_for_update(directory)?;
    if secrets.ca.is_none() {
        return Err("secrets.toml has no CA; run 'infra_helper init' first".into());
    }
    let network = secrets.network.ok_or(crate::network::MISSING)?;
    if kind == NodeType::BaseStation {
        add_bs(&mut secrets, &network)?;
    } else {
        if let Some((existing, _)) = secrets.nodes.iter().find(|(_, node)| node.kind == kind) {
            return Err(format!("{existing} is already a {}; at most one is supported.", service_label(kind)).into());
        }
        if kind == NodeType::NetworkCore && secrets.tetrapack.is_some() {
            if !ask_yes_no("This network uses TetraPack. Replace TetraPack with your own network core?")? {
                println!("[i] Kept TetraPack; no network core added.");
                return Ok(());
            }
            secrets.tetrapack = None;
        }
        add_service(&mut secrets, kind)?;
    }
    create_missing_links(&mut secrets)?;
    secrets.save(directory)?;
    println!("[+] Updated {}", directory.join("secrets.toml").display());
    println!("[i] Run 'infra_helper generate-configs' to create its configs and update the affected nodes.");
    Ok(())
}

/// Prompt for one subscriber service, network core or control node and add it to `secrets`.
fn add_service(secrets: &mut Secrets, kind: NodeType) -> Result<()> {
    assert!(kind != NodeType::BaseStation, "base stations are added by add_bs");
    let id = &kind.id(1);
    if secrets.nodes.contains_key(id) {
        return Err(format!("Node ID {id} is already in use; refusing to replace it.").into());
    }
    let default = format!("{id}.localhost");
    let all_bs_local = ask_yes_no(&format!("Will all base stations run on the same device as {id}?"))?;
    let host = loop {
        let host = ask(&format!("Hostname or IP address clients use to reach {id} [{default}]:"), &default)?;
        if valid_host(&host) {
            break host;
        }
        println!("[i] Invalid hostname: {host}");
    };
    let ca = secrets.ca.as_ref().ok_or("secrets.toml has no CA; run 'infra_helper init' first")?;
    println!("    Generating privkey and signing with CA for {id}..");
    let mut node = generate_server(ca, id, kind, host)?;
    if !all_bs_local {
        node.listen_all_interfaces = true;
        let bind = crate::configs::listen_host(node.host.as_deref().unwrap(), true);
        println!(
            "[!] {id} is configured to listen on {bind}: the service is reachable from any network device. \
             Restrict access with a firewall or VPN where possible."
        );
    }
    if kind == NodeType::SubscriberService {
        secrets.subscriber_service = Some(crate::bootstrap::prompt(&crate::aie::approved_algs(secrets))?);
    }
    if kind == NodeType::Control {
        let password = read_reply("Password for web user admin (leave empty to disable web access):")?;
        if !password.is_empty() {
            node.web_admin_password_hash = Some(hash_password(&password));
            println!("    Generating privkey and signing with CA for the {id} web dashboard..");
            node.web_certificate = Some(generate_web_server(ca, id, node.host.as_deref().unwrap())?);
        }
    }
    secrets.nodes.insert(id.to_string(), node);
    Ok(())
}

fn add_bs(secrets: &mut Secrets, network: &crate::network::NetworkSettings) -> Result<()> {
    if secrets.nodes.values().filter(|node| node.kind == NodeType::BaseStation).count() >= 99 {
        return Err("At most 99 base stations are supported.".into());
    }
    // Fill available IDs without replacing existing nodes.
    let id = (1..=99)
        .map(|i| NodeType::BaseStation.id(i))
        .find(|id| !secrets.nodes.contains_key(id))
        .ok_or("No free base station IDs remain.")?;
    println!("    Generating node {id}..");
    let radio = crate::radio::prompt(network)?;
    let aie = crate::aie::report_for_new(secrets, &id);
    secrets.nodes.insert(
        id,
        Node {
            kind: NodeType::BaseStation,
            host: None,
            not_after: None,
            cert: None,
            key: None,
            radio: Some(radio),
            web_admin_password_hash: None,
            web_certificate: None,
            aie,
            listen_all_interfaces: false,
        },
    );
    Ok(())
}

/// Remove a node, its keys and all its links after confirmation, and delete its config folder.
pub fn remove(directory: &Path, id: &str) -> Result<()> {
    let (_lock, mut secrets) = Secrets::load_for_update(directory)?;
    let kind = secrets
        .nodes
        .get(id)
        .ok_or_else(|| format!("No node {id} in secrets.toml; see 'infra_helper show'"))?
        .kind;
    let links = secrets.links.iter().filter(|link| link.from == id || link.to == id).count();
    let folder = directory.join(id);
    let folder_exists = fs::symlink_metadata(&folder).is_ok();
    let mut prompt = format!("Remove {} {id} with its keys and {links} link(s)", service_label(kind));
    if folder_exists {
        prompt.push_str(&format!(", and delete {}", folder.display()));
    }
    if !ask_yes_no_default(&format!("{prompt}?"), false)? {
        println!("[i] Nothing removed.");
        return Ok(());
    }
    secrets.nodes.remove(id);
    secrets.links.retain(|link| link.from != id && link.to != id);
    if kind == NodeType::SubscriberService {
        // These settings belong to the removed service; adding a new one asks for them again.
        secrets.subscriber_service = None;
    }
    secrets.save(directory)?;
    println!("[+] Updated {}", directory.join("secrets.toml").display());
    if folder_exists {
        let metadata = fs::symlink_metadata(&folder)?;
        if metadata.is_dir() {
            fs::remove_dir_all(&folder)?;
        } else {
            // Never follow a link out of the infrastructure directory.
            fs::remove_file(&folder)?;
        }
        println!("[+] Deleted {}", folder.display());
    }
    println!("[i] Run 'infra_helper generate-configs' to update the nodes it was linked with.");
    Ok(())
}

fn create_missing_links(secrets: &mut Secrets) -> Result<()> {
    for (client, client_node) in &secrets.nodes {
        for (server, server_node) in &secrets.nodes {
            let connects = client_node.kind.connects_to(server_node.kind);
            if connects && !secrets.links.iter().any(|link| &link.from == client && &link.to == server) {
                println!("    Generating random credentials for {client} -> {server}..");
                let password = random_secret()?;
                secrets.links.push(Link {
                    from: client.clone(),
                    to: server.clone(),
                    username: client.clone(),
                    password_hash: hash_password(&password),
                    password,
                    authorizations: server_node.kind.default_authorizations(client_node.kind),
                });
            }
        }
    }
    Ok(())
}

/// Change the host clients use to reach server `id`, and issue its certificates for the new host.
pub fn rename(directory: &Path, id: &str, host: Option<String>) -> Result<()> {
    let (_lock, mut secrets) = Secrets::load_for_update(directory)?;
    let ca = secrets.ca.as_ref().ok_or("secrets.toml has no CA; run 'infra_helper init' first")?;
    let node = secrets
        .nodes
        .get_mut(id)
        .ok_or_else(|| format!("No node {id} in secrets.toml; see 'infra_helper show'"))?;
    if node.kind == NodeType::BaseStation {
        return Err(format!("{id} is a base station: it has no host, as no node connects to it").into());
    }
    let current = node.host.clone().ok_or_else(|| format!("Node {id} has no host in secrets.toml"))?;
    let host = match host {
        Some(host) if valid_host(&host) => host,
        Some(host) => return Err(format!("Invalid hostname: {host}").into()),
        None => loop {
            let host = ask(
                &format!("New hostname or IP address clients use to reach {id} [{current}]:"),
                &current,
            )?;
            if valid_host(&host) {
                break host;
            }
            println!("[i] Invalid hostname: {host}");
        },
    };
    if host == current {
        println!("[i] {id} already uses {host}; nothing changed.");
        return Ok(());
    }
    println!("    Generating privkey and signing with CA for {id} at {host}..");
    let issued = generate_server_certificate(ca, id, &host)?;
    if node.web_certificate.is_some() {
        println!("    Generating privkey and signing with CA for the {id} web dashboard..");
        node.web_certificate = Some(generate_web_server(ca, id, &host)?);
    }
    node.host = Some(host.clone());
    node.not_after = Some(issued.not_after);
    node.cert = Some(issued.cert);
    node.key = Some(issued.key);
    let ipv6 = |host: &str| host.parse::<std::net::Ipv6Addr>().is_ok();
    let family_changed = ipv6(&current) != ipv6(&host);
    let mut clients: Vec<_> = secrets
        .links
        .iter()
        .filter(|link| link.to == id)
        .map(|link| link.from.as_str())
        .collect();
    clients.sort_unstable();
    secrets.save(directory)?;
    println!(
        "[+] Updated {}: {id} is now reached at {host}",
        directory.join("secrets.toml").display()
    );
    if family_changed {
        println!(
            "[i] {id} changed between IPv4 and IPv6: generate-configs offers to overwrite its main config to update \
             listen; or edit listen yourself."
        );
    }
    let affected = if clients.is_empty() {
        String::new()
    } else {
        format!(" and the nodes that connect to it ({})", clients.join(", "))
    };
    println!(
        "[i] Run 'infra_helper generate-configs' to write the new certificate to {id}{affected}, then copy and restart them. \
         {host} must resolve from every client."
    );
    Ok(())
}

pub fn show(directory: &Path) -> Result<()> {
    let secrets = Secrets::load(directory)?;
    println!("[i] You now have:");
    if secrets.tetrapack.is_some() {
        println!("Brew backend: TetraPack");
    }
    println!(
        "Certificate Authority: {}",
        if secrets.ca.is_some() { "yes" } else { "no (run init)" }
    );
    println!("{}", crate::network::describe(secrets.network));
    for (kind, label) in [
        (NodeType::BaseStation, "Base stations"),
        (NodeType::SubscriberService, "Subscriber Services"),
        (NodeType::NetworkCore, "Network Core"),
        (NodeType::Control, "Control"),
    ] {
        let nodes: Vec<_> = secrets.nodes.iter().filter(|(_, node)| node.kind == kind).collect();
        if nodes.is_empty() {
            continue;
        }
        println!("{label}:");
        for (id, node) in nodes {
            print!("    {id}");
            if let Some(host) = &node.host {
                print!(
                    "  (host {host}, certificate expires {})",
                    node.not_after.as_deref().unwrap_or("unknown")
                );
            }
            if node.listen_all_interfaces {
                print!("  (listens on all interfaces)");
            }
            if let (Some(radio), Some(network)) = (&node.radio, &secrets.network) {
                match network.frequencies(radio.main_carrier) {
                    Ok((downlink, uplink)) => print!("  (carrier {}: downlink {downlink} Hz, uplink {uplink} Hz)", radio.main_carrier),
                    Err(error) => print!("  (carrier {}: {error})", radio.main_carrier),
                }
            }
            if let Some(web) = &node.web_certificate {
                print!("  (web dashboard certificate expires {})", web.not_after);
            }
            if let Some(consent) = &node.aie {
                print!("{}", crate::aie::describe(consent, id, secrets.network));
            }
            println!();
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panic_unwinding_removes_owned_lock() {
        let directory = std::env::temp_dir().join(format!("infra-helper-panic-{}", uuid::Uuid::new_v4()));
        private_dir(&directory).unwrap();
        let result = std::panic::catch_unwind(|| {
            let _lock = Lock::acquire(&directory).unwrap();
            panic!("simulate an unexpected failure");
        });
        assert!(result.is_err());
        assert!(!directory.join(".infra-helper.lock").exists());
        fs::remove_dir(directory).unwrap();
    }
}

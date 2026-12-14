//! Run nodes as systemd services: `infra_helper systemd <action>`.
//!
//! `install` adapts the unit template of the node's type, from `contrib/systemd/` of a source checkout
//! or a release package, to a node folder, and installs it as `bluestation-<id>`. It needs only the
//! node folder, not secrets.toml, so it also runs on a host the folders were copied to. The other
//! actions manage the units installed on this host, in the order nodes depend on each other.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use crate::certificates::private_file;
use crate::configs::service;
use crate::infra::NodeType;
use crate::{Result, ask, ask_yes_no, ask_yes_no_default};

const UNIT_DIRECTORY: &str = "/etc/systemd/system";

/// The templates' folder, relative to a source checkout or an unpacked release.
const TEMPLATES: &str = "contrib/systemd";

/// Start order: control first, then the servers that connect to it, then the base stations, which
/// connect to all of them. Stop in reverse.
const STAGES: [&[NodeType]; 3] = [
    &[NodeType::Control],
    &[NodeType::NetworkCore, NodeType::SubscriberService],
    &[NodeType::BaseStation],
];

/// Time for the nodes of one stage to come up before starting those that connect to them.
const STAGE_DELAY: Duration = Duration::from_secs(1);

/// The file name of a node type's unit template.
fn template(kind: NodeType) -> &'static str {
    match kind {
        NodeType::BaseStation => "bluestation-bs.service",
        NodeType::SubscriberService => "bluestation-subscriber-service.service",
        NodeType::NetworkCore => "bluestation-network-core.service",
        NodeType::Control => "bluestation-control.service",
    }
}

/// `--templates`, else `./contrib/systemd`, else `contrib/systemd` beside the (symlink-resolved) helper.
fn template_dir(templates: Option<PathBuf>) -> Result<PathBuf> {
    if let Some(dir) = templates {
        return Ok(dir);
    }
    let beside_helper = std::env::current_exe()
        .ok()
        .and_then(|exe| fs::canonicalize(exe).ok())
        .and_then(|exe| exe.parent().map(|dir| dir.join(TEMPLATES)));
    std::iter::once(PathBuf::from(TEMPLATES))
        .chain(beside_helper)
        .find(|dir| dir.is_dir())
        .ok_or_else(|| {
            format!("No {TEMPLATES} folder here or beside infra_helper; pass --templates with the folder of the unit templates").into()
        })
}

/// One unit per node, so several base stations can run on one host.
fn unit_name(id: &str) -> String {
    format!("bluestation-{id}")
}

fn unit_path(id: &str) -> PathBuf {
    Path::new(UNIT_DIRECTORY).join(format!("{}.service", unit_name(id)))
}

fn node_type(id: &str) -> Result<NodeType> {
    NodeType::of_id(id).ok_or_else(|| format!("Invalid node ID: {id}; see 'infra_helper show'").into())
}

fn require_systemd() -> Result<()> {
    if !Path::new("/run/systemd/system").is_dir() {
        return Err("systemd is not running on this host".into());
    }
    Ok(())
}

pub fn install(directory: &Path, id: &str, templates: Option<PathBuf>) -> Result<()> {
    let kind = node_type(id)?;
    let node_dir = std::path::absolute(directory.join(id))?;
    // The folder is private to the service user, so check that this user can read it.
    if let Err(e) = fs::read_dir(&node_dir) {
        return Err(match e.kind() {
            std::io::ErrorKind::NotFound => format!(
                "{} not found: run 'infra_helper generate-configs', or point -d at the directory the node folders were copied to",
                node_dir.display()
            ),
            std::io::ErrorKind::PermissionDenied => {
                format!("Cannot read {}: permission denied; run this command with sudo", node_dir.display())
            }
            _ => format!("Cannot read {}: {e}", node_dir.display()),
        }
        .into());
    }
    let config = node_dir.join(service(kind).1);
    if !config.is_file() {
        return Err(format!("{} not found: run 'infra_helper generate-configs'", config.display()).into());
    }
    require_systemd()?;
    let template_path = std::path::absolute(template_dir(templates)?.join(template(kind)))?;
    let template = fs::read_to_string(&template_path).map_err(|e| format!("Cannot read template {}: {e}", template_path.display()))?;
    println!("[i] Using template {}", template_path.display());
    let user = node_user(&node_dir)?;
    let binary = ask_binary(kind)?;
    let unit = unit_name(id);
    let contents = render(&template, &template_path, id, &user, &node_dir, &config, &binary)?;

    let path = unit_path(id);
    let write = match fs::read_to_string(&path) {
        Ok(existing) if existing == contents => {
            println!("[i] {} is up to date", path.display());
            false
        }
        Ok(_) => {
            if !ask_yes_no_default(&format!("{} exists and differs. Overwrite it?", path.display()), false)? {
                println!("[i] Kept {} unchanged.", path.display());
                return Ok(());
            }
            if systemctl_query("is-active", &unit) {
                println!("    Stopping {unit}..");
                systemctl(&["stop", &unit])?;
            }
            true
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => true,
        Err(e) => return Err(format!("Cannot read {}: {e}", path.display()).into()),
    };
    if write {
        write_unit(&path, &contents)?;
        println!("[+] Wrote {}", path.display());
        systemctl(&["daemon-reload"])?;
    }

    let enabled = systemctl_query("is-enabled", &unit);
    if ask_yes_no(&format!("Start {unit} at boot?"))? {
        if !enabled {
            systemctl(&["enable", &unit])?;
        }
        println!("[i] {unit} starts at boot.");
    } else if enabled {
        systemctl(&["disable", &unit])?;
        println!("[i] {unit} no longer starts at boot.");
    }

    if systemctl_query("is-active", &unit) {
        println!("[i] {unit} is already running.");
    } else if ask_yes_no(&format!("Start {unit} now?"))? {
        systemctl(&["start", &unit])?;
        println!("[+] Started {unit}.");
    }
    println!("[i] Follow its output with: infra_helper systemd show {id}");
    Ok(())
}

/// Stop, disable and remove a node's unit; its node folder is kept.
pub fn uninstall(id: &str) -> Result<()> {
    node_type(id)?;
    require_systemd()?;
    let unit = unit_name(id);
    let path = unit_path(id);
    if !path.exists() {
        return Err(format!("{} not found: {unit} is not installed", path.display()).into());
    }
    if !ask_yes_no_default(&format!("Stop {unit} and remove {}?", path.display()), false)? {
        println!("[i] Nothing removed.");
        return Ok(());
    }
    if systemctl_query("is-active", &unit) {
        println!("    Stopping {unit}..");
        systemctl(&["stop", &unit])?;
    }
    if systemctl_query("is-enabled", &unit) {
        systemctl(&["disable", &unit])?;
    }
    privileged("rm", &["--", unit_text(&path)?])?;
    systemctl(&["daemon-reload"])?;
    println!("[+] Removed {}; the node folder is kept.", path.display());
    Ok(())
}

/// A control action on the installed units: `start`, `restart` or `stop`.
#[derive(Clone, Copy)]
pub enum Control {
    Start,
    Restart,
    Stop,
}

/// Apply `action` to the unit of `id`, or by default: start all installed units, or restart or
/// stop all running ones, stage by stage.
pub fn control(action: Control, id: Option<&str>) -> Result<()> {
    require_systemd()?;
    let installed = installed()?;
    let (verb, done) = match action {
        Control::Start => ("start", "Started"),
        Control::Restart => ("restart", "Restarted"),
        Control::Stop => ("stop", "Stopped"),
    };
    let ids = match id {
        Some(id) => {
            node_type(id)?;
            if !installed.iter().any(|installed| installed == id) {
                return Err(format!("{} is not installed; run 'infra_helper systemd install {id}'", unit_name(id)).into());
            }
            vec![id.to_string()]
        }
        None => {
            let ids: Vec<String> = match action {
                Control::Start => installed,
                Control::Restart | Control::Stop => installed
                    .into_iter()
                    .filter(|id| systemctl_query("is-active", &unit_name(id)))
                    .collect(),
            };
            if ids.is_empty() {
                let which = if matches!(action, Control::Start) { "installed" } else { "running" };
                println!("[i] No BlueStation services {which} on this host.");
                return Ok(());
            }
            ids
        }
    };
    let mut stages = stages(&ids);
    if matches!(action, Control::Stop) {
        // systemctl stop waits until the services stopped, so no delay is needed.
        stages.reverse();
    }
    for (i, stage) in stages.iter().enumerate() {
        if i > 0 && !matches!(action, Control::Stop) {
            std::thread::sleep(STAGE_DELAY);
        }
        let units: Vec<String> = stage.iter().map(|id| unit_name(id)).collect();
        let mut args = vec![verb];
        args.extend(units.iter().map(String::as_str));
        systemctl(&args)?;
        println!("[+] {done} {}", units.join(", "));
    }
    if !matches!(action, Control::Stop) {
        let first = &stages[0][0];
        println!("[i] Check them with 'systemctl status bluestation-*'; follow one with: infra_helper systemd show {first}");
    }
    Ok(())
}

/// The node IDs grouped in start order, sorted within a stage; empty stages are left out.
fn stages(ids: &[String]) -> Vec<Vec<&str>> {
    STAGES
        .iter()
        .map(|kinds| {
            let mut stage: Vec<&str> = ids
                .iter()
                .map(String::as_str)
                .filter(|id| NodeType::of_id(id).is_some_and(|kind| kinds.contains(&kind)))
                .collect();
            stage.sort_unstable();
            stage
        })
        .filter(|stage| !stage.is_empty())
        .collect()
}

/// The IDs of the nodes with a unit on this host, as named by `install`.
fn installed() -> Result<Vec<String>> {
    let mut ids = Vec::new();
    for entry in fs::read_dir(UNIT_DIRECTORY).map_err(|e| format!("Cannot read {UNIT_DIRECTORY}: {e}"))? {
        let name = entry?.file_name();
        let id = name
            .to_str()
            .and_then(|name| name.strip_prefix("bluestation-"))
            .and_then(|name| name.strip_suffix(".service"));
        if let Some(id) = id.filter(|id| NodeType::of_id(id).is_some()) {
            ids.push(id.to_string());
        }
    }
    ids.sort_unstable();
    Ok(ids)
}

/// Show the units installed on this host, in start order: their state and configuration.
pub fn list() -> Result<()> {
    require_systemd()?;
    let installed = installed()?;
    if installed.is_empty() {
        println!("[i] No BlueStation services installed on this host; add one with 'infra_helper systemd install <id>'.");
        return Ok(());
    }
    println!("[i] BlueStation services on this host:");
    for id in stages(&installed).concat() {
        let unit = unit_name(id);
        let path = unit_path(id);
        let text = fs::read_to_string(&path).map_err(|e| format!("Cannot read {}: {e}", path.display()))?;
        let properties = systemctl_output(&["show", "-p", "ActiveEnterTimestamp", "-p", "NeedDaemonReload", &unit]);
        let property = |key: &str| unit_setting(&properties, key).unwrap_or_default();
        let state = match systemctl_output(&["is-active", &unit]).as_str() {
            "active" => match property("ActiveEnterTimestamp") {
                "" => "running".to_string(),
                since => format!("running since {since}"),
            },
            "inactive" => "stopped".to_string(),
            other => other.to_string(),
        };
        let boot = match systemctl_output(&["is-enabled", &unit]).as_str() {
            "enabled" => "starts at boot".to_string(),
            "disabled" => "does not start at boot".to_string(),
            other => format!("start at boot: {other}"),
        };
        let kind = NodeType::of_id(id).map_or("", crate::infra::service_label);
        let setting = |key: &str| unit_setting(&text, key).unwrap_or("(not set)");
        println!("    {unit} ({kind}): {state}, {boot}");
        println!("        user      {}", setting("User"));
        println!("        folder    {}", setting("WorkingDirectory"));
        println!("        command   {}", setting("ExecStart"));
        println!("        unit      {}", path.display());
        if property("NeedDaemonReload") == "yes" {
            println!("        [!] The unit file changed since systemd loaded it: run 'sudo systemctl daemon-reload'.");
        }
    }
    println!("[i] Follow the output of one with: infra_helper systemd show <id>");
    Ok(())
}

/// The last value of `key` in a unit file or in `systemctl show` output, as the last one applies.
fn unit_setting<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    text.lines()
        .rev()
        .find_map(|line| line.trim().strip_prefix(key)?.trim_start().strip_prefix('='))
        .map(str::trim)
}

/// Follow a node's service output until Ctrl-C.
pub fn show(id: &str) -> Result<()> {
    node_type(id)?;
    let unit = unit_name(id);
    if !unit_path(id).exists() {
        return Err(format!("{unit} is not installed; run 'infra_helper systemd install {id}'").into());
    }
    let mut journalctl = Command::new("journalctl");
    journalctl.args(["-u", &unit, "--output=cat", "-f"]);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // Replace the helper, so Ctrl-C ends journalctl as with a direct call.
        let error = journalctl.exec();
        Err(format!("Cannot run journalctl: {error}").into())
    }
    #[cfg(not(unix))]
    {
        drop(journalctl);
        Err("systemd needs Linux".into())
    }
}

/// The service runs as the owner of the node folder: it is private to that user.
fn node_user(node_dir: &Path) -> Result<String> {
    let (uid, user) = owner(node_dir)?;
    if uid == 0 {
        println!(
            "[!] {} is owned by root, so the service would run as root. Preferably chown it to a dedicated user first.",
            node_dir.display()
        );
        if !ask_yes_no_default("Run the service as root?", false)? {
            return Err("Nothing installed".into());
        }
    }
    println!("[i] The service runs as {user}, the owner of {}.", node_dir.display());
    Ok(user)
}

#[cfg(unix)]
fn owner(path: &Path) -> Result<(u32, String)> {
    use std::os::unix::fs::MetadataExt;
    let uid = fs::metadata(path)?.uid();
    let mut entry: libc::passwd = unsafe { std::mem::zeroed() };
    let mut buffer = vec![0 as libc::c_char; 16384];
    let mut result = std::ptr::null_mut();
    let status = unsafe { libc::getpwuid_r(uid, &mut entry, buffer.as_mut_ptr(), buffer.len(), &mut result) };
    if status != 0 || result.is_null() {
        // systemd accepts a numeric user ID as well.
        return Ok((uid, uid.to_string()));
    }
    let name = unsafe { std::ffi::CStr::from_ptr(entry.pw_name) };
    Ok((uid, name.to_str().map_err(|_| "User name is not UTF-8")?.to_string()))
}

#[cfg(not(unix))]
fn owner(_path: &Path) -> Result<(u32, String)> {
    Err("systemd needs Linux".into())
}

fn is_root() -> bool {
    #[cfg(unix)]
    return unsafe { libc::geteuid() } == 0;
    #[cfg(not(unix))]
    return false;
}

fn is_executable(path: &Path) -> bool {
    let Ok(metadata) = fs::metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    metadata.is_file()
}

/// Prefer the `PATH`, where the documented install puts stable symlinks, then the helper's own folder.
fn find_binary(name: &str) -> Option<PathBuf> {
    let on_path = std::env::var_os("PATH")
        .into_iter()
        .flat_map(|path| std::env::split_paths(&path).collect::<Vec<_>>())
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(name));
    let beside_helper = std::env::current_exe().ok().and_then(|exe| exe.parent().map(|dir| dir.join(name)));
    on_path.chain(beside_helper).find(|path| is_executable(path))
}

fn ask_binary(kind: NodeType) -> Result<PathBuf> {
    let name = kind.binary();
    let default = find_binary(name).map(|path| path.display().to_string()).unwrap_or_default();
    loop {
        let prompt = if default.is_empty() {
            format!("Path of {name} (not found on PATH or beside infra_helper):")
        } else {
            format!("Path of {name} [{default}]:")
        };
        let reply = ask(&prompt, &default)?;
        if reply.is_empty() {
            return Err(format!("{name} not found; install it first").into());
        }
        let path = std::path::absolute(&reply)?;
        if is_executable(&path) {
            return Ok(path);
        }
        println!("[i] {} is not an executable file.", path.display());
    }
}

fn unit_text(path: &Path) -> Result<&str> {
    let text = path.to_str().ok_or_else(|| format!("{} is not UTF-8", path.display()))?;
    if text.chars().any(char::is_control) {
        return Err(format!("{} contains control characters", path.display()).into());
    }
    Ok(text)
}

/// Escape systemd specifiers, which are expanded in every setting.
fn escape_specifiers(value: &str) -> String {
    value.replace('%', "%%")
}

/// One `ExecStart=` argument, quoted when needed and with specifiers and variables escaped.
fn exec_argument(value: &str) -> String {
    let escaped = escape_specifiers(value).replace('$', "$$");
    if escaped.chars().any(|c| c.is_whitespace() || matches!(c, '"' | '\'' | '\\')) {
        format!("\"{}\"", escaped.replace('\\', "\\\\").replace('"', "\\\""))
    } else {
        escaped
    }
}

/// Adapt a unit template to a node: its folder, config, binary and user.
fn render(template: &str, template_path: &Path, id: &str, user: &str, node_dir: &Path, config: &Path, binary: &Path) -> Result<String> {
    let unit = unit_name(id);
    let template_name = template_path.display();
    let mut contents = format!(
        "# {unit}: {template_name} adapted to node {id} by 'infra_helper systemd install {id}'.\n\
         # Run that command again to update it after moving the node folder or the binary.\n\
         #\n\
         # - show state with \"systemctl status {unit}\"\n\
         # - see log with \"infra_helper systemd show {id}\" or \"journalctl -u {unit} --output=cat -f\"\n\n"
    );
    let (mut user_set, mut directory_set, mut exec_set) = (false, false, false);
    // Replace the template's installation comments by the header above.
    for line in template.lines().skip_while(|line| line.starts_with('#') || line.trim().is_empty()) {
        let line = if let Some(description) = line.strip_prefix("Description=") {
            format!("Description={description} ({id})")
        } else if line.starts_with("User=") {
            user_set = true;
            format!("User={}", escape_specifiers(user))
        } else if line.starts_with("Group=") {
            // Without Group=, systemd uses the user's primary group and keeps its other groups (e.g. plugdev).
            continue;
        } else if line.starts_with("WorkingDirectory=") {
            directory_set = true;
            // Taken literally apart from specifiers, so not quoted even with spaces.
            format!("WorkingDirectory={}", escape_specifiers(unit_text(node_dir)?))
        } else if line.starts_with("ExecStart=") {
            exec_set = true;
            format!(
                "ExecStart={} {}",
                exec_argument(unit_text(binary)?),
                exec_argument(unit_text(config)?)
            )
        } else {
            line.to_string()
        };
        contents.push_str(&line);
        contents.push('\n');
    }
    if !(user_set && directory_set && exec_set) {
        return Err(format!("Template {template_name} lacks User=, WorkingDirectory= or ExecStart=").into());
    }
    Ok(contents)
}

/// Whether `systemctl <query> <unit>` holds, e.g. is-active; needs no privileges.
/// The trimmed standard output of an unprivileged systemctl call, also when it reports failure.
fn systemctl_output(args: &[&str]) -> String {
    Command::new("systemctl")
        .args(args)
        .output()
        .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_string())
        .unwrap_or_else(|_| "unknown".to_string())
}

fn systemctl_query(query: &str, unit: &str) -> bool {
    Command::new("systemctl")
        .args([query, "--quiet", unit])
        .status()
        .is_ok_and(|status| status.success())
}

fn systemctl(args: &[&str]) -> Result<()> {
    privileged("systemctl", args)
}

/// Run a command as root, through sudo unless the helper already runs as root.
fn privileged(program: &str, args: &[&str]) -> Result<()> {
    let mut command = if is_root() {
        Command::new(program)
    } else {
        let mut sudo = Command::new("sudo");
        sudo.arg(program);
        sudo
    };
    let status = command.args(args).status().map_err(|e| format!("Cannot run {program}: {e}"))?;
    if !status.success() {
        return Err(format!("'{program} {}' failed ({status})", args.join(" ")).into());
    }
    Ok(())
}

fn write_unit(path: &Path, contents: &str) -> Result<()> {
    let temporary = std::env::temp_dir().join(format!("infra-helper-{}.service", uuid::Uuid::new_v4()));
    let result = (|| -> Result<()> {
        let mut file = private_file(&temporary)?;
        file.write_all(contents.as_bytes())?;
        file.sync_all()?;
        let (source, destination) = (unit_text(&temporary)?, unit_text(path)?);
        privileged("install", &["-m", "0644", source, destination])
    })();
    let _ = fs::remove_file(&temporary);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_template_is_adapted_to_the_node() {
        for kind in NodeType::ALL {
            let path = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../..")
                .join(TEMPLATES)
                .join(template(kind));
            let text = fs::read_to_string(&path).unwrap();
            let node_dir = Path::new("/opt/blue station/nc01");
            let config = node_dir.join(service(kind).1);
            let binary = Path::new("/usr/bin").join(kind.binary());
            let unit = render(&text, &path, "nc01", "bluestation", node_dir, &config, &binary).unwrap();
            assert!(unit.contains("\nUser=bluestation\n"), "{unit}");
            assert!(!unit.contains("Group="), "{unit}");
            assert!(unit.contains("\nWorkingDirectory=/opt/blue station/nc01\n"), "{unit}");
            let exec = format!(
                "\nExecStart=/usr/bin/{} \"/opt/blue station/nc01/{}\"\n",
                kind.binary(),
                service(kind).1
            );
            assert!(unit.contains(&exec), "{unit}");
            assert!(unit.contains("(nc01)\n"), "{unit}");
            assert!(!unit.contains("/home/user/tetra-bluestation/"), "{unit}");
            assert!(unit.contains("journalctl -u bluestation-nc01 "), "{unit}");
        }
    }

    #[test]
    fn stages_start_control_then_servers_then_base_stations() {
        let ids: Vec<String> = ["bs02", "ss01", "bs01", "ctl01", "nc01"].map(String::from).into();
        assert_eq!(stages(&ids), [vec!["ctl01"], vec!["nc01", "ss01"], vec!["bs01", "bs02"]]);
        let ids: Vec<String> = ["bs01", "nc01"].map(String::from).into();
        assert_eq!(stages(&ids), [vec!["nc01"], vec!["bs01"]]);
    }

    #[test]
    fn only_helper_node_ids_have_a_type() {
        assert_eq!(NodeType::of_id("ctl01"), Some(NodeType::Control));
        assert_eq!(NodeType::of_id("bs99"), Some(NodeType::BaseStation));
        for id in ["bs", "bs1", "bs001", "bs-virtual", "ctl0x", "../bs01", "xbs01"] {
            assert_eq!(NodeType::of_id(id), None, "{id}");
        }
    }

    #[test]
    fn unit_settings_take_the_last_assignment() {
        let text = "[Service]\nUser=a\nUserX=b\n# User=c\nUser = d \n";
        assert_eq!(unit_setting(text, "User"), Some("d"));
        assert_eq!(unit_setting(text, "Group"), None);
    }

    #[test]
    fn exec_arguments_escape_systemd_syntax() {
        assert_eq!(exec_argument("/usr/bin/bluestation-bs"), "/usr/bin/bluestation-bs");
        assert_eq!(exec_argument("/a/50%/$x"), "/a/50%%/$$x");
        assert_eq!(exec_argument("/a b/\"q\\"), "\"/a b/\\\"q\\\\\"");
    }
}

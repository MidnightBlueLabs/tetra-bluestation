use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

use tetra_netcom::verify_password;
use toml::Value;

struct Infra(PathBuf);

impl Infra {
    fn new() -> Self {
        Self(std::env::temp_dir().join(format!("infra-helper-test-{}", uuid::Uuid::new_v4())))
    }

    fn run(&self, args: &[&str], input: &str) -> Output {
        let mut child = Command::new(env!("CARGO_BIN_EXE_infra_helper"))
            .arg("-d")
            .arg(&self.0)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
        child.wait_with_output().unwrap()
    }

    fn ok(&self, args: &[&str], input: &str) -> String {
        let output = self.run(args, input);
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        String::from_utf8(output.stdout).unwrap()
    }

    /// `init` with `input`, then `network` with the default answers; returns the output of `init`.
    fn init(&self, input: &str) -> String {
        let output = self.ok(&["init"], input);
        self.ok(&["network"], "");
        output
    }

    fn secrets(&self) -> Value {
        toml::from_str(&fs::read_to_string(self.0.join("secrets.toml")).unwrap()).unwrap()
    }
}

impl Drop for Infra {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn provision_extend_and_preserve_existing_secrets() {
    let infra = Infra::new();
    assert!(!infra.run(&["show"], "").status.success());
    assert!(!infra.run(&["add", "bs"], "").status.success());
    // Exercise DNS, IPv4 and IPv6 SANs, and rejection/retry of invalid host input.
    let output = infra.ok(&["init"], "y\n\nbad/host\nss.example.lan\n\n\ny\n\n127.0.0.1\ny\n\n::1\n");
    assert!(
        !output.contains("Mobile Country Code") && !output.contains("Frequency band"),
        "asked by 'network'"
    );
    assert!(output.contains("infra_helper network"), "{output}");
    for command in ["bs", "subscriber-service"] {
        let result = infra.run(&["add", command], "");
        assert!(!result.status.success());
        assert!(String::from_utf8_lossy(&result.stderr).contains("run 'infra_helper network' first"));
    }
    assert!(!generate_configs(&infra, false).status.success());
    assert!(infra.ok(&["show"], "").contains("Network: not set"));
    infra.ok(&["network"], "");
    assert!(infra.secrets().get("tetrapack").is_none());
    let initialized = infra.secrets();
    assert_eq!(initialized["nodes"].as_table().unwrap().len(), 3);
    assert_eq!(initialized["links"].as_array().unwrap().len(), 2);
    let ca = initialized["ca"].clone();
    assert!(!infra.run(&["init"], "").status.success());
    assert_eq!(infra.secrets()["ca"], ca);

    for expected_nodes in [4, 5] {
        let output = infra.ok(&["add", "bs"], "");
        assert!(output.contains("SDR device arguments"));
        assert!(!output.contains("Frequency band"), "a network setting");
        assert!(
            output.contains("= 4 x 100000000 + 1521 x 25000 + 0 = 438025000 Hz (438.025 MHz)"),
            "{output}"
        );
        assert!(output.contains("= 438025000 - 5000000 = 433025000 Hz (433.025 MHz)"), "{output}");
        assert!(output.contains("run 'infra_helper network' again"), "{output}");
        assert!(output.contains("Use these downlink and uplink frequencies?"));
        assert_eq!(infra.secrets()["nodes"].as_table().unwrap().len(), expected_nodes);
    }
    let original = infra.secrets();
    assert_eq!(original["nodes"].as_table().unwrap().len(), 5);
    assert_eq!(original["links"].as_array().unwrap().len(), 8);
    assert_eq!(original["ca"], ca);
    let links = original["links"].as_array().unwrap();
    let mut passwords = std::collections::HashSet::new();
    for link in links {
        assert_eq!(link["username"], link["from"]);
        let password = link["password"].as_str().unwrap();
        assert!(verify_password(password, link["password_hash"].as_str().unwrap()));
        let authorizations: Vec<_> = link["authorizations"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a.as_str().unwrap())
            .collect();
        let expected: &[&str] = match link["to"].as_str().unwrap() {
            "ss01" => &["MsAuthQuery", "SubscriberProvisioningQuery", "CckQuery"],
            "nc01" => &["GroupCall", "IndividualCall", "Sds"],
            _ => &[],
        };
        assert_eq!(authorizations, expected, "limited to the client's role");
        assert_eq!(password.len(), 32);
        assert!(password.bytes().all(|b| b.is_ascii_hexdigit()));
        assert!(passwords.insert(password));
    }
    fs::write(infra.0.join("ca-cert.pem"), ca["cert"].as_str().unwrap()).unwrap();
    assert_certificate_validity(&infra.0.join("ca-cert.pem"));
    for (id, host) in [("ss01", "ss.example.lan"), ("nc01", "127.0.0.1"), ("ctl01", "::1")] {
        let node = &original["nodes"][id];
        let cert = infra.0.join(format!("{id}.pem"));
        fs::write(&cert, node["cert"].as_str().unwrap()).unwrap();
        assert_certificate_validity(&cert);
        let flag = if id == "ss01" { "-verify_hostname" } else { "-verify_ip" };
        let verified = Command::new("openssl")
            .args(["verify", "-purpose", "sslserver", flag, host, "-CAfile"])
            .arg(infra.0.join("ca-cert.pem"))
            .arg(&cert)
            .output()
            .unwrap();
        assert!(verified.status.success(), "{}", String::from_utf8_lossy(&verified.stderr));
        assert_eq!(node["host"].as_str(), Some(host));
    }
    let shown = infra.ok(&["show"], "");
    assert!(shown.contains("bs02") && shown.contains("ss.example.lan"));
    assert!(shown.contains("Network: MCC 204, MNC 1337, band 4, carrier offset 0 Hz, duplex spacing index 4"));
    assert!(shown.contains("bs01  (carrier 1521: downlink 438025000 Hz, uplink 433025000 Hz)"));
    assert!(!shown.contains("PRIVATE KEY"));
    for password in passwords {
        assert!(!shown.contains(password));
    }
    infra.ok(&["add", "bs"], "");
    let extended = infra.secrets();
    assert_eq!(extended["nodes"].as_table().unwrap().len(), 6);
    assert_eq!(extended["links"].as_array().unwrap().len(), 11);
    for (id, node) in original["nodes"].as_table().unwrap() {
        assert_eq!(&extended["nodes"][id], node);
    }
    for link in links {
        assert!(extended["links"].as_array().unwrap().contains(link));
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(fs::metadata(&infra.0).unwrap().permissions().mode() & 0o777, 0o700);
        assert_eq!(
            fs::metadata(infra.0.join("secrets.toml")).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
}

#[test]
fn add_bs_fills_id_gaps_and_refuses_a_full_store() {
    let infra = Infra::new();
    infra.init("n\nn\nn\nn\n");
    infra.ok(&["add", "bs"], "");
    let mut secrets = infra.secrets();
    let node = secrets["nodes"]["bs01"].clone();
    let nodes = secrets["nodes"].as_table_mut().unwrap();
    for i in 2..=99 {
        nodes.insert(format!("bs{i:02}"), node.clone());
    }
    nodes.remove("bs42");
    fs::write(infra.0.join("secrets.toml"), toml::to_string_pretty(&secrets).unwrap()).unwrap();
    infra.ok(&["add", "bs"], "");
    let full = infra.secrets();
    assert_eq!(full["nodes"].as_table().unwrap().len(), 99);
    assert_eq!(full["nodes"]["bs42"], node);
    let result = infra.run(&["add", "bs"], "");
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("At most 99"));
    assert_eq!(infra.secrets(), full);
}

#[test]
fn credential_formats_are_usable_and_only_credentials_go_to_stdout() {
    let infra = Infra::new();
    let output = infra.ok(&["generate-credential"], "alice\nsecret\n");
    let (username, hash) = output.trim().split_once(':').unwrap();
    assert_eq!(username, "alice");
    assert!(verify_password("secret", hash));
    assert!(!verify_password("wrong", hash));
    let output = infra.ok(&["generate-credential", "--format", "client"], "site\"\\a\nsecret\n");
    let parsed: toml::Value = toml::from_str(&output).unwrap();
    assert_eq!(parsed["client"][0]["username"].as_str(), Some("site\"\\a"));
    assert!(verify_password("secret", parsed["client"][0]["password_hash"].as_str().unwrap()));
    assert_eq!(parsed["client"][0]["node_type"].as_str(), Some("BaseStation"));
    assert!(parsed["client"][0]["authorizations"].as_array().unwrap().is_empty());
    for input in ["\n", "bad:user\n", "alice\n\n"] {
        let output = infra.run(&["generate-credential"], input);
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
    }
    assert!(!infra.0.exists());
}

#[test]
fn environment_default_eof_and_write_lock() {
    let infra = Infra::new();
    let output = Command::new(env!("CARGO_BIN_EXE_infra_helper"))
        .env("BLUESTATION_INFRA_DIR", &infra.0)
        .arg("init")
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(
        !output.stdout.contains(&0x1b),
        "redirected output must not contain terminal controls"
    );
    infra.ok(&["network"], "");
    fs::write(infra.0.join(".infra-helper.lock"), "").unwrap();
    let before = infra.secrets();
    assert!(!infra.run(&["add", "bs"], "").status.success());
    assert_eq!(infra.secrets(), before);
    fs::remove_file(infra.0.join(".infra-helper.lock")).unwrap();
    assert_eq!(infra.secrets()["nodes"].as_table().unwrap().len(), 3); // init accepted all service defaults.
    infra.ok(&["add", "bs"], "");
    assert_eq!(infra.secrets()["nodes"].as_table().unwrap().len(), 4);
    assert_eq!(infra.secrets()["links"].as_array().unwrap().len(), 5);
}

#[cfg(unix)]
#[test]
fn init_completes_animation_before_provisioning() {
    use std::io::Read;
    use std::os::fd::FromRawFd;
    use std::time::{Duration, Instant};

    let infra = Infra::new();
    let mut master = -1;
    let mut slave = -1;
    let size = libc::winsize {
        ws_row: 24,
        ws_col: 80,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    // openpty initializes both descriptors; ownership is transferred to File.
    assert_eq!(
        unsafe { libc::openpty(&mut master, &mut slave, std::ptr::null_mut(), std::ptr::null(), &size) },
        0
    );
    let mut master = unsafe { fs::File::from_raw_fd(master) };
    let slave = unsafe { fs::File::from_raw_fd(slave) };
    let start = Instant::now();
    let mut child = Command::new(env!("CARGO_BIN_EXE_infra_helper"))
        .arg("-d")
        .arg(&infra.0)
        .arg("init")
        .env("TERM", "xterm")
        .stdin(Stdio::from(slave.try_clone().unwrap()))
        .stdout(Stdio::from(slave))
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    master.write_all(b"n\nn\nn\nn\n").unwrap();
    let reader = std::thread::spawn(move || {
        let mut output = Vec::new();
        match master.read_to_end(&mut output) {
            Ok(_) => {}
            Err(error) if error.raw_os_error() == Some(libc::EIO) => {}
            Err(error) => panic!("PTY read failed: {error}"),
        }
        output
    });
    let status = child.wait().unwrap();
    let output = reader.join().unwrap();
    assert!(status.success());
    assert!(start.elapsed() >= Duration::from_millis(4900));
    let output = String::from_utf8(output).unwrap();
    assert!(output.matches("\x1b[").count() >= 15, "rotation frames were not rendered");
    let restore = output.find("\x1b[?7h\x1b[?25h").expect("terminal was not restored");
    let provisioning = output.find("Generating your Certificate Authority").expect("init did not continue");
    assert!(restore < provisioning);
    assert!(output.contains("▀█▀░█▀▀"), "sublogo was not printed");
    assert!(infra.0.join("secrets.toml").exists());
}

#[cfg(unix)]
#[test]
fn interrupted_init_restores_terminal_and_removes_lock() {
    use std::io::Read;
    use std::os::fd::FromRawFd;
    use std::sync::mpsc;
    use std::time::Duration;

    struct ChildGuard(std::process::Child);
    impl Drop for ChildGuard {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    for signal in ["-INT", "-TERM", "-HUP"] {
        let infra = Infra::new();
        let mut master = -1;
        let mut slave = -1;
        let size = libc::winsize {
            ws_row: 24,
            ws_col: 80,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        // openpty initializes both descriptors; ownership is transferred to File.
        assert_eq!(
            unsafe { libc::openpty(&mut master, &mut slave, std::ptr::null_mut(), std::ptr::null(), &size) },
            0
        );
        let mut master = unsafe { fs::File::from_raw_fd(master) };
        let slave = unsafe { fs::File::from_raw_fd(slave) };
        let mut child = ChildGuard(
            Command::new(env!("CARGO_BIN_EXE_infra_helper"))
                .arg("-d")
                .arg(&infra.0)
                .arg("init")
                .env("TERM", "xterm")
                .stdin(Stdio::from(slave.try_clone().unwrap()))
                .stdout(Stdio::from(slave))
                .stderr(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        let (send, receive) = mpsc::channel();
        let reader = std::thread::spawn(move || {
            let mut output = Vec::new();
            let mut bytes = [0; 1024];
            let mut notified = false;
            loop {
                match master.read(&mut bytes) {
                    Ok(0) => break,
                    Ok(count) => {
                        output.extend_from_slice(&bytes[..count]);
                        if !notified && output.windows(b"\x1b[?25l".len()).any(|part| part == b"\x1b[?25l") {
                            send.send(()).unwrap();
                            notified = true;
                        }
                    }
                    // Linux PTYs report EIO when the slave closes.
                    Err(error) if error.raw_os_error() == Some(libc::EIO) => break,
                    Err(error) => panic!("PTY read failed: {error}"),
                }
            }
            output
        });
        receive.recv_timeout(Duration::from_secs(10)).expect("animation did not start");
        assert!(infra.0.join(".infra-helper.lock").exists());
        assert!(
            Command::new("kill")
                .args([signal, &child.0.id().to_string()])
                .status()
                .unwrap()
                .success()
        );
        assert_eq!(child.0.wait().unwrap().code(), Some(130));
        let output = reader.join().unwrap();
        assert!(output.windows(b"\x1b[?7h\x1b[?25h".len()).any(|part| part == b"\x1b[?7h\x1b[?25h"));
        assert!(!infra.0.join(".infra-helper.lock").exists());
        assert!(!infra.0.join("secrets.toml").exists());
    }
}

#[test]
fn invalid_store_is_never_overwritten() {
    let infra = Infra::new();
    fs::create_dir(&infra.0).unwrap();
    let path = infra.0.join("secrets.toml");
    for contents in ["not toml", "version = 2\nnodes = {}\nlinks = []\n"] {
        fs::write(&path, contents).unwrap();
        assert!(!infra.run(&["init"], "").status.success());
        assert_eq!(fs::read_to_string(&path).unwrap(), contents);
    }
}

#[cfg(unix)]
#[test]
fn termination_signals_remove_only_the_owned_lock() {
    use std::io::Read;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    // Ensure failed assertions cannot leave a child waiting for input.
    struct ChildGuard(std::process::Child);
    impl Drop for ChildGuard {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    let infra = Infra::new();
    infra.init("");
    let before = infra.secrets();
    let lock = infra.0.join(".infra-helper.lock");
    for signal in ["-INT", "-TERM", "-HUP"] {
        let mut child = ChildGuard(
            Command::new(env!("CARGO_BIN_EXE_infra_helper"))
                .arg("-d")
                .arg(&infra.0)
                .args(["add", "bs"])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        // Wait for the flushed prompt, proving the handler and writer lock are ready.
        let mut stdout = child.0.stdout.take().unwrap();
        let (send, receive) = mpsc::channel();
        let reader = std::thread::spawn(move || {
            let mut output = Vec::new();
            let mut byte = [0];
            while stdout.read(&mut byte).unwrap_or(0) == 1 {
                output.push(byte[0]);
                if output.ends_with(b"[automatic selection]: ") {
                    let _ = send.send(());
                    break;
                }
            }
        });
        receive.recv_timeout(Duration::from_secs(10)).expect("helper did not reach prompt");
        reader.join().unwrap();
        assert!(lock.exists());
        // A competing invocation must not remove the lock it failed to acquire.
        assert!(!infra.run(&["add", "bs"], "").status.success());
        assert!(lock.exists());
        assert!(
            Command::new("kill")
                .args([signal, &child.0.id().to_string()])
                .status()
                .unwrap()
                .success()
        );
        let deadline = Instant::now() + Duration::from_secs(10);
        let status = loop {
            if let Some(status) = child.0.try_wait().unwrap() {
                break status;
            }
            assert!(Instant::now() < deadline, "helper did not exit after {signal}");
            std::thread::sleep(Duration::from_millis(10));
        };
        assert_eq!(status.code(), Some(130));
        assert!(!lock.exists(), "lock left behind after {signal}");
        assert_eq!(infra.secrets(), before);
    }
    infra.ok(&["add", "bs"], "");
    assert!(!lock.exists());
}

/// Run `generate-configs`, confirming to overwrite differing main configs or taking the default (no).
fn generate_configs(infra: &Infra, overwrite: bool) -> Output {
    let examples = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../example_configs");
    let args = ["generate-configs", "--example-config", examples.to_str().unwrap()];
    infra.run(&args, if overwrite { "y\n" } else { "" })
}

fn read_config(infra: &Infra, node: &str, file: &str) -> toml::Value {
    toml::from_str(&fs::read_to_string(infra.0.join(node).join(file)).unwrap()).unwrap()
}

#[test]
fn subscriber_service_admission_policy_is_saved_and_written_as_bootstrap() {
    for (answers, saved_groups, groups, default_tg) in [
        ("\n\n", None, None, None),
        ("y\n\nn\n", Some("all"), Some("unknown_ms_groups = 'all'"), None),
        (
            "y\nbad\n91, 2000000-2000099\ny\n",
            Some("91, 2000000-2000099"),
            Some("unknown_ms_groups = [91, [2000000, 2000099]]"),
            Some("default_tg_profile = { label = 'Default' }"),
        ),
        ("n\ny\n\n", None, None, Some("default_tg_profile = { label = 'Default' }")),
    ] {
        let infra = Infra::new();
        let output = infra.init(&format!("y\n\nlocalhost\n{answers}n\nn\nn\n"));
        assert!(output.contains("Admit radios without an MS record? [y/N]"));
        assert!(output.contains("only seed the subscriber service's new database"));
        assert!(output.contains("(default talkgroup profile)? [y/N]"));
        assert_eq!(output.contains("Which groups may they use?"), groups.is_some());
        assert_eq!(
            output.contains("these groups are clear"),
            default_tg.is_some(),
            "no encryption without an approval"
        );
        let expected: Value = toml::from_str(&[groups, default_tg].into_iter().flatten().collect::<Vec<_>>().join("\n")).unwrap();
        let saved = infra.secrets()["subscriber_service"].clone();
        assert_eq!(saved.get("unknown_ms_groups").and_then(Value::as_str), saved_groups);
        assert_eq!(saved.get("default_tg_profile"), expected.get("default_tg_profile"));
        infra.ok(&["add", "bs"], "");
        let result = generate_configs(&infra, false);
        assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
        let config = read_config(&infra, "ss01", "subscriber-service.toml");
        assert_eq!(config["database"].as_str(), Some("./subscriber-service.sqlite"));
        if groups.is_none() && default_tg.is_none() {
            assert!(config.get("bootstrap").is_none());
        } else {
            assert_eq!(config["bootstrap"], expected);
            let text = fs::read_to_string(infra.0.join("ss01/subscriber-service.toml")).unwrap();
            assert!(
                text.trim_end()
                    .ends_with(default_tg.or(groups).unwrap().replace('\'', "\"").as_str()),
                "{text}"
            );
        }
        let files: Vec<_> = fs::read_dir(infra.0.join("ss01"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        assert!(
            !files.iter().any(|name| name.contains("sqlite")),
            "the service creates its database itself"
        );
        assert!(!files.iter().any(|name| name.starts_with("subscriber-service-")), "{files:?}");
    }

    // Adding the subscriber service later asks the same; the main config is seeded once.
    let infra = Infra::new();
    infra.init("n\nn\nn\nn\n");
    infra.ok(&["add", "bs"], "");
    infra.ok(&["add", "subscriber-service"], "\nlocalhost\ny\n91\nn\n");
    assert!(generate_configs(&infra, false).status.success());
    assert_eq!(
        read_config(&infra, "ss01", "subscriber-service.toml")["bootstrap"]["unknown_ms_groups"],
        Value::Array(vec![Value::Integer(91)])
    );
    let mut secrets = infra.secrets();
    secrets.as_table_mut().unwrap().remove("subscriber_service");
    fs::write(infra.0.join("secrets.toml"), toml::to_string_pretty(&secrets).unwrap()).unwrap();
    assert!(generate_configs(&infra, false).status.success());
    assert!(read_config(&infra, "ss01", "subscriber-service.toml").get("bootstrap").is_some());
    assert!(generate_configs(&infra, true).status.success());
    assert!(read_config(&infra, "ss01", "subscriber-service.toml").get("bootstrap").is_none());
}

#[test]
fn approved_algorithms_reach_the_subscriber_service() {
    const CONSENT: &str = "I am licensed to use the selected TETRA encryption algorithms\n";
    let infra = Infra::new();
    infra.init("y\n\nlocalhost\nn\nn\nn\nn\nn\n");
    infra.ok(&["add", "bs"], "");
    assert!(generate_configs(&infra, false).status.success());
    let algs = |infra: &Infra| read_config(infra, "ss01", "subscriber-service.toml")["aie_enabled_algs"].clone();
    assert_eq!(algs(&infra), Value::Array(vec![]), "encryption disabled without an approval");

    let before = fs::read(infra.0.join("ss01/subscriber-service.toml")).unwrap();
    infra.ok(&["approve-aie"], &format!("tea3,tea1\n{CONSENT}"));
    assert_eq!(
        fs::read(infra.0.join("ss01/subscriber-service.toml")).unwrap(),
        before,
        "left to generate-configs"
    );
    assert!(generate_configs(&infra, true).status.success());
    let names = |v: Value| {
        v.as_array()
            .unwrap()
            .iter()
            .map(|a| a.as_str().unwrap().to_string())
            .collect::<Vec<_>>()
    };
    assert_eq!(names(algs(&infra)), vec!["TEA1", "TEA3"], "written by generate-configs");

    // With the approval, the default talkgroup profile may require an approved algorithm
    let mut secrets = infra.secrets();
    secrets.as_table_mut().unwrap().remove("subscriber_service");
    fs::write(infra.0.join("secrets.toml"), toml::to_string_pretty(&secrets).unwrap()).unwrap();
    let output = infra.ok(&["remove", "ss01"], "y\n");
    assert!(output.contains("ss01"), "{output}");
    infra.ok(&["add", "subscriber-service"], "\nlocalhost\nn\ny\ntea2\ntea3\n");
    assert!(generate_configs(&infra, false).status.success());
    let config = read_config(&infra, "ss01", "subscriber-service.toml");
    assert_eq!(config["bootstrap"]["default_tg_profile"]["aie_alg"].as_str(), Some("Tea3"));

    // Revoking disables encryption, also in the bootstrap section
    infra.ok(&["approve-aie"], "none\n");
    assert!(generate_configs(&infra, true).status.success());
    let config = read_config(&infra, "ss01", "subscriber-service.toml");
    assert_eq!(config["aie_enabled_algs"], Value::Array(vec![]));
    assert!(config["bootstrap"]["default_tg_profile"].get("aie_alg").is_none());
}

#[test]
fn control_web_admin_password_enables_access_without_complexity_requirements() {
    for password in ["x", " password with spaces "] {
        let infra = Infra::new();
        let output = infra.init(&format!("n\nn\nn\ny\n\nlocalhost\n{password}\n"));
        assert!(output.contains("Password for web user admin"));
        let secrets = infra.secrets();
        let hash = secrets["nodes"]["ctl01"]["web_admin_password_hash"].as_str().unwrap();
        assert!(hash.starts_with("$argon2id$"));
        assert!(verify_password(password, hash));
        assert!(!verify_password("incorrect", hash));

        infra.ok(&["add", "bs"], "");
        for overwrite in [false, true] {
            let result = generate_configs(&infra, overwrite);
            assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
            let config = read_config(&infra, "ctl01", "control.toml");
            assert_eq!(config["web"]["listen"].as_str(), Some("127.0.0.1:8443"));
            let users = config["web"]["users"].as_array().unwrap();
            assert_eq!(users.len(), 1);
            assert_eq!(users[0].as_str().unwrap(), format!("admin:{hash}"));
            assert_eq!(infra.secrets()["nodes"]["ctl01"], secrets["nodes"]["ctl01"]);
            assert_web_certificate_exported(&infra);
        }
        assert!(!infra.ok(&["show"], "").contains(hash));
        assert!(
            fs::read_to_string(infra.0.join("ctl01/RUN.txt"))
                .unwrap()
                .contains("https://localhost:8443/")
        );

        // Stores from before HTTPS support get a dashboard certificate on generation.
        let mut legacy = infra.secrets();
        legacy["nodes"]["ctl01"].as_table_mut().unwrap().remove("web_certificate");
        fs::write(infra.0.join("secrets.toml"), toml::to_string_pretty(&legacy).unwrap()).unwrap();
        assert!(generate_configs(&infra, true).status.success());
        let backfilled = infra.secrets()["nodes"]["ctl01"]["web_certificate"].clone();
        assert_ne!(backfilled, secrets["nodes"]["ctl01"]["web_certificate"]);
        assert_web_certificate_exported(&infra);
    }
}

/// The dashboard certificate in `secrets.toml` is exported, referenced by `[web]`, signed by the
/// CA for the control host, and short-lived enough for browsers.
fn assert_web_certificate_exported(infra: &Infra) {
    let secrets = infra.secrets();
    let web = &secrets["nodes"]["ctl01"]["web_certificate"];
    let config = read_config(infra, "ctl01", "control.toml");
    for (field, file, secret) in [("cert", "./webserver-cert.pem", "cert"), ("key", "./webserver-key.pem", "key")] {
        assert_eq!(config["web"][field].as_str(), Some(file));
        assert_eq!(
            fs::read_to_string(infra.0.join("ctl01").join(file)).unwrap(),
            web[secret].as_str().unwrap()
        );
    }
    let cert = infra.0.join("ctl01/webserver-cert.pem");
    let verified = Command::new("openssl")
        .args(["verify", "-purpose", "sslserver", "-verify_hostname"])
        .arg(secrets["nodes"]["ctl01"]["host"].as_str().unwrap())
        .arg("-CAfile")
        .arg(infra.0.join("ctl01/ca-cert.pem"))
        .arg(&cert)
        .output()
        .unwrap();
    assert!(verified.status.success(), "{}", String::from_utf8_lossy(&verified.stderr));
    let days = |n: u64| (n * 24 * 60 * 60).to_string();
    let checkend = |seconds: String| {
        Command::new("openssl")
            .args(["x509", "-noout", "-checkend", &seconds, "-in"])
            .arg(&cert)
            .output()
            .unwrap()
            .status
            .success()
    };
    assert!(checkend(days(824)) && !checkend(days(826)));
}

#[test]
fn expiring_web_certificate_is_renewed_on_generation() {
    let infra = Infra::new();
    infra.init("n\nn\nn\ny\n\nlocalhost\npassword\n");
    let secrets = infra.secrets();
    let work = infra.0.join("work");
    fs::create_dir(&work).unwrap();
    fs::write(work.join("ca-cert.pem"), secrets["ca"]["cert"].as_str().unwrap()).unwrap();
    fs::write(work.join("ca-key.pem"), secrets["ca"]["key"].as_str().unwrap()).unwrap();
    fs::write(work.join("ext"), "extendedKeyUsage=serverAuth\nsubjectAltName=DNS:localhost\n").unwrap();
    let openssl = |args: &[&str]| {
        let output = Command::new("openssl").current_dir(&work).args(args).output().unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    };
    openssl(&[
        "req",
        "-new",
        "-newkey",
        "ec",
        "-pkeyopt",
        "ec_paramgen_curve:P-384",
        "-nodes",
        "-keyout",
        "key.pem",
        "-out",
        "csr",
        "-subj",
        "/CN=old",
    ]);
    openssl(&[
        "x509",
        "-req",
        "-in",
        "csr",
        "-CA",
        "ca-cert.pem",
        "-CAkey",
        "ca-key.pem",
        "-CAcreateserial",
        "-days",
        "1",
        "-sha384",
        "-extfile",
        "ext",
        "-out",
        "cert.pem",
    ]);
    let mut expiring = secrets.clone();
    let web = expiring["nodes"]["ctl01"]["web_certificate"].as_table_mut().unwrap();
    web.insert("cert".into(), fs::read_to_string(work.join("cert.pem")).unwrap().into());
    web.insert("key".into(), fs::read_to_string(work.join("key.pem")).unwrap().into());
    fs::write(infra.0.join("secrets.toml"), toml::to_string_pretty(&expiring).unwrap()).unwrap();

    let result = generate_configs(&infra, false);
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
    assert!(String::from_utf8_lossy(&result.stdout).contains("Renewing"));
    assert_ne!(
        infra.secrets()["nodes"]["ctl01"]["web_certificate"],
        expiring["nodes"]["ctl01"]["web_certificate"]
    );
    assert_web_certificate_exported(&infra);
    // A valid certificate is kept as it is.
    let renewed = infra.secrets();
    assert!(generate_configs(&infra, true).status.success());
    assert_eq!(infra.secrets(), renewed);
}

#[test]
fn empty_admin_password_disables_web_even_when_enabled_in_template() {
    let infra = Infra::new();
    infra.init("n\nn\nn\ny\n\nlocalhost\n\n");
    assert!(infra.secrets()["nodes"]["ctl01"].get("web_admin_password_hash").is_none());
    assert!(infra.secrets()["nodes"]["ctl01"].get("web_certificate").is_none());

    let examples = infra.0.join("examples");
    fs::create_dir_all(examples.join("control")).unwrap();
    let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../example_configs/control");
    fs::copy(source.join("control.toml"), examples.join("control/control.toml")).unwrap();
    let config_path = examples.join("control/control.toml");
    let mut config = fs::read_to_string(&config_path).unwrap();
    config.push_str("\n[web]\nlisten = \"127.0.0.1:8081\"\nusers = [\"example:unused\"]\n");
    fs::write(config_path, config).unwrap();
    infra.ok(&["generate-configs", "--example-config", examples.to_str().unwrap()], "");
    assert!(read_config(&infra, "ctl01", "control.toml").get("web").is_none());
    assert!(!infra.0.join("ctl01/webserver-key.pem").exists());
}

#[test]
fn generated_deployment_has_matching_credentials_certificates_and_network_settings() {
    let infra = Infra::new();
    // Base stations also run elsewhere than the network core only.
    let output = infra.ok(&["init"], "y\n\nlocalhost\n\n\ny\nn\nlocalhost\ny\n\nlocalhost\n");
    assert!(
        output.contains("Will all base stations run on the same device as nc01? [Y/n]"),
        "{output}"
    );
    assert_eq!(output.matches("reachable from any network device").count(), 1, "{output}");
    assert!(output.contains("nc01 is configured to listen on 0.0.0.0"), "{output}");
    assert!(infra.ok(&["show"], "").contains("(listens on all interfaces)"));
    // Invalid network identifiers are retried.
    infra.ok(&["network"], "1024\n234\n16384\n5678\n");
    infra.ok(&["add", "bs"], "");
    infra.ok(&["add", "bs"], "");
    let before = infra.secrets();
    let result = generate_configs(&infra, false);
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
    let secrets = infra.secrets();
    assert!(
        !String::from_utf8_lossy(&result.stdout).contains("[?]"),
        "generation must not prompt"
    );
    assert_eq!(secrets["network"], before["network"]);
    assert_eq!(secrets["network"]["mcc"].as_integer(), Some(234));
    assert_eq!(secrets["network"]["mnc"].as_integer(), Some(5678));
    for key in ["ca", "nodes", "links"] {
        assert_eq!(secrets[key], before[key]);
    }
    for (id, node) in secrets["nodes"].as_table().unwrap() {
        let folder = infra.0.join(id);
        assert_eq!(
            fs::read_to_string(folder.join("ca-cert.pem")).unwrap(),
            secrets["ca"]["cert"].as_str().unwrap()
        );
        assert!(!folder.join("ca-key.pem").exists());
        if node["type"].as_str() == Some("base_station") {
            assert!(!folder.join("server-key.pem").exists());
            let text = fs::read_to_string(folder.join("bs.toml")).unwrap();
            assert!(text.contains("# PHY layer i/o configuration"));
            let main = read_config(&infra, id, "bs.toml");
            assert!(
                main.get("netcom").is_none() && main.get("brew").is_none(),
                "connections are kept apart"
            );
            let parsed = tetra_config::bluestation_bs::parsing::from_file(folder.join("bs.toml")).unwrap();
            parsed.validate().unwrap();
            assert_eq!((parsed.net.mcc, parsed.net.mnc), (234, 5678));
            assert_eq!(parsed.netcom.len(), 2);
            let brew = parsed.brew.unwrap();
            assert_eq!(std::path::Path::new(brew.ca_cert.as_deref().unwrap()), folder.join("./ca-cert.pem"));
            assert!(!brew.use_digest_auth);
        } else {
            let main_config = match node["type"].as_str().unwrap() {
                "subscriber_service" => "subscriber-service.toml",
                "network_core" => "network-core.toml",
                "control" => "control.toml",
                _ => unreachable!(),
            };
            let cfg = read_config(&infra, id, main_config);
            let (listen, exposed) = match id.as_str() {
                "ss01" => ("127.0.0.1:9003", false),
                "nc01" => ("0.0.0.0:9005", true),
                _ => ("127.0.0.1:9002", false),
            };
            assert_eq!(cfg["listen"].as_str(), Some(listen));
            let run = fs::read_to_string(folder.join("RUN.txt")).unwrap();
            assert_eq!(run.contains("reachable from any network device"), exposed, "{run}");
            for field in ["cert", "key"] {
                assert_eq!(
                    fs::read_to_string(folder.join(cfg[field].as_str().unwrap())).unwrap(),
                    node[field].as_str().unwrap()
                );
            }
        }
        for entry in fs::read_dir(&folder).unwrap() {
            let entry = entry.unwrap();
            let bytes = fs::read(entry.path()).unwrap();
            assert!(!String::from_utf8_lossy(&bytes).contains(secrets["ca"]["key"].as_str().unwrap()));
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                assert_eq!(entry.metadata().unwrap().permissions().mode() & 0o777, 0o600);
            }
        }
    }
    let control = read_config(&infra, "ctl01", "authorized-clients.toml");
    let core = read_config(&infra, "nc01", "authorized-clients.toml");
    let subscriber = read_config(&infra, "ss01", "authorized-clients.toml");
    assert_eq!(control["client"].as_array().unwrap().len(), 4);
    assert_eq!(core["client"].as_array().unwrap().len(), 2);
    assert_eq!(subscriber["client"].as_array().unwrap().len(), 2);
    let subscriber_cfg = read_config(&infra, "ss01", "subscriber-service.toml");
    for (field, file) in [
        ("database", "./subscriber-service.sqlite"),
        ("authorized_clients_file", "./authorized-clients.toml"),
        ("remote_servers_file", "./remote-servers.toml"),
    ] {
        assert_eq!(subscriber_cfg[field].as_str(), Some(file));
    }
    assert!(subscriber_cfg.get("authorizations").is_none(), "authorizations are per client");
    let run = fs::read_to_string(infra.0.join("ss01/RUN.txt")).unwrap();
    assert!(run.contains("bluestation-subscriber-service subscriber-service.toml\n"));
    assert!(!infra.0.join("ss01/subscriber-service.sqlite").exists());
    for link in secrets["links"].as_array().unwrap() {
        let from = link["from"].as_str().unwrap();
        let to = link["to"].as_str().unwrap();
        let username = link["username"].as_str().unwrap();
        let password = link["password"].as_str().unwrap();
        let cfg = read_config(&infra, from, "remote-servers.toml");
        let endpoint = if to == "nc01" {
            &cfg["brew"]
        } else {
            cfg["netcom"]
                .as_array()
                .unwrap()
                .iter()
                .find(|e| e["port"].as_integer() == Some(if to == "ctl01" { 9002 } else { 9003 }))
                .unwrap()
        };
        assert_eq!(endpoint["username"].as_str(), Some(username));
        assert_eq!(endpoint["password"].as_str(), Some(password));
        assert_eq!(endpoint["host"].as_str(), Some("localhost"));
        assert_eq!(endpoint["ca_cert"].as_str(), Some("./ca-cert.pem"));
        assert_eq!(endpoint[if to == "nc01" { "tls" } else { "use_tls" }].as_bool(), Some(true));
        if to == "ss01" {
            assert_eq!(endpoint["usage"], Value::Array(vec!["SubscriberService".into()]));
        }
        if from == "ss01" {
            let granted: Vec<_> = endpoint["authorizations"]
                .as_array()
                .unwrap()
                .iter()
                .map(|a| a.as_str().unwrap())
                .collect();
            assert_eq!(
                granted,
                ["Telemetry", "SubscriberProvisioningQuery", "SubscriberProvisioningManage"]
            );
        }
        let clients = match to {
            "ctl01" => &control,
            "nc01" => &core,
            _ => &subscriber,
        };
        let record = clients["client"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["username"].as_str() == Some(username))
            .unwrap();
        let expected = match secrets["nodes"][from]["type"].as_str().unwrap() {
            "base_station" => "BaseStation",
            "subscriber_service" => "SubscriberService",
            _ => "NetworkCore",
        };
        assert_eq!(record["node_type"].as_str(), Some(expected));
        assert_eq!(record["authorizations"], link["authorizations"]);
        assert!(verify_password(password, record["password_hash"].as_str().unwrap()));
    }

    // A second run lists the edited main configs and keeps them unless overwriting is confirmed.
    let bs_path = infra.0.join("bs01/bs.toml");
    fs::write(&bs_path, "# edited by operator\n").unwrap();
    let core_before = fs::read(infra.0.join("nc01/network-core.toml")).unwrap();
    let result = generate_configs(&infra, false);
    assert!(result.status.success());
    let stdout = String::from_utf8_lossy(&result.stdout);
    assert!(stdout.contains(&format!("      {}\n", bs_path.display())), "{stdout}");
    assert_eq!(stdout.matches("bs.toml\n").count(), 1, "only the edited config is listed: {stdout}");
    assert!(stdout.contains("Overwrite them, discarding their local edits? [y/N]"), "{stdout}");
    assert!(stdout.contains("Kept them unchanged"), "{stdout}");
    assert_eq!(fs::read_to_string(&bs_path).unwrap(), "# edited by operator\n");
    assert_eq!(fs::read(infra.0.join("nc01/network-core.toml")).unwrap(), core_before);
    assert_eq!(infra.secrets(), secrets);
    fs::write(infra.0.join("ctl01/control.sqlite"), "existing history").unwrap();
    assert!(generate_configs(&infra, true).status.success());
    assert_eq!(read_config(&infra, "bs01", "bs.toml")["net_info"]["mcc"].as_integer(), Some(234));
    assert_eq!(
        fs::read_to_string(infra.0.join("ctl01/control.sqlite")).unwrap(),
        "existing history"
    );
}

/// Identity of every file in the node folders; atomic replacement gives a file a new inode.
#[cfg(unix)]
fn snapshot(infra: &Infra) -> std::collections::BTreeMap<String, u64> {
    use std::os::unix::fs::MetadataExt;
    let mut files = std::collections::BTreeMap::new();
    for node in fs::read_dir(&infra.0).unwrap() {
        let node = node.unwrap();
        if !node.file_type().unwrap().is_dir() {
            continue;
        }
        for file in fs::read_dir(node.path()).unwrap() {
            let file = file.unwrap();
            let name = format!("{}/{}", node.file_name().to_string_lossy(), file.file_name().to_string_lossy());
            files.insert(name, file.metadata().unwrap().ino());
        }
    }
    files
}

/// Files that are new, replaced or gone in `after`.
#[cfg(unix)]
fn changed(before: &std::collections::BTreeMap<String, u64>, after: &std::collections::BTreeMap<String, u64>) -> Vec<String> {
    let mut names: Vec<String> = after
        .iter()
        .filter(|(name, ino)| before.get(*name) != Some(*ino))
        .map(|(name, _)| name.clone())
        .chain(before.keys().filter(|name| !after.contains_key(*name)).cloned())
        .collect();
    names.sort();
    names
}

#[cfg(unix)]
#[test]
fn regeneration_updates_only_the_files_affected_by_added_and_removed_nodes() {
    let infra = Infra::new();
    infra.init("y\n\nlocalhost\n\n\nn\nn\nn\n");
    infra.ok(&["add", "bs"], "");
    let generate = |infra: &Infra| {
        let result = generate_configs(infra, false);
        assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
        String::from_utf8(result.stdout).unwrap()
    };
    generate(&infra);
    let initial = snapshot(&infra);
    let output = generate(&infra);
    assert!(changed(&initial, &snapshot(&infra)).is_empty(), "nothing changed, nothing written");
    assert!(output.contains("bs01 is up to date") && !output.contains("Restart"));

    // Operator edits to main configs are kept; owned files are restored.
    fs::write(infra.0.join("bs01/bs.toml"), "# edited by operator\n").unwrap();
    fs::write(infra.0.join("bs01/remote-servers.toml"), "# edited by operator\n").unwrap();
    let edited = snapshot(&infra);
    let output = generate(&infra);
    assert_eq!(changed(&edited, &snapshot(&infra)), ["bs01/remote-servers.toml"]);
    assert!(output.contains("Restart these nodes to apply the changes: bs01"));
    assert_eq!(fs::read_to_string(infra.0.join("bs01/bs.toml")).unwrap(), "# edited by operator\n");

    // A new base station is added to the clients of the servers it connects to.
    infra.ok(&["add", "bs"], "");
    let before = snapshot(&infra);
    generate(&infra);
    let after = snapshot(&infra);
    let created: Vec<_> = after.keys().filter(|name| name.starts_with("bs02/")).cloned().collect();
    assert!(created.contains(&"bs02/remote-servers.toml".to_string()));
    assert_eq!(
        changed(&before, &after),
        [created, vec!["ss01/authorized-clients.toml".into()]].concat()
    );

    // A server added later is added to the remote servers of its existing clients.
    let output = infra.ok(&["add", "control"], "\nlocalhost\n\n");
    assert!(output.contains("generate-configs"));
    let before = snapshot(&infra);
    let output = generate(&infra);
    let after = snapshot(&infra);
    let mut expected: Vec<String> = after.keys().filter(|name| name.starts_with("ctl01/")).cloned().collect();
    expected.extend(["bs01/remote-servers.toml", "bs02/remote-servers.toml", "ss01/remote-servers.toml"].map(String::from));
    expected.sort();
    assert_eq!(changed(&before, &after), expected);
    assert!(output.contains("Restart these nodes to apply the changes: bs01, bs02, ss01"));
    let control = read_config(&infra, "ctl01", "authorized-clients.toml");
    assert_eq!(control["client"].as_array().unwrap().len(), 3);
    let netcom = &read_config(&infra, "bs01", "remote-servers.toml")["netcom"];
    assert!(
        netcom
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["username"].as_str() == Some("bs01") && e["port"].as_integer() == Some(9002))
    );
    assert!(!infra.run(&["add", "control"], "").status.success(), "one control node at most");

    // Removal asks first, defaulting to no.
    let secrets = infra.secrets();
    assert!(infra.ok(&["remove", "bs01"], "\n").contains("Nothing removed"));
    assert_eq!(infra.secrets(), secrets);
    infra.ok(&["remove", "bs01"], "y\n");
    assert!(!infra.0.join("bs01").exists());
    let remaining = infra.secrets();
    assert!(remaining["nodes"].get("bs01").is_none());
    assert!(
        remaining["links"]
            .as_array()
            .unwrap()
            .iter()
            .all(|l| l["from"].as_str() != Some("bs01"))
    );
    let before = snapshot(&infra);
    generate(&infra);
    assert_eq!(
        changed(&before, &snapshot(&infra)),
        ["ctl01/authorized-clients.toml", "ss01/authorized-clients.toml"]
    );
    let usernames: Vec<_> = read_config(&infra, "ctl01", "authorized-clients.toml")["client"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["username"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(usernames, ["bs02", "ss01"]);
    assert!(!infra.run(&["remove", "bs01"], "y\n").status.success(), "already removed");

    // Replacing TetraPack with a network core is confirmed first.
    let mut tetrapack = infra.secrets();
    tetrapack.as_table_mut().unwrap().insert(
        "tetrapack".into(),
        toml::from_str::<Value>("username = '123456700'\npassword = 'pw'").unwrap(),
    );
    fs::write(infra.0.join("secrets.toml"), toml::to_string_pretty(&tetrapack).unwrap()).unwrap();
    assert!(infra.ok(&["add", "network-core"], "n\n").contains("Kept TetraPack"));
    assert_eq!(infra.secrets(), tetrapack);
    infra.ok(&["add", "network-core"], "y\n\nlocalhost\n");
    let replaced = infra.secrets();
    assert!(replaced.get("tetrapack").is_none());
    assert_eq!(replaced["nodes"]["nc01"]["type"].as_str(), Some("network_core"));
    generate(&infra);
    let brew = &read_config(&infra, "bs02", "remote-servers.toml")["brew"];
    assert_eq!(
        (brew["host"].as_str(), brew["use_digest_auth"].as_bool()),
        (Some("localhost"), Some(false))
    );
}

#[cfg(unix)]
#[test]
fn rename_reissues_certificates_and_updates_the_connecting_nodes() {
    let infra = Infra::new();
    infra.ok(&["init"], "y\n\nlocalhost\n\n\ny\nn\nlocalhost\ny\n\nlocalhost\npassword\n");
    infra.ok(&["network"], "");
    infra.ok(&["add", "bs"], "");
    let generate = |infra: &Infra| {
        let result = generate_configs(infra, false);
        assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
        let stdout = String::from_utf8(result.stdout).unwrap();
        assert!(!stdout.contains("[?]"), "no main config differs: {stdout}");
        stdout
    };
    generate(&infra);

    let original = infra.secrets();
    for (args, input) in [
        (&["rename", "bs01"][..], ""),
        (&["rename", "xx01", "localhost"][..], ""),
        (&["rename", "nc01", "bad/host"][..], ""),
    ] {
        assert!(!infra.run(args, input).status.success(), "{args:?}");
    }
    assert!(
        infra
            .ok(&["rename", "nc01"], "\n")
            .contains("nc01 already uses localhost; nothing changed")
    );
    assert_eq!(infra.secrets(), original);

    let output = infra.ok(&["rename", "nc01", "192.168.1.20"], "");
    assert!(output.contains("the nodes that connect to it (bs01)"), "{output}");
    let renamed = infra.secrets();
    let (before, after) = (&original["nodes"]["nc01"], &renamed["nodes"]["nc01"]);
    assert_eq!(after["host"].as_str(), Some("192.168.1.20"));
    for field in ["cert", "key"] {
        assert_ne!(before[field], after[field], "{field}");
    }
    assert_eq!(renamed["links"], original["links"], "credentials are kept");
    assert_eq!(renamed["nodes"]["ctl01"], original["nodes"]["ctl01"]);
    let cert = infra.0.join("nc01-renamed.pem");
    fs::write(&cert, after["cert"].as_str().unwrap()).unwrap();
    let verified = Command::new("openssl")
        .args(["verify", "-purpose", "sslserver", "-verify_ip", "192.168.1.20", "-CAfile"])
        .arg(infra.0.join("nc01/ca-cert.pem"))
        .arg(&cert)
        .output()
        .unwrap();
    assert!(verified.status.success(), "{}", String::from_utf8_lossy(&verified.stderr));
    fs::remove_file(cert).unwrap();

    let before = snapshot(&infra);
    let output = generate(&infra);
    assert_eq!(
        changed(&before, &snapshot(&infra)),
        ["bs01/remote-servers.toml", "nc01/server-key.pem", "nc01/server.pem"]
    );
    assert!(output.contains("Restart these nodes to apply the changes: bs01, nc01"), "{output}");
    assert_eq!(
        read_config(&infra, "bs01", "remote-servers.toml")["brew"]["host"].as_str(),
        Some("192.168.1.20")
    );
    assert_eq!(
        fs::read_to_string(infra.0.join("nc01/server.pem")).unwrap(),
        after["cert"].as_str().unwrap()
    );

    // Renaming control also reissues its dashboard certificate.
    let output = infra.ok(&["rename", "ctl01"], "bad/host\nctl.example.lan\n");
    assert!(
        output.contains("Invalid hostname: bad/host") && output.contains("web dashboard"),
        "{output}"
    );
    let web = &infra.secrets()["nodes"]["ctl01"]["web_certificate"];
    assert_ne!(web["cert"], original["nodes"]["ctl01"]["web_certificate"]["cert"]);
    let before = snapshot(&infra);
    generate(&infra);
    let mut expected: Vec<String> = [
        "bs01/remote-servers.toml",
        "ctl01/RUN.txt",
        "ctl01/server-key.pem",
        "ctl01/server.pem",
        "ctl01/webserver-cert.pem",
        "ctl01/webserver-key.pem",
        "nc01/remote-servers.toml",
        "ss01/remote-servers.toml",
    ]
    .map(String::from)
    .to_vec();
    expected.sort();
    assert_eq!(changed(&before, &snapshot(&infra)), expected);
    assert!(
        fs::read_to_string(infra.0.join("ctl01/RUN.txt"))
            .unwrap()
            .contains("https://ctl.example.lan:8443/")
    );
    for node in ["bs01", "nc01", "ss01"] {
        let netcom = &read_config(&infra, node, "remote-servers.toml")["netcom"];
        let control = netcom
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["port"].as_integer() == Some(9002))
            .unwrap();
        assert_eq!(control["host"].as_str(), Some("ctl.example.lan"), "{node}");
    }
}

#[test]
fn config_generation_handles_partial_topologies_and_rejects_incomplete_links() {
    let infra = Infra::new();
    let output = infra.init("n\nn\nn\nn\n");
    assert!(!output.contains("Admit radios"));
    assert!(infra.secrets().get("subscriber_service").is_none());
    assert!(infra.secrets()["nodes"].as_table().unwrap().is_empty());
    assert!(infra.secrets()["links"].as_array().unwrap().is_empty());
    infra.ok(&["add", "bs"], "");
    assert!(generate_configs(&infra, false).status.success());
    let bs = read_config(&infra, "bs01", "bs.toml");
    assert!(bs.get("brew").is_none() && bs.get("netcom").is_none() && bs.get("control").is_none());
    assert!(read_config(&infra, "bs01", "remote-servers.toml").as_table().unwrap().is_empty());
    let infra = Infra::new();
    infra.init("y\n\nlocalhost\n\n\nn\nn\nn\n");
    infra.ok(&["add", "bs"], "");
    fs::create_dir(infra.0.join("bs01")).unwrap();
    fs::write(infra.0.join("bs01/bs.toml"), "# operator config\n").unwrap();
    let mut secrets = infra.secrets();
    secrets["links"] = Value::Array(Vec::new());
    fs::write(infra.0.join("secrets.toml"), toml::to_string_pretty(&secrets).unwrap()).unwrap();
    let before = fs::read(infra.0.join("bs01/bs.toml")).unwrap();
    let result = generate_configs(&infra, true);
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("Missing credentials"));
    assert!(!infra.0.join("ss01").exists());
    assert_eq!(fs::read(infra.0.join("bs01/bs.toml")).unwrap(), before);
}

#[test]
fn add_bs_asks_for_another_carrier_when_frequencies_are_not_confirmed() {
    let infra = Infra::new();
    infra.ok(&["init"], "n\nn\nn\nn\n");
    infra.ok(&["network"], "234\n5678\n");
    let original = infra.secrets();
    // Declining without choosing another carrier adds nothing.
    let result = infra.run(&["add", "bs"], "\n\nn\nn\n");
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("No base station added. Run 'infra_helper network'"));
    assert_eq!(infra.secrets(), original);
    let output = infra.ok(&["add", "bs"], "driver=lime,serial=123\n1521\nn\ny\n1000\ny\n");
    assert_eq!(output.matches("Use these downlink and uplink frequencies?").count(), 2);
    assert_eq!(output.matches("SDR device arguments").count(), 1);
    assert!(output.contains("= 438025000 Hz"), "{output}");
    assert!(output.contains("= 4 x 100000000 + 1000 x 25000 + 0 = 425000000 Hz"), "{output}");
    assert!(output.contains("= 425000000 - 5000000 = 420000000 Hz"), "{output}");
    let saved = infra.secrets();
    assert_eq!(saved["network"], original["network"]);
    assert_eq!(saved["nodes"].as_table().unwrap().len(), 1);
    let radio = saved["nodes"]["bs01"]["radio"].as_table().unwrap();
    assert_eq!(radio["device"].as_str(), Some("driver=lime,serial=123"));
    assert_eq!(radio["main_carrier"].as_integer(), Some(1000));
    assert_eq!(radio.len(), 2, "the rest of the frequency plan is a network setting");
}

#[test]
fn network_frequency_plan_generates_matching_cell_and_sdr_frequencies() {
    let infra = Infra::new();
    infra.ok(&["init"], "n\nn\nn\nn\n");
    // Invalid band, offset, index and custom delta are retried.
    infra.ok(&["network"], "\n\n9\n4\n1\n-6250\n8\n0\nbad\n\nn\n");
    // An invalid carrier is retried.
    let output = infra.ok(&["add", "bs"], "driver=lime,serial=123456789\n4000\n1000\n\n");
    assert!(output.contains("- 6250 = 424993750 Hz"), "{output}");
    assert!(output.contains("duplex spacing index 0 of band 4: 10000000 Hz"), "{output}");
    assert!(output.contains("= 414993750 Hz"), "{output}");
    infra.ok(&["add", "bs"], "driver=plutosdr,uri=ip:192.168.42.42\n1200\n");
    let result = generate_configs(&infra, false);
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
    let check = |expected: [(&str, &str, f64, f64); 2], reverse: bool, custom: Option<u32>| {
        for (id, device, tx, rx) in expected {
            let cfg = tetra_config::bluestation_bs::parsing::from_file(infra.0.join(id).join("bs.toml")).unwrap();
            cfg.validate().unwrap(); // Includes agreement between SYSINFO and SDR tuning.
            assert_eq!(cfg.cell.reverse_operation, reverse);
            assert_eq!(cfg.cell.custom_duplex_spacing, custom);
            let soapy = cfg.phy_io.soapysdr.unwrap();
            assert_eq!(soapy.device.as_deref(), Some(device));
            assert_eq!((soapy.dl_freq, soapy.ul_freq), (tx, rx), "{id}");
        }
    };
    check(
        [
            ("bs01", "driver=lime,serial=123456789", 424_993_750.0, 414_993_750.0),
            ("bs02", "driver=plutosdr,uri=ip:192.168.42.42", 429_993_750.0, 419_993_750.0),
        ],
        false,
        None,
    );

    // Changing the frequency plan only changes secrets.toml; generate-configs applies it after confirmation.
    let before = fs::read(infra.0.join("bs01/bs.toml")).unwrap();
    let nodes = infra.secrets()["nodes"].clone();
    let output = infra.ok(&["network"], "\n\n3\n12500\n6\n7600000\ny\n");
    assert!(
        output.contains("bs01 (carrier 1000): downlink 325012500 Hz, uplink 332612500 Hz"),
        "{output}"
    );
    assert!(output.contains("Use these network settings?"), "{output}");
    assert!(output.contains("Run 'infra_helper generate-configs'"), "{output}");
    assert!(!output.contains("approve-aie"), "nothing approved");
    assert_eq!(fs::read(infra.0.join("bs01/bs.toml")).unwrap(), before);
    assert_eq!(infra.secrets()["network"]["freq_band"].as_integer(), Some(3));
    assert!(generate_configs(&infra, false).status.success());
    assert_eq!(fs::read(infra.0.join("bs01/bs.toml")).unwrap(), before);
    let result = generate_configs(&infra, true);
    let stdout = String::from_utf8_lossy(&result.stdout);
    assert!(stdout.contains("Restart these nodes to apply the changes: bs01, bs02"), "{stdout}");
    check(
        [
            ("bs01", "driver=lime,serial=123456789", 325_012_500.0, 332_612_500.0),
            ("bs02", "driver=plutosdr,uri=ip:192.168.42.42", 330_012_500.0, 337_612_500.0),
        ],
        true,
        Some(7_600_000),
    );
    assert_eq!(infra.secrets()["nodes"], nodes);
    let output = infra.ok(&["network"], "");
    assert!(output.contains("Network settings unchanged"), "{output}");
    assert!(output.contains("[7600000]"), "saved settings are the defaults: {output}");

    // Settings that do not work for an existing base station are asked again.
    let saved = infra.secrets()["network"].clone();
    let output = infra.ok(&["network"], "\n\n\n\n\n4000000000\n\n");
    assert!(
        output.contains("bs01 (carrier 1000): Selected frequencies must be positive"),
        "{output}"
    );
    assert_eq!(infra.secrets()["network"], saved);

    // Invalid saved values fail before replacing a generated config, rather than panicking.
    let mut invalid = infra.secrets();
    invalid["nodes"]["bs01"]["radio"]["main_carrier"] = Value::Integer(4000);
    fs::write(infra.0.join("secrets.toml"), toml::to_string_pretty(&invalid).unwrap()).unwrap();
    let original = fs::read(infra.0.join("bs01/bs.toml")).unwrap();
    let result = generate_configs(&infra, true);
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("Supported carrier range"));
    assert_eq!(fs::read(infra.0.join("bs01/bs.toml")).unwrap(), original);
}

#[test]
fn tetrapack_credentials_generate_digest_brew_configs() {
    let infra = Infra::new();
    let password = "hotspot-\"password\\test";
    let output = infra.init(&format!("y\n\nlocalhost\n\n\nn\ny\n123456700\n{password}\ny\n\nlocalhost\n"));
    assert!(output.contains("TetraPack"));
    assert!(!output.contains(password));
    let initial = infra.secrets();
    assert_eq!(initial["tetrapack"]["username"].as_str(), Some("123456700"));
    assert_eq!(initial["tetrapack"]["password"].as_str(), Some(password));
    assert!(initial["nodes"].get("nc01").is_none());
    for _ in 0..2 {
        infra.ok(&["add", "bs"], "");
    }
    let shown = infra.ok(&["show"], "");
    assert!(shown.contains("TetraPack"));
    assert!(!shown.contains(password));
    let result = generate_configs(&infra, false);
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
    assert_eq!(infra.secrets()["tetrapack"], initial["tetrapack"]);
    for id in ["bs01", "bs02"] {
        let path = infra.0.join(id).join("bs.toml");
        let parsed = tetra_config::bluestation_bs::parsing::from_file(path).unwrap();
        parsed.validate().unwrap();
        let brew = parsed.brew.unwrap();
        assert_eq!(brew.host, "core.tetrapack.online");
        assert_eq!(brew.port, 443);
        assert!(brew.tls && brew.use_digest_auth);
        assert_eq!(brew.username.as_deref(), Some("123456700"));
        assert!(brew.ca_cert.is_none(), "TetraPack must use public roots, not the private CA");
        assert_eq!(
            read_config(&infra, id, "remote-servers.toml")["brew"]["password"].as_str(),
            Some(password)
        );
        assert_eq!(parsed.netcom.len(), 2);
        assert!(parsed.netcom.iter().all(|endpoint| endpoint.ca_cert.is_some()));
    }
}

#[test]
fn tetrapack_requires_nonempty_credentials() {
    for credentials in ["\n", "123456700\n\n"] {
        let infra = Infra::new();
        let result = infra.run(&["init"], &format!("n\nn\ny\n{credentials}"));
        assert!(!result.status.success());
        assert!(String::from_utf8_lossy(&result.stderr).contains("must be non-empty"));
        assert!(!infra.0.join("secrets.toml").exists());
        assert!(!infra.0.join(".infra-helper.lock").exists());
    }
}

#[test]
fn missing_store_is_reported_before_locking() {
    let infra = Infra::new();
    for directory_exists in [false, true] {
        if directory_exists {
            fs::create_dir(&infra.0).unwrap();
            // Even an unrelated lock must not obscure the missing-store error.
            fs::write(infra.0.join(".infra-helper.lock"), "existing lock").unwrap();
        }
        for command in [
            &["network"][..],
            &["add", "bs"],
            &["remove", "bs01"],
            &["generate-configs"],
            &["show"],
        ] {
            let result = infra.run(command, "");
            assert!(!result.status.success());
            let stderr = String::from_utf8(result.stderr).unwrap();
            assert!(stderr.contains("secrets.toml not found"), "{stderr}");
            assert!(stderr.contains("run 'infra_helper init' first"), "{stderr}");
            assert!(!stderr.contains("Cannot acquire"), "{stderr}");
        }
        assert_eq!(infra.0.exists(), directory_exists);
        if directory_exists {
            assert_eq!(fs::read_to_string(infra.0.join(".infra-helper.lock")).unwrap(), "existing lock");
        }
    }
}

// Inspect the actual certificates, including dates beyond the 2050 ASN.1 time boundary.
fn assert_certificate_validity(path: &std::path::Path) {
    let lifetime_seconds: u64 = 36_500 * 24 * 60 * 60;
    for (seconds, expected) in [(lifetime_seconds - 60, true), (lifetime_seconds + 60, false)] {
        let result = Command::new("openssl")
            .args(["x509", "-in"])
            .arg(path)
            .args(["-noout", "-checkend", &seconds.to_string()])
            .output()
            .unwrap();
        assert_eq!(
            result.status.success(),
            expected,
            "unexpected validity for {}: {}",
            path.display(),
            String::from_utf8_lossy(&result.stderr)
        );
    }
}

#[test]
fn aie_approval_is_recorded_written_into_configs_and_revocable() {
    use tetra_config::bluestation_bs::{AieApprovalState, parsing};
    use tetra_core::{AieAlg, SecurityClass};
    const CONSENT: &str = "I am licensed to use the selected TETRA encryption algorithms\n";

    let infra = Infra::new();
    infra.init("y\n\nlocalhost\n\n\nn\nn\nn\n");
    let shown = |id: &str| {
        let output = infra.ok(&["show"], "");
        output
            .lines()
            .find(|line| line.starts_with(&format!("    {id}  ")))
            .unwrap()
            .to_string()
    };
    let output = infra.ok(&["add", "bs"], "");
    assert!(output.contains("algorithms enabled for bs01: none"), "{output}");
    assert!(infra.secrets()["nodes"]["bs01"].get("aie").is_none(), "not approved by default");

    assert!(!infra.run(&["approve-aie", "--aie-algs", "TEA1,TEA3"], "yes\n").status.success());
    assert!(infra.secrets()["nodes"]["bs01"].get("aie").is_none());

    let output = infra.ok(&["approve-aie"], &format!("tea3,tea1\n{CONSENT}"));
    assert!(
        output.contains("Algorithms to enable: none (default) or list of supported algorithms (TEA1,TEA2,TEA3) [none]:"),
        "{output}"
    );
    assert!(output.contains("all base stations of this infrastructure (bs01)"), "{output}");
    assert!(output.contains("generate-configs"), "{output}");
    assert!(shown("bs01").ends_with("  (encryption approved: TEA1, TEA3)"));
    assert!(!output.contains("needs a subscriber service"), "{output}");

    // A base station added later carries the approval forward without asking again
    let output = infra.ok(&["add", "bs"], "");
    assert!(output.contains("algorithms enabled for bs02: TEA1, TEA3"), "{output}");
    assert!(shown("bs02").ends_with("  (encryption approved: TEA1, TEA3)"));
    let result = generate_configs(&infra, false);
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
    let path = infra.0.join("bs01/bs.toml");
    let cfg = parsing::from_file(&path).unwrap();
    assert_eq!(cfg.node_id.as_deref(), Some("bs01"));
    assert_eq!(cfg.security.aie_enabled_algs, vec![AieAlg::Tea1, AieAlg::Tea3]);
    assert_eq!(cfg.security.security_class, SecurityClass::Class3);
    assert_eq!(cfg.aie_approval_state(), AieApprovalState::Approved);
    let cfg = parsing::from_file(infra.0.join("bs02/bs.toml")).unwrap();
    assert_eq!(cfg.node_id.as_deref(), Some("bs02"));
    assert_eq!(cfg.security.aie_enabled_algs, vec![AieAlg::Tea1, AieAlg::Tea3]);
    assert_eq!(cfg.security.security_class, SecurityClass::Class3);
    assert_eq!(cfg.aie_approval_state(), AieApprovalState::Approved);
    let bs = fs::read_to_string(infra.0.join("bs02/bs.toml")).unwrap();
    assert!(!bs.contains("cck"), "the CCKs come from the subscriber service");

    // Running it again asks for the algorithms again; it only changes secrets.toml, and
    // generate-configs updates the configs of all base stations after confirmation.
    let before = fs::read(&path).unwrap();
    let output = infra.ok(&["approve-aie"], &format!("TEA3\n{CONSENT}"));
    assert!(output.contains("Run 'infra_helper generate-configs' to update"), "{output}");
    assert_eq!(fs::read(&path).unwrap(), before);
    assert!(generate_configs(&infra, false).status.success());
    assert_eq!(fs::read(&path).unwrap(), before, "kept without confirmation");
    let result = generate_configs(&infra, true);
    let stdout = String::from_utf8_lossy(&result.stdout);
    assert!(stdout.contains("bs01/bs.toml\n") && stdout.contains("bs02/bs.toml\n"), "{stdout}");
    for id in ["bs01", "bs02"] {
        let cfg = parsing::from_file(infra.0.join(id).join("bs.toml")).unwrap();
        assert_eq!(cfg.security.aie_enabled_algs, vec![AieAlg::Tea3]);
        assert_eq!(cfg.security.security_class, SecurityClass::Class3);
        assert_eq!(cfg.aie_approval_state(), AieApprovalState::Approved);
    }

    // Selecting none (the default) revokes the approval everywhere
    infra.ok(&["approve-aie"], "\n");
    assert_eq!(parsing::from_file(&path).unwrap().aie_approval_state(), AieApprovalState::Approved);
    assert!(generate_configs(&infra, true).status.success());
    for id in ["bs01", "bs02"] {
        let cfg = parsing::from_file(infra.0.join(id).join("bs.toml")).unwrap();
        assert_eq!(cfg.aie_approval_state(), AieApprovalState::Missing);
        assert_eq!(cfg.security.security_class, SecurityClass::Class1);
        assert!(infra.secrets()["nodes"][id].get("aie").is_none());
    }
    assert!(infra.secrets().get("aie").is_none());
    let output = infra.ok(&["add", "bs"], "");
    assert!(output.contains("algorithms enabled for bs03: none"), "{output}");

    // Approving again goes into the existing configs with generate-configs
    infra.ok(&["approve-aie"], &format!("TEA3\n{CONSENT}"));
    assert!(generate_configs(&infra, true).status.success());
    let cfg = parsing::from_file(&path).unwrap();
    assert_eq!(cfg.security.security_class, SecurityClass::Class3);
    assert_eq!(cfg.aie_approval_state(), AieApprovalState::Approved);

    // Changing the network identity revokes it
    let output = infra.ok(&["network"], "\n42\n");
    assert!(output.contains("run 'infra_helper approve-aie' again"), "{output}");
    assert_eq!(
        parsing::from_file(&path).unwrap().net.mnc,
        1337,
        "configs are left to generate-configs"
    );
    assert!(infra.ok(&["show"], "").contains("encryption approval revoked"));
    let result = generate_configs(&infra, true);
    assert!(String::from_utf8_lossy(&result.stdout).contains("no longer matches"));
    let cfg = parsing::from_file(&path).unwrap();
    assert_eq!(cfg.net.mnc, 42);
    assert_eq!(cfg.aie_approval_state(), AieApprovalState::Missing);

    // The revoked approval is not carried forward either
    let output = infra.ok(&["add", "bs"], "");
    assert!(output.contains("algorithms enabled for bs04: none"), "{output}");
}

#[test]
fn aie_approval_without_subscriber_service_warns() {
    let infra = Infra::new();
    infra.init("n\nn\nn\nn\n");
    infra.ok(&["add", "bs"], "");
    let output = infra.ok(
        &["approve-aie"],
        "TEA1\nI am licensed to use the selected TETRA encryption algorithms\n",
    );
    assert!(output.contains("Security class 3 needs a subscriber service"), "{output}");
}

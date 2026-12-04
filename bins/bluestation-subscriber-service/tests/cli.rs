use std::fs;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

struct Directory(PathBuf);
impl Drop for Directory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Service(Child);
impl Drop for Service {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn one_config_loads_databases_from_another_working_directory() {
    let directory = Directory(std::env::temp_dir().join(format!(
        "subscriber-cli-{}-{}",
        std::process::id(),
        SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()
    )));
    let configs = directory.0.join("config");
    fs::create_dir_all(&configs).unwrap();
    fs::write(configs.join("subscribers.toml"), "[[record]]\nssi = 1000001\n").unwrap();
    fs::write(configs.join("groups.toml"), "[[group]]\ngssi = 91\nlabel = 'Test'\n").unwrap();
    fs::write(configs.join("keys.toml"), "").unwrap();
    fs::write(
        configs.join("authorized-clients.toml"),
        format!(
            "[[client]]\nusername = 'test'\npassword_hash = '{}'\nnode_type = 'BaseStation'\nauthorizations = ['MsAuthQuery']\n",
            tetra_netcom::hash_password("test-password")
        ),
    )
    .unwrap();
    fs::write(
        configs.join("main.toml"),
        "listen = '127.0.0.1:0'\ndatabase = 'subscribers.toml'\ngroups = 'groups.toml'\nkeys = 'keys.toml'\nauthorized_clients_file = 'authorized-clients.toml'\n",
    )
    .unwrap();
    let log = directory.0.join("service.log");
    let output = fs::File::create(&log).unwrap();
    let mut service = Service(
        Command::new(env!("CARGO_BIN_EXE_bluestation-subscriber-service"))
            .current_dir(&directory.0)
            .arg("config/main.toml")
            .env("RUST_LOG", "info")
            .stdout(Stdio::from(output.try_clone().unwrap()))
            .stderr(Stdio::from(output))
            .spawn()
            .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let text = fs::read_to_string(&log).unwrap();
        if text.contains("listening on") {
            assert!(text.contains("Loaded 1 subscriber record(s)"), "{text}");
            assert!(text.contains("Loaded 1 group(s)"), "{text}");
            assert!(text.contains("Loaded 0 CCK(s)"), "{text}");
            break;
        }
        assert!(service.0.try_wait().unwrap().is_none(), "service exited: {text}");
        assert!(Instant::now() < deadline, "service did not start: {text}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

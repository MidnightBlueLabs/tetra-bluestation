use std::net::TcpListener;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use tetra_netcom::hash_password;
use tetra_netcom::protocols::brew::codec;
use tetra_netcom::protocols::brew::protocol::*;
use tetra_netcom::transports::NetworkTransport;
use tetra_netcom::transports::websocket::{WebSocketTransport, WebSocketTransportConfig};
use uuid::Uuid;

struct Kill(Child);
impl Drop for Kill {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn zz_chain() {
    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let dir = std::env::temp_dir().join(format!("chain-probe-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("core.toml"),
        format!("listen = \"127.0.0.1:{port}\"\nauthorized_clients_file = \"clients.toml\"\n"),
    )
    .unwrap();
    std::fs::write(
        dir.join("clients.toml"),
        format!(
            "[[client]]\nusername = \"1000001\"\npassword_hash = \"{}\"\nlabel = \"bs1\"\nnode_type = \"BaseStation\"\nauthorizations = [\"GroupCall\", \"IndividualCall\", \"Sds\"]\n[[client]]\nusername = \"1000002\"\npassword_hash = \"{}\"\nlabel = \"bs2\"\nnode_type = \"BaseStation\"\nauthorizations = [\"GroupCall\", \"IndividualCall\", \"Sds\"]\n",
            hash_password("a"),
            hash_password("b")
        ),
    )
    .unwrap();
    let log = dir.join("virtual.log");
    std::fs::write(
        dir.join("virtual.toml"),
        format!(
            "debug_log = \"{}\"\nsubscribers = [[123, [91, 983872]]]\n[audio]\noutput_device = \"Discard\"\n\
             [brew]\nhost = \"127.0.0.1\"\nport = {port}\ntls = false\nusername = \"1000002\"\npassword = \"b\"\n",
            log.display()
        ),
    )
    .unwrap();

    let _core = Kill(
        Command::new(env!("CARGO_BIN_EXE_bluestation-network-core"))
            .args([
                dir.join("core.toml").to_str().unwrap(),
                "-b",
                dir.join("clients.toml").to_str().unwrap(),
            ])
            .stderr(Stdio::null())
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    );
    std::thread::sleep(Duration::from_millis(500));
    let _virt = Kill(
        Command::new("target/debug/bluestation-bs-virtual")
            .current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
            .arg(dir.join("virtual.toml"))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    std::thread::sleep(Duration::from_secs(3));

    let mut bs1 = WebSocketTransport::new(WebSocketTransportConfig {
        host: "127.0.0.1".into(),
        port,
        use_tls: false,
        digest_auth_credentials: None,
        endpoint_path: BREW_ENDPOINT_PATH.into(),
        subprotocol: Some(BREW_SUBPROTOCOL.into()),
        user_agent: "probe".into(),
        extra_headers: vec![],
        heartbeat_interval: Duration::from_secs(10),
        heartbeat_timeout: Duration::from_secs(30),
        custom_root_certs: None,
        basic_auth_credentials: Some(("1000001".into(), "a".to_string().into())),
    });
    bs1.connect().unwrap();
    bs1.send(&codec::build_subscriber_register(2041458, &[])).unwrap();
    bs1.send(&codec::build_subscriber_affiliate(2041458, &[983872])).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    let talk = Uuid::new_v4();
    bs1.send(&codec::build_group_tx(&talk, 2041458, 983872, 0, 0)).unwrap();
    let start = Instant::now();
    let mut n = 0;
    while start.elapsed() < Duration::from_secs(2) {
        let mut ste = vec![0x55u8; 36];
        ste[0] = 0;
        bs1.send(&codec::build_voice_frame(&talk, 288, &ste)).unwrap();
        bs1.receive();
        n += 1;
        std::thread::sleep(Duration::from_millis(57));
    }
    bs1.send(&codec::build_group_idle(&talk, 0)).unwrap();
    std::thread::sleep(Duration::from_secs(1));

    let text = std::fs::read_to_string(&log).unwrap_or_default();
    let count = |pat: &str| text.lines().filter(|l| l.contains(pat)).count();
    println!(
        "PROBE sent={n} new_call={} to_umac={} too_short={} not_found={} jitter_warn={}",
        count("starting NEW network call"),
        count("TmdSap: Brew -> Umac"),
        count("too short"),
        count("not found for"),
        count("jitter"),
    );
    for l in text.lines().filter(|l| l.contains("WARN") || l.contains("ERROR")).take(10) {
        println!("PROBE log: {l}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

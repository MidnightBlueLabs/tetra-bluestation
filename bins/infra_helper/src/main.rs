//! Offline provisioning for BlueStation service connections.

use std::io::{self, Write};
use std::path::PathBuf;

use clap::{Parser, Subcommand, ValueEnum};
use tetra_netcom::hash_password;

mod aie;
mod bootstrap;
mod certificates;
mod configs;
mod infra;
mod network;
mod radio;

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(Parser)]
#[command(about = "BlueStation infrastructure helper")]
struct Args {
    /// Directory holding secrets.toml (default: $BLUESTATION_INFRA_DIR or ./my_infra).
    #[arg(short = 'd', global = true)]
    directory: Option<PathBuf>,

    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Generate the CA and choose the infrastructure services.
    Init,
    /// Set or change the network settings shared by all base stations: MCC/MNC, frequency band,
    /// carrier offset, duplex spacing and reverse operation. Updates existing base station configs.
    Network,
    /// Add one node: a base station (SDR and main carrier) or a server, with its service credentials.
    Add {
        /// What to add.
        #[arg(value_enum)]
        kind: infra::NodeType,
    },
    /// Remove a node with its keys and credentials, and delete its config folder (asks first).
    Remove {
        /// Node ID, as listed by 'show'.
        id: String,
    },
    /// Approve air interface encryption (TEA) for all base stations, also those added later: shows
    /// the notice, asks for confirmation, and records the approval in secrets.toml. Run
    /// generate-configs afterwards to write it into the configs.
    #[command(name = "approve-aie")]
    ApproveAie {
        /// Algorithms to approve and enable, e.g. TEA1,TEA3 (default: as approved before, or asked).
        #[arg(long, value_delimiter = ',')]
        aie_algs: Option<Vec<String>>,
    },
    /// Create or update per-node configs, CA certificates and server keys, writing only what changed.
    /// Asks before overwriting an existing main config.
    #[command(name = "generate-configs")]
    GenerateConfigs {
        /// Directory containing the per-service example config folders.
        #[arg(long, default_value = "./example_configs")]
        example_config: PathBuf,
    },
    /// List nodes without printing secrets.
    Show,
    /// Read username and password from stdin and print a salted Argon2 credential.
    #[command(name = "generate-credential")]
    GenerateCredential {
        /// Output a `username:hash` line (control dashboard users) or an authorized clients `[[client]]` entry.
        #[arg(long, value_enum, default_value = "line")]
        format: CredentialFormat,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum CredentialFormat {
    Line,
    Client,
}

fn main() {
    if let Err(error) = run() {
        eprintln!("[!] {error}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let args = Args::parse();
    infra::install_exit_handler()?;
    if let Command::GenerateCredential { format } = args.command {
        return generate_credential(format);
    }
    let directory = args
        .directory
        .or_else(|| {
            std::env::var_os("BLUESTATION_INFRA_DIR")
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
        })
        .unwrap_or_else(|| PathBuf::from("./my_infra"));
    println!("[*] BlueStation infrastructure helper");
    match args.command {
        Command::Init => infra::init(&directory),
        Command::Network => network::configure(&directory),
        Command::Add { kind } => infra::add(&directory, kind),
        Command::Remove { id } => infra::remove(&directory, &id),
        Command::ApproveAie { aie_algs } => aie::approve(&directory, aie_algs),
        Command::Show => infra::show(&directory),
        Command::GenerateConfigs { example_config } => configs::generate(&directory, &example_config),
        Command::GenerateCredential { .. } => unreachable!(),
    }
}

fn ask(prompt: &str, default: &str) -> Result<String> {
    let reply = read_reply(prompt)?;
    let reply = reply.trim();
    Ok(if reply.is_empty() { default } else { reply }.to_string())
}

fn ask_number(label: &str, default: i64, minimum: i64, maximum: i64) -> Result<i64> {
    loop {
        let reply = ask(&format!("{label} [{default}]:"), &default.to_string())?;
        if let Ok(value) = reply.parse::<i64>()
            && (minimum..=maximum).contains(&value)
        {
            return Ok(value);
        }
        println!("[i] Enter an integer from {minimum} to {maximum}.");
    }
}

fn read_reply(prompt: &str) -> Result<String> {
    print!("[?] {prompt} ");
    io::stdout().flush()?;
    let mut reply = String::new();
    if io::stdin().read_line(&mut reply)? == 0 {
        println!();
    }
    // Strip the input line ending while preserving spaces in passwords.
    if reply.ends_with('\n') {
        reply.pop();
        if reply.ends_with('\r') {
            reply.pop();
        }
    }
    Ok(reply)
}

fn ask_yes_no(prompt: &str) -> Result<bool> {
    ask_yes_no_default(prompt, true)
}

fn ask_yes_no_default(prompt: &str, default: bool) -> Result<bool> {
    let (choices, default) = if default { ("[Y/n]", "y") } else { ("[y/N]", "n") };
    loop {
        match ask(&format!("{prompt} {choices}:"), default)?.to_ascii_lowercase().as_str() {
            "y" | "yes" => return Ok(true),
            "n" | "no" => return Ok(false),
            _ => println!("[i] Enter yes or no."),
        }
    }
}

fn generate_credential(format: CredentialFormat) -> Result<()> {
    let read = |prompt| -> Result<String> {
        eprint!("{prompt}: ");
        io::stderr().flush()?;
        let mut line = String::new();
        io::stdin().read_line(&mut line)?;
        Ok(line.trim().to_string())
    };
    let username = read("Username")?;
    if username.is_empty() || username.contains(':') {
        return Err("Username must be non-empty and must not contain ':'".into());
    }
    let password = read("Password")?;
    if password.is_empty() {
        return Err("Password must be non-empty".into());
    }
    let hash = hash_password(&password);
    match format {
        CredentialFormat::Line => println!("{username}:{hash}"),
        CredentialFormat::Client => {
            let username = toml::Value::String(username);
            let hash = toml::Value::String(hash);
            println!("[[client]]\nusername = {username}\npassword_hash = {hash}\nnode_type = \"BaseStation\"\nauthorizations = []");
            eprintln!("Set node_type, and the authorizations the server grants this client.");
        }
    }
    Ok(())
}

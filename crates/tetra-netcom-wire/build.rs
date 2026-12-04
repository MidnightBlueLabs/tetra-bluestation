//! Locks the Netcom wire format to the protocol version recorded in `wire.lock`.
//!
//! Hashes the token streams of all files in `src/wire/`, without comments and doc
//! attributes and with imports as a sorted set, so that formatting (including rustfmt's
//! import reordering) and documentation do not count. Fails the build unless the hash
//! matches the last entry of `wire.lock`.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::{env, fs};

use proc_macro2::{Delimiter, Spacing, TokenStream, TokenTree};
use sha2::{Digest, Sha256};

const WIRE_DIR: &str = "src/wire";
const LOCK_FILE: &str = "wire.lock";
const SUBPROTOCOL_PREFIX: &str = "bluestation-netcom-v";
const SUBPROTOCOL_HASH_CHARS: usize = 8;

fn main() {
    let root = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    println!("cargo:rerun-if-changed={WIRE_DIR}");
    println!("cargo:rerun-if-changed={LOCK_FILE}");

    let hash = wire_hash(&root.join(WIRE_DIR));
    let history = read_lock(&root.join(LOCK_FILE));

    let Some((version, locked)) = history.last() else {
        fail(&format!(
            "{LOCK_FILE} has no entries. Record the wire format as:\n\"0.1\" = \"{hash}\""
        ));
    };
    if *locked != hash {
        let next = next_version(version);
        let known = history.iter().find(|(_, h)| *h == hash).map(|(v, _)| v);
        let hint = match known {
            Some(v) => format!("It equals the earlier version {v}, but versions are never reused: record it as a new one."),
            None => "Protocol versions are not backwards compatible: peers only talk to the exact same version.".to_string(),
        };
        fail(&format!(
            "The Netcom wire format in {WIRE_DIR}/ changed, but {LOCK_FILE} still locks version {version}.\n\
             {hint}\n\
             If the change is intended, append this line to crates/tetra-netcom-wire/{LOCK_FILE}:\n\
             \"{next}\" = \"{hash}\"\n\
             and regenerate the golden samples: NETCOM_GOLDEN_UPDATE=1 cargo test -p tetra-netcom-wire"
        ));
    }

    println!("cargo:rustc-env=NETCOM_WIRE_VERSION={version}");
    println!("cargo:rustc-env=NETCOM_WIRE_HASH={hash}");
    println!(
        "cargo:rustc-env=NETCOM_SUBPROTOCOL={SUBPROTOCOL_PREFIX}{version}-{}",
        &hash[..SUBPROTOCOL_HASH_CHARS]
    );
}

fn fail(msg: &str) -> ! {
    eprintln!("\nerror: {msg}\n");
    std::process::exit(1);
}

/// SHA-256 over the relative path and normalized token stream of every file, in path order.
fn wire_hash(dir: &Path) -> String {
    let mut files = Vec::new();
    collect_files(dir, &mut files);
    files.sort();

    let mut hasher = Sha256::new();
    for path in &files {
        let rel = path.strip_prefix(dir).unwrap().to_string_lossy().replace('\\', "/");
        if !rel.ends_with(".rs") {
            fail(&format!("{WIRE_DIR}/{rel}: only Rust sources may live in the wire folder"));
        }
        let source = fs::read_to_string(path).unwrap_or_else(|e| fail(&format!("{WIRE_DIR}/{rel}: {e}")));
        let tokens = TokenStream::from_str(&source).unwrap_or_else(|e| fail(&format!("{WIRE_DIR}/{rel}: {e}")));
        let normalized = normalize_file(tokens, &rel);
        hasher.update(rel.as_bytes());
        hasher.update([0]);
        hasher.update(normalized.as_bytes());
        hasher.update([0]);
    }
    hasher.finalize().iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

fn collect_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let entries = fs::read_dir(dir).unwrap_or_else(|e| fail(&format!("{}: {e}", dir.display())));
    for entry in entries {
        let path = entry.unwrap().path();
        if path.is_dir() {
            collect_files(&path, out);
        } else {
            out.push(path);
        }
    }
}

/// The file's `use` items as a sorted set of single import paths, followed by the rest of its
/// tokens, so that the order of imports does not count.
fn normalize_file(stream: TokenStream, file: &str) -> String {
    let tokens: Vec<TokenTree> = stream.into_iter().collect();
    let mut imports = BTreeSet::new();
    let mut rest = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        if let Some(end) = use_item_end(&tokens, i) {
            import_paths(&tokens[i..end], &mut imports);
            i = end + 1;
        } else {
            rest.push(tokens[i].clone());
            i += 1;
        }
    }
    let mut out = String::new();
    for path in &imports {
        out.push_str(path);
        out.push('\n');
    }
    normalize(rest.into_iter().collect(), file, &mut out);
    out
}

/// If a `use` item (optionally `pub` or `pub(..)`) starts at `i`, the index of its `;`.
fn use_item_end(tokens: &[TokenTree], i: usize) -> Option<usize> {
    let is_ident = |j: usize, name: &str| matches!(tokens.get(j), Some(TokenTree::Ident(id)) if id == name);
    let mut j = i;
    if is_ident(j, "pub") {
        j += 1;
        if matches!(tokens.get(j), Some(TokenTree::Group(g)) if g.delimiter() == Delimiter::Parenthesis) {
            j += 1;
        }
    }
    if !is_ident(j, "use") {
        return None;
    }
    (j..tokens.len()).find(|&k| matches!(&tokens[k], TokenTree::Punct(p) if p.as_char() == ';'))
}

/// Expands a `use` item without its `;` into one path per imported name, e.g.
/// `use a::{b, c::d}` into `use a::b` and `use a::c::d`.
fn import_paths(item: &[TokenTree], out: &mut BTreeSet<String>) {
    let at = item.iter().position(|t| matches!(t, TokenTree::Ident(id) if id == "use")).unwrap();
    let mut prefix = String::new();
    normalize(item[..at].iter().cloned().collect(), "", &mut prefix);
    prefix.push_str("use ");
    expand_use_tree(&item[at + 1..], prefix, out);
}

fn expand_use_tree(tree: &[TokenTree], mut path: String, out: &mut BTreeSet<String>) {
    for tt in tree {
        match tt {
            TokenTree::Group(g) if g.delimiter() == Delimiter::Brace => {
                let inner: Vec<TokenTree> = g.stream().into_iter().collect();
                for subtree in inner.split(|t| matches!(t, TokenTree::Punct(p) if p.as_char() == ',')) {
                    if !subtree.is_empty() {
                        expand_use_tree(subtree, path.clone(), out);
                    }
                }
                return;
            }
            other => {
                let _ = write!(path, "{other} ");
            }
        }
    }
    out.insert(path);
}

/// Writes the tokens with doc attributes left out (the lexer already drops comments).
/// Rejects conditional compilation, which would let the format depend on features.
fn normalize(stream: TokenStream, file: &str, out: &mut String) {
    let tokens: Vec<TokenTree> = stream.into_iter().collect();
    let mut i = 0;
    while i < tokens.len() {
        if let Some(end) = attribute_end(&tokens, i) {
            let TokenTree::Group(attr) = &tokens[end] else { unreachable!() };
            match attr.stream().into_iter().next() {
                Some(TokenTree::Ident(name)) if name == "doc" => {
                    i = end + 1;
                    continue;
                }
                Some(TokenTree::Ident(name)) if name == "cfg" || name == "cfg_attr" => {
                    fail(&format!("{WIRE_DIR}/{file}: #[{name}] is not allowed in the wire format"));
                }
                _ => {}
            }
        }
        match &tokens[i] {
            TokenTree::Group(group) => {
                let (open, close) = match group.delimiter() {
                    Delimiter::Parenthesis => ("(", ")"),
                    Delimiter::Brace => ("{", "}"),
                    Delimiter::Bracket => ("[", "]"),
                    Delimiter::None => ("", ""),
                };
                out.push_str(open);
                normalize(group.stream(), file, out);
                out.push_str(close);
                out.push(' ');
            }
            TokenTree::Punct(punct) => {
                out.push(punct.as_char());
                if punct.spacing() == Spacing::Alone {
                    out.push(' ');
                }
            }
            TokenTree::Ident(ident) => {
                let _ = write!(out, "{ident} ");
            }
            TokenTree::Literal(literal) => {
                let _ = write!(out, "{literal} ");
            }
        }
        i += 1;
    }
}

/// If an attribute (`#[..]` or `#![..]`) starts at `i`, the index of its bracket group.
fn attribute_end(tokens: &[TokenTree], i: usize) -> Option<usize> {
    let is_punct = |j: usize, c: char| matches!(tokens.get(j), Some(TokenTree::Punct(p)) if p.as_char() == c);
    if !is_punct(i, '#') {
        return None;
    }
    let j = if is_punct(i + 1, '!') { i + 2 } else { i + 1 };
    match tokens.get(j) {
        Some(TokenTree::Group(g)) if g.delimiter() == Delimiter::Bracket => Some(j),
        _ => None,
    }
}

/// Parses `"<major>.<minor>" = "<sha256 hex>"` lines, checking that versions increase.
fn read_lock(path: &Path) -> Vec<(String, String)> {
    let text = fs::read_to_string(path).unwrap_or_else(|e| fail(&format!("{LOCK_FILE}: {e}")));
    let mut history: Vec<(String, String)> = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let bad = |why: &str| -> ! { fail(&format!("{LOCK_FILE}:{}: {why}: {line}", n + 1)) };
        let Some((version, hash)) = line.split_once('=') else {
            bad("expected \"<major>.<minor>\" = \"<sha256>\"");
        };
        let unquote = |s: &str| s.trim().strip_prefix('"').and_then(|s| s.strip_suffix('"')).map(str::to_string);
        let (Some(version), Some(hash)) = (unquote(version), unquote(hash)) else {
            bad("version and hash must be quoted");
        };
        let Some(parsed) = parse_version(&version) else {
            bad("version must be <major>.<minor>");
        };
        if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
            bad("hash must be 64 lowercase hex digits");
        }
        if let Some((prev, _)) = history.last()
            && parse_version(prev).unwrap() >= parsed
        {
            bad("versions must increase");
        }
        history.push((version, hash));
    }
    history
}

fn parse_version(version: &str) -> Option<(u32, u32)> {
    let (major, minor) = version.split_once('.')?;
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    (digits(major) && digits(minor)).then(|| (major.parse().unwrap(), minor.parse().unwrap()))
}

fn next_version(version: &str) -> String {
    let (major, minor) = parse_version(version).unwrap();
    format!("{major}.{}", minor + 1)
}

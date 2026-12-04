//! Embeds every theme folder under `themes/` in the binary. The generated table is validated at
//! runtime like a theme loaded from disk (see `src/frontends/web/theme.rs`).

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

fn collect(root: &Path, dir: &Path, files: &mut Vec<(String, PathBuf)>) {
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", dir.display()))
        .map(|e| e.unwrap().path())
        .collect();
    entries.sort();
    for path in entries {
        let name = path.file_name().unwrap().to_str().expect("theme file names must be UTF-8");
        if name.starts_with('.') {
            continue;
        }
        if path.is_dir() {
            collect(root, &path, files);
        } else {
            let rel = path.strip_prefix(root).unwrap();
            let rel: Vec<&str> = rel.components().map(|c| c.as_os_str().to_str().unwrap()).collect();
            files.push((rel.join("/"), path));
        }
    }
}

fn main() {
    let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let themes = manifest_dir.join("themes");
    println!("cargo:rerun-if-changed={}", themes.display());

    let mut out = String::from("pub static BUILTIN_THEMES: &[BuiltinTheme] = &[\n");
    if themes.is_dir() {
        let mut dirs: Vec<_> = std::fs::read_dir(&themes)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.is_dir() && !p.file_name().unwrap().to_string_lossy().starts_with('.'))
            .collect();
        dirs.sort();
        for dir in dirs {
            let name = dir.file_name().unwrap().to_str().expect("theme folder names must be UTF-8");
            let mut files = Vec::new();
            collect(&dir, &dir, &mut files);
            writeln!(out, "    BuiltinTheme {{ dir: {name:?}, files: &[").unwrap();
            for (rel, path) in files {
                writeln!(out, "        ({rel:?}, include_bytes!({:?})),", path.to_str().unwrap()).unwrap();
            }
            writeln!(out, "    ] }},").unwrap();
        }
    }
    out.push_str("];\n");
    let dest = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("builtin_themes.rs");
    std::fs::write(dest, out).unwrap();
}

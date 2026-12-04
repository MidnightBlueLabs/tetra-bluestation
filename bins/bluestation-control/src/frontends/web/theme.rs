//! Dashboard themes. A theme is a folder with a `theme.toml` manifest, stylesheets, and static
//! files such as fonts and images; never scripts or markup. Themes are compiled in from
//! `themes/` (see `build.rs`), or found at startup in `[web] themes_dir`, where a theme overrides
//! a built-in theme of the same name. The selected theme is validated and held in memory, so
//! serving it never touches the filesystem.

use std::path::{Path, PathBuf};

use axum::body::Bytes;
use serde::Deserialize;

use crate::config::is_valid_theme_name;

/// URL prefix the files of the selected theme are served under.
pub const URL_PREFIX: &str = "/theme/";
const MANIFEST: &str = "theme.toml";
const MAX_FILE_BYTES: u64 = 2 * 1024 * 1024;
const MAX_THEME_BYTES: u64 = 8 * 1024 * 1024;
const MAX_FILES: usize = 256;
const MAX_DEPTH: usize = 4;

pub struct BuiltinTheme {
    dir: &'static str,
    files: &'static [(&'static str, &'static [u8])],
}

include!(concat!(env!("OUT_DIR"), "/builtin_themes.rs"));

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ColorScheme {
    Light,
    Dark,
}

impl ColorScheme {
    fn as_str(self) -> &'static str {
        match self {
            ColorScheme::Light => "light",
            ColorScheme::Dark => "dark",
        }
    }
}

/// `theme.toml`
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    /// Must equal the folder name.
    pub name: String,
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub author: String,
    pub color_scheme: ColorScheme,
    /// Loaded in order, after the shared `base.css`.
    pub stylesheets: Vec<String>,
    /// Brand mark in the top bar and on the sign-in page.
    pub logo: Option<String>,
    pub favicon: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    BuiltIn,
    Disk(PathBuf),
}

impl std::fmt::Display for Source {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Source::BuiltIn => f.write_str("built-in"),
            Source::Disk(path) => write!(f, "{}", path.display()),
        }
    }
}

/// A file of the theme, served at `URL_PREFIX` + its path within the theme.
#[derive(Clone)]
pub struct ThemeFile {
    pub url: String,
    pub content_type: &'static str,
    pub body: Bytes,
}

pub struct Theme {
    pub manifest: Manifest,
    pub source: Source,
    /// Also a built-in theme of this name exists, which this one replaces.
    pub overrides_builtin: bool,
    pub files: Vec<ThemeFile>,
}

enum Kind {
    Manifest,
    Served(&'static str),
    /// Licence texts and notes: allowed in a theme folder, never served.
    Document,
}

fn kind(path: &str) -> Result<Kind, String> {
    if path == MANIFEST {
        return Ok(Kind::Manifest);
    }
    let ext = path.rsplit_once('.').map(|(_, ext)| ext.to_ascii_lowercase()).unwrap_or_default();
    Ok(match ext.as_str() {
        "css" => Kind::Served("text/css; charset=utf-8"),
        "woff2" => Kind::Served("font/woff2"),
        "woff" => Kind::Served("font/woff"),
        "svg" => Kind::Served("image/svg+xml"),
        "png" => Kind::Served("image/png"),
        "jpg" | "jpeg" => Kind::Served("image/jpeg"),
        "webp" => Kind::Served("image/webp"),
        "ico" => Kind::Served("image/x-icon"),
        "txt" | "md" => Kind::Document,
        _ => return Err(format!("'{path}': file type not allowed in a theme")),
    })
}

/// Theme paths become URLs and HTML attributes, so they are restricted to plain characters.
fn check_path(path: &str) -> Result<(), String> {
    let segments: Vec<&str> = path.split('/').collect();
    let plain = |s: &str| !s.is_empty() && !s.starts_with('.') && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b));
    if segments.len() > MAX_DEPTH || !segments.iter().all(|s| plain(s)) {
        return Err(format!(
            "'{path}': theme file names may only use letters, digits, '.', '_' and '-', at most {MAX_DEPTH} levels deep"
        ));
    }
    Ok(())
}

impl Theme {
    /// Validate a theme from the files of its folder, as (path within the folder, content).
    fn from_files(dir: &str, source: Source, files: Vec<(String, Bytes)>) -> Result<Self, String> {
        if !is_valid_theme_name(dir) {
            return Err(format!("'{dir}' is not a valid theme name (lowercase letters, digits and '-')"));
        }
        if files.len() > MAX_FILES {
            return Err(format!("more than {MAX_FILES} files"));
        }
        let total: u64 = files.iter().map(|(_, body)| body.len() as u64).sum();
        if total > MAX_THEME_BYTES {
            return Err(format!("larger than {} MiB in total", MAX_THEME_BYTES >> 20));
        }
        let mut manifest = None;
        let mut served = Vec::new();
        for (path, body) in files {
            check_path(&path)?;
            if body.len() as u64 > MAX_FILE_BYTES {
                return Err(format!("'{path}' is larger than {} MiB", MAX_FILE_BYTES >> 20));
            }
            match kind(&path)? {
                Kind::Manifest => {
                    let text = std::str::from_utf8(&body).map_err(|_| format!("{MANIFEST} is not UTF-8"))?;
                    manifest = Some(toml::from_str::<Manifest>(text).map_err(|e| format!("{MANIFEST}: {e}"))?);
                }
                Kind::Served(content_type) => served.push(ThemeFile {
                    url: format!("{URL_PREFIX}{path}"),
                    content_type,
                    body,
                }),
                Kind::Document => {}
            }
        }
        let manifest = manifest.ok_or_else(|| format!("no {MANIFEST}"))?;
        if manifest.name != dir {
            return Err(format!("{MANIFEST} names the theme '{}', but its folder is '{dir}'", manifest.name));
        }
        if manifest.title.trim().is_empty() {
            return Err(format!("{MANIFEST}: 'title' must not be empty"));
        }
        if manifest.stylesheets.is_empty() {
            return Err(format!("{MANIFEST}: 'stylesheets' must name at least one stylesheet"));
        }
        let theme = Theme {
            manifest,
            source,
            overrides_builtin: false,
            files: served,
        };
        for sheet in &theme.manifest.stylesheets {
            theme.require(sheet, "stylesheet", |t| t.starts_with("text/css"))?;
        }
        for (field, image) in [("logo", &theme.manifest.logo), ("favicon", &theme.manifest.favicon)] {
            if let Some(image) = image {
                theme.require(image, field, |t| t.starts_with("image/"))?;
            }
        }
        Ok(theme)
    }

    fn file(&self, path: &str) -> Option<&ThemeFile> {
        self.files.iter().find(|f| f.url.strip_prefix(URL_PREFIX) == Some(path))
    }

    fn require(&self, path: &str, what: &str, accept: impl Fn(&str) -> bool) -> Result<(), String> {
        match self.file(path) {
            Some(file) if accept(file.content_type) => Ok(()),
            Some(_) => Err(format!("{MANIFEST}: {what} '{path}' has the wrong file type")),
            None => Err(format!("{MANIFEST}: {what} '{path}' is not in the theme")),
        }
    }

    fn url(path: &str) -> String {
        format!("{URL_PREFIX}{path}")
    }

    /// `<head>` additions: colour scheme, favicon and the theme's stylesheets.
    pub fn head_html(&self) -> String {
        let m = &self.manifest;
        let mut html = format!(r#"<meta name="color-scheme" content="{}">"#, m.color_scheme.as_str());
        if let Some(favicon) = &m.favicon {
            html.push_str(&format!(r#"<link rel="icon" href="{}">"#, Self::url(favicon)));
        }
        for sheet in &m.stylesheets {
            html.push_str(&format!(r#"<link rel="stylesheet" href="{}">"#, Self::url(sheet)));
        }
        html
    }

    /// The brand mark, or nothing.
    pub fn logo_html(&self) -> String {
        self.manifest
            .logo
            .as_ref()
            .map(|logo| format!(r#"<img class="brand-logo" src="{}" alt="">"#, Self::url(logo)))
            .unwrap_or_default()
    }
}

fn builtin(name: &str) -> Option<Result<Theme, String>> {
    BUILTIN_THEMES.iter().find(|t| t.dir == name).map(|t| {
        let files = t
            .files
            .iter()
            .map(|(path, body)| (path.to_string(), Bytes::from_static(body)))
            .collect();
        Theme::from_files(t.dir, Source::BuiltIn, files)
    })
}

fn read_dir_files(root: &Path, dir: &Path, depth: usize, files: &mut Vec<(String, Bytes)>, total: &mut u64) -> Result<(), String> {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
        .map_err(|e| format!("cannot read '{}': {e}", dir.display()))?
        .map(|e| e.map(|e| e.path()).map_err(|e| e.to_string()))
        .collect::<Result<_, _>>()?;
    entries.sort();
    for path in entries {
        let rel = path.strip_prefix(root).unwrap_or(&path);
        let rel = rel
            .components()
            .map(|c| c.as_os_str().to_str())
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| format!("'{}': file names must be UTF-8", path.display()))?
            .join("/");
        if path.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.')) {
            continue;
        }
        // Not followed: a link could publish any readable file outside the theme.
        let meta = std::fs::symlink_metadata(&path).map_err(|e| format!("'{}': {e}", path.display()))?;
        if meta.is_symlink() {
            return Err(format!("'{rel}': symbolic links are not allowed in a theme"));
        }
        if meta.is_dir() {
            if depth + 1 >= MAX_DEPTH {
                return Err(format!("'{rel}': folders nested too deep"));
            }
            read_dir_files(root, &path, depth + 1, files, total)?;
            continue;
        }
        if !meta.is_file() {
            return Err(format!("'{rel}' is not a regular file"));
        }
        // Checked before reading, so an oversized file is never loaded.
        if meta.len() > MAX_FILE_BYTES {
            return Err(format!("'{rel}' is larger than {} MiB", MAX_FILE_BYTES >> 20));
        }
        *total += meta.len();
        if *total > MAX_THEME_BYTES || files.len() >= MAX_FILES {
            return Err(format!("larger than {} MiB or {MAX_FILES} files", MAX_THEME_BYTES >> 20));
        }
        let body = std::fs::read(&path).map_err(|e| format!("'{}': {e}", path.display()))?;
        files.push((rel, Bytes::from(body)));
    }
    Ok(())
}

fn load_dir(name: &str, dir: &Path) -> Result<Theme, String> {
    let mut files = Vec::new();
    read_dir_files(dir, dir, 0, &mut files, &mut 0)?;
    let mut theme = Theme::from_files(name, Source::Disk(dir.to_path_buf()), files)?;
    theme.overrides_builtin = BUILTIN_THEMES.iter().any(|t| t.dir == name);
    Ok(theme)
}

fn check_themes_dir(dir: &Path) -> Result<(), String> {
    if dir.is_dir() {
        Ok(())
    } else {
        Err(format!("themes_dir '{}' is not a directory", dir.display()))
    }
}

/// Every theme name available: built in, or a folder with a manifest in `themes_dir`.
fn names(themes_dir: Option<&Path>) -> Result<Vec<String>, String> {
    let mut names: Vec<String> = BUILTIN_THEMES.iter().map(|t| t.dir.to_string()).collect();
    if let Some(dir) = themes_dir {
        check_themes_dir(dir)?;
        for entry in std::fs::read_dir(dir).map_err(|e| format!("cannot read '{}': {e}", dir.display()))? {
            let path = entry.map_err(|e| e.to_string())?.path();
            if path.join(MANIFEST).is_file() {
                names.push(path.file_name().unwrap_or_default().to_string_lossy().into_owned());
            }
        }
    }
    names.sort();
    names.dedup();
    Ok(names)
}

/// Load the theme `name`: from `themes_dir` if it has it, else the built-in theme.
pub fn load(name: &str, themes_dir: Option<&Path>) -> Result<Theme, String> {
    if !is_valid_theme_name(name) {
        return Err(format!("'{name}' is not a valid theme name (lowercase letters, digits and '-')"));
    }
    if let Some(dir) = themes_dir {
        check_themes_dir(dir)?;
        let candidate = dir.join(name);
        if candidate.join(MANIFEST).is_file() {
            return load_dir(name, &candidate).map_err(|e| format!("theme '{name}' in '{}': {e}", candidate.display()));
        }
    }
    match builtin(name) {
        Some(theme) => theme.map_err(|e| format!("built-in theme '{name}': {e}")),
        None => Err(format!("unknown theme '{name}'; available: {}", names(themes_dir)?.join(", "))),
    }
}

/// A theme by name, loaded, or with the reason it cannot be.
pub type Listed = (String, Result<Theme, String>);

/// Every available theme.
pub fn list(themes_dir: Option<&Path>) -> Result<Vec<Listed>, String> {
    Ok(names(themes_dir)?
        .into_iter()
        .map(|name| {
            let theme = load(&name, themes_dir);
            (name, theme)
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::DEFAULT_THEME;

    fn temp_dir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("control-themes-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        dir
    }

    fn write_theme(root: &Path, name: &str, manifest: &str, files: &[(&str, &[u8])]) {
        let dir = root.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(MANIFEST), manifest).unwrap();
        for (path, body) in files {
            let path = dir.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, body).unwrap();
        }
    }

    fn manifest(name: &str) -> String {
        format!("name = \"{name}\"\ntitle = \"T\"\ncolor_scheme = \"light\"\nstylesheets = [\"theme.css\"]\n")
    }

    fn files(list: &[(&str, &str)]) -> Vec<(String, Bytes)> {
        list.iter().map(|(p, b)| (p.to_string(), Bytes::from(b.to_string()))).collect()
    }

    #[test]
    fn every_builtin_theme_is_valid() {
        assert!(BUILTIN_THEMES.iter().any(|t| t.dir == DEFAULT_THEME));
        for t in BUILTIN_THEMES {
            let theme = builtin(t.dir)
                .unwrap()
                .unwrap_or_else(|e| panic!("built-in theme '{}': {e}", t.dir));
            assert_eq!(theme.source, Source::BuiltIn);
        }
    }

    #[test]
    fn invalid_themes_are_rejected() {
        let check = |name: &str, list: &[(&str, &str)]| Theme::from_files(name, Source::BuiltIn, files(list));
        let m = manifest("t");
        assert!(check("t", &[("theme.toml", &m), ("theme.css", "")]).is_ok());
        assert!(check("t", &[("theme.css", "")]).is_err(), "no manifest");
        assert!(
            check("other", &[("theme.toml", &m), ("theme.css", "")]).is_err(),
            "name is not the folder"
        );
        assert!(check("t", &[("theme.toml", &m)]).is_err(), "missing stylesheet");
        assert!(
            check("t", &[("theme.toml", &m), ("theme.css", ""), ("app.js", "")]).is_err(),
            "no scripts"
        );
        assert!(
            check("t", &[("theme.toml", &m), ("theme.css", ""), ("page.html", "")]).is_err(),
            "no markup"
        );
        assert!(
            check("t", &[("theme.toml", &m), ("theme.css", ""), ("a b.png", "")]).is_err(),
            "plain names only"
        );
        assert!(check("t", &[("theme.toml", &m), ("theme.css", ""), ("x/../y.png", "")]).is_err());
        let logo = format!("{m}logo = \"theme.css\"\n");
        assert!(
            check("t", &[("theme.toml", &logo), ("theme.css", "")]).is_err(),
            "logo must be an image"
        );
        let unknown = format!("{m}script = \"x.js\"\n");
        assert!(
            check("t", &[("theme.toml", &unknown), ("theme.css", "")]).is_err(),
            "unknown manifest field"
        );
        let big = "x".repeat(MAX_FILE_BYTES as usize + 1);
        assert!(check("t", &[("theme.toml", &m), ("theme.css", &big)]).is_err(), "oversized file");

        let theme = check("t", &[("theme.toml", &m), ("theme.css", ""), ("fonts/OFL.txt", "")]).unwrap();
        let urls: Vec<&str> = theme.files.iter().map(|f| f.url.as_str()).collect();
        assert_eq!(urls, ["/theme/theme.css"], "the manifest and documents are not served");
    }

    #[test]
    fn disk_themes_are_found_and_override_builtin_ones() {
        let root = temp_dir();
        write_theme(
            &root,
            "custom",
            &manifest("custom"),
            &[("theme.css", b"a{}"), ("img/x.png", b"png")],
        );
        write_theme(&root, DEFAULT_THEME, &manifest(DEFAULT_THEME), &[("theme.css", b"b{}")]);
        write_theme(&root, "broken", &manifest("other"), &[("theme.css", b"")]);

        let custom = load("custom", Some(&root)).unwrap();
        assert_eq!(custom.source, Source::Disk(root.join("custom")));
        assert!(!custom.overrides_builtin);
        assert!(
            custom
                .files
                .iter()
                .any(|f| f.url == "/theme/img/x.png" && f.content_type == "image/png")
        );

        let overridden = load(DEFAULT_THEME, Some(&root)).unwrap();
        assert!(overridden.overrides_builtin);
        assert_eq!(&overridden.files[0].body[..], b"b{}");
        assert_eq!(load(DEFAULT_THEME, None).unwrap().source, Source::BuiltIn);

        assert!(load("broken", Some(&root)).is_err(), "a broken selected theme fails");
        let unknown = load("nope", Some(&root)).err().unwrap();
        assert!(unknown.contains("custom") && unknown.contains(DEFAULT_THEME), "{unknown}");
        assert!(load("../custom", Some(&root)).is_err());
        assert!(load("custom", Some(&root.join("missing"))).is_err(), "themes_dir must exist");

        let listed = list(Some(&root)).unwrap();
        let broken = listed.iter().find(|(name, _)| name == "broken").unwrap();
        assert!(broken.1.is_err(), "listed with its error");
        assert!(listed.iter().any(|(name, t)| name == "custom" && t.is_ok()));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn disk_themes_may_not_contain_symlinks() {
        let root = temp_dir();
        let secret = root.join("secret.txt");
        std::fs::write(&secret, "not for the web").unwrap();
        write_theme(&root, "linked", &manifest("linked"), &[]);
        std::os::unix::fs::symlink(&secret, root.join("linked/theme.css")).unwrap();
        write_theme(&root, "linked-dir", &manifest("linked-dir"), &[("theme.css", b"")]);
        std::os::unix::fs::symlink(&root, root.join("linked-dir/fonts")).unwrap();

        for name in ["linked", "linked-dir"] {
            let err = load(name, Some(&root)).err().unwrap();
            assert!(err.contains("symbolic links"), "{err}");
        }
        std::fs::remove_dir_all(root).unwrap();
    }
}

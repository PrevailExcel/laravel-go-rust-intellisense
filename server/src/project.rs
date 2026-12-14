//! Finds Laravel Go / Laravel Rust applications and builds their index.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use regex::Regex;
use walkdir::WalkDir;

use crate::model::{EnvKey, FileFacts, Framework, HandlerFn, Index, RouteDef, is_handler_named};
use crate::{go_adapter, rust_adapter, templates};

pub const PAGE_EXTENSIONS: &[&str] = &["tsx", "jsx", "vue", "svelte", "ts", "js"];
/// Skipped at any depth.
const SKIP_ANYWHERE: &[&str] = &[".git", "node_modules", "target", ".idea", ".vscode", ".zed"];
/// Skipped only directly under an application root.
const SKIP_AT_ROOT: &[&str] = &[
    "vendor",
    "storage",
    "public",
    "dist",
    "build",
    "bootstrap/ssr",
    "tmp",
];

#[derive(Debug, Clone)]
pub struct Detected {
    pub root: PathBuf,
    pub framework: Framework,
    pub version: Option<String>,
    pub crate_name: Option<String>,
}

pub fn detect(root: &Path) -> Option<Detected> {
    if let Ok(go_mod) = std::fs::read_to_string(root.join("go.mod"))
        && go_mod.contains("go.laravel.com")
    {
        let version = Regex::new(r"go\.laravel\.com\s+v([0-9][\w.\-+]*)")
            .unwrap()
            .captures(&go_mod)
            .map(|c| c[1].to_string());
        return Some(Detected {
            root: root.to_path_buf(),
            framework: Framework::Go,
            version,
            crate_name: None,
        });
    }
    if let Ok(cargo) = std::fs::read_to_string(root.join("Cargo.toml"))
        && cargo.contains("laravel-rust")
        && !cargo.contains("[workspace]\nmembers")
    {
        let lock = std::fs::read_to_string(root.join("Cargo.lock")).unwrap_or_default();
        let version = Regex::new(r#"name = "laravel-rust"\nversion = "([^"]+)""#)
            .unwrap()
            .captures(&lock)
            .map(|c| c[1].to_string())
            .or_else(|| {
                Regex::new(r#"laravel-rust\s*=\s*(?:\{[^}]*?version\s*=\s*)?"([^"]+)""#)
                    .unwrap()
                    .captures(&cargo)
                    .map(|c| c[1].to_string())
            });
        return Some(Detected {
            root: root.to_path_buf(),
            framework: Framework::Rust,
            version,
            crate_name: Some(crate_name(&cargo)),
        });
    }
    None
}

/// The library name handler paths start with: `[lib] name`, else the package name.
fn crate_name(cargo: &str) -> String {
    let lib = Regex::new(r#"(?s)\[lib\][^\[]*?\bname\s*=\s*"([^"]+)""#).unwrap();
    let pkg = Regex::new(r#"(?s)\[package\][^\[]*?\bname\s*=\s*"([^"]+)""#).unwrap();
    lib.captures(cargo)
        .or_else(|| pkg.captures(cargo))
        .map(|c| c[1].replace('-', "_"))
        .unwrap_or_else(|| "app".into())
}

/// The workspace root itself, or apps up to two levels below it.
pub fn find_projects(root: &Path) -> Vec<Detected> {
    if let Some(d) = detect(root) {
        return vec![d];
    }
    let mut out = Vec::new();
    for entry in WalkDir::new(root)
        .min_depth(1)
        .max_depth(2)
        .into_iter()
        .filter_entry(|e| !skip(e.path(), root))
        .flatten()
    {
        if entry.file_type().is_dir()
            && let Some(d) = detect(entry.path())
        {
            out.push(d);
        }
    }
    out
}

fn skip(path: &Path, root: &Path) -> bool {
    let rel = path.strip_prefix(root).unwrap_or(path);
    let rel_s = rel.to_string_lossy().replace('\\', "/");
    rel.components()
        .any(|c| SKIP_ANYWHERE.iter().any(|d| c.as_os_str() == *d))
        || SKIP_AT_ROOT
            .iter()
            .any(|d| rel_s == *d || rel_s.starts_with(&format!("{d}/")))
}

/// What kind of file this is for the indexer.
#[derive(Debug, PartialEq)]
pub enum FileRole {
    Code,
    View,
    Page,
    Env,
    Other,
}

pub fn role(d: &Detected, path: &Path) -> FileRole {
    let rel = path
        .strip_prefix(&d.root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/");
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    if name == ".env" || name.starts_with(".env.") {
        return FileRole::Env;
    }
    if rel.starts_with("resources/js/pages/") && PAGE_EXTENSIONS.contains(&ext) {
        return FileRole::Page;
    }
    if rel.starts_with("resources/views/") && ext == "html" {
        return FileRole::View;
    }
    match (d.framework, ext) {
        (Framework::Go, "go") => FileRole::Code,
        (Framework::Rust, "rs") => FileRole::Code,
        _ => FileRole::Other,
    }
}

/// The module path of a Rust file under src/, such as `app::http::handlers::posts`.
pub fn module_path(d: &Detected, path: &Path) -> Option<String> {
    let rel = path.strip_prefix(d.root.join("src")).ok()?;
    let mut parts: Vec<String> = rel
        .with_extension("")
        .components()
        .map(|c| c.as_os_str().to_string_lossy().to_string())
        .collect();
    if parts.first().is_some_and(|p| p == "main" || p == "bin") {
        return None;
    }
    if parts.last().is_some_and(|p| p == "mod" || p == "lib") {
        parts.pop();
    }
    let krate = d.crate_name.clone().unwrap_or_else(|| "app".into());
    Some(
        std::iter::once(krate)
            .chain(parts)
            .collect::<Vec<_>>()
            .join("::"),
    )
}

pub fn analyze_file(d: &Detected, path: &Path, text: &str) -> Option<FileFacts> {
    match role(d, path) {
        FileRole::Code => Some(match d.framework {
            Framework::Go => go_adapter::analyze(path, text),
            Framework::Rust => rust_adapter::analyze(path, text, module_path(d, path).as_deref()),
        }),
        FileRole::View => Some(templates::analyze(d.framework, text)),
        _ => None,
    }
}

/// Builds the index. `overlay` holds unsaved editor text by path.
pub fn build(
    d: &Detected,
    overlay: &HashMap<PathBuf, String>,
    listed: Option<Vec<RouteDef>>,
) -> Index {
    let mut index = Index {
        framework: d.framework,
        version: d.version.clone(),
        root: d.root.clone(),
        crate_name: d.crate_name.clone(),
        pages: BTreeMap::new(),
        page_extension: "tsx".into(),
        views: BTreeMap::new(),
        defines: BTreeSet::new(),
        env: BTreeMap::new(),
        tables: BTreeMap::new(),
        handlers: Vec::new(),
        static_routes: Vec::new(),
        listed_routes: listed,
        files: BTreeMap::new(),
        names_cache: BTreeMap::new(),
        handlers_cache: BTreeSet::new(),
    };
    let mut page_exts: HashMap<String, usize> = HashMap::new();
    let mut paths: Vec<PathBuf> = WalkDir::new(&d.root)
        .sort_by_file_name()
        .into_iter()
        .filter_entry(|e| !skip(e.path(), &d.root) || e.path() == d.root)
        .flatten()
        .filter(|e| e.file_type().is_file())
        .map(|e| e.into_path())
        .collect();
    for p in overlay.keys() {
        if p.starts_with(&d.root) && !paths.contains(p) {
            paths.push(p.clone());
        }
    }
    paths.sort();

    for path in paths {
        let rel = path
            .strip_prefix(&d.root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        match role(d, &path) {
            FileRole::Page => {
                let ext = path
                    .extension()
                    .and_then(|e| e.to_str())
                    .unwrap_or("")
                    .to_string();
                let name = rel
                    .trim_start_matches("resources/js/pages/")
                    .rsplit_once('.')
                    .map(|(n, _)| n.to_string())
                    .unwrap_or_default();
                *page_exts.entry(ext).or_default() += 1;
                index.pages.entry(name).or_insert(path.clone());
            }
            FileRole::Env => {
                if let Some(text) = read(overlay, &path) {
                    for (key, line, _) in templates::env_keys(&text) {
                        index.env.entry(key).or_default().push(EnvKey {
                            file: path.clone(),
                            line,
                        });
                    }
                }
            }
            role @ (FileRole::View | FileRole::Code) => {
                if role == FileRole::View {
                    let name = rel
                        .trim_start_matches("resources/views/")
                        .trim_end_matches(".html")
                        .replace('/', ".");
                    index.views.insert(name, path.clone());
                }
                if let Some(text) = read(overlay, &path)
                    && let Some(facts) = analyze_file(d, &path, &text)
                {
                    index.files.insert(path.clone(), facts);
                }
            }
            FileRole::Other => {}
        }
    }
    if let Some((ext, _)) = page_exts.into_iter().max_by_key(|(e, n)| (*n, e.clone())) {
        index.page_extension = ext;
    }

    rederive(&mut index);
    index
}

/// Recomputes what the index derives from its files, after a file changed.
pub fn rederive(index: &mut Index) {
    index.defines.clear();
    index.handlers.clear();
    index.tables.clear();
    for facts in index.files.values() {
        index.defines.extend(facts.defines.iter().cloned());
        index.handlers.extend(facts.handlers.iter().cloned());
        for (name, table) in &facts.tables {
            index
                .tables
                .entry(name.clone())
                .and_modify(|t| t.columns.extend(table.columns.iter().cloned()))
                .or_insert_with(|| table.clone());
        }
    }
    let routes: Vec<RouteDef> = index
        .files
        .values()
        .flat_map(|f| f.routes.iter().cloned())
        .collect();
    index.static_routes = routes
        .into_iter()
        .map(|r| resolve_handler(&index.handlers, &index.crate_name, r))
        .collect();
    index.finalize();
}

fn read(overlay: &HashMap<PathBuf, String>, path: &Path) -> Option<String> {
    overlay
        .get(path)
        .cloned()
        .or_else(|| std::fs::read_to_string(path).ok())
}

/// Rust route handlers are written as `posts::show`; turn them into full paths.
fn resolve_handler(
    handlers: &[HandlerFn],
    krate: &Option<String>,
    mut route: RouteDef,
) -> RouteDef {
    let Some(raw) = route
        .handler
        .as_deref()
        .and_then(|h| h.strip_prefix('@'))
        .map(str::to_string)
    else {
        return route;
    };
    let raw = match (raw.strip_prefix("crate::"), krate) {
        (Some(rest), Some(k)) => format!("{k}::{rest}"),
        _ => raw,
    };
    let candidates: Vec<&HandlerFn> = handlers
        .iter()
        .filter(|h| is_handler_named(&h.path, &raw))
        .collect();
    route.handler = match candidates.as_slice() {
        [one] => Some(one.path.clone()),
        many if !many.is_empty() => many
            .iter()
            .find(|h| h.path.contains("::handlers::"))
            .map(|h| h.path.clone()),
        _ => None,
    };
    route
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crate_names() {
        assert_eq!(
            crate_name("[package]\nname = \"laravel-rust-skeleton\"\n[lib]\nname = \"app\"\n"),
            "app"
        );
        assert_eq!(crate_name("[package]\nname = \"my-site\"\n"), "my_site");
    }

    #[test]
    fn module_paths() {
        let d = Detected {
            root: "/p".into(),
            framework: Framework::Rust,
            version: None,
            crate_name: Some("app".into()),
        };
        assert_eq!(
            module_path(&d, Path::new("/p/src/http/handlers/posts.rs")).unwrap(),
            "app::http::handlers::posts"
        );
        assert_eq!(
            module_path(&d, Path::new("/p/src/http/mod.rs")).unwrap(),
            "app::http"
        );
        assert_eq!(module_path(&d, Path::new("/p/src/lib.rs")).unwrap(), "app");
        assert!(module_path(&d, Path::new("/p/src/main.rs")).is_none());
    }
}

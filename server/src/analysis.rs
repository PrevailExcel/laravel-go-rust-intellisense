use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use regex::Regex;
use serde::Serialize;

use crate::model::{Framework, Index, Location, Ref, RefKind, Span, is_handler_named, uri_params};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Error,
    Warning,
    Information,
    Hint,
}

#[derive(Debug, Clone, Serialize)]
pub struct Diag {
    pub span: Span,
    pub severity: Severity,
    pub code: &'static str,
    pub message: String,
    /// Quick fixes, best first.
    pub fixes: Vec<Fix>,
}

#[derive(Debug, Clone, Serialize, serde::Deserialize, PartialEq)]
#[serde(tag = "fix", rename_all = "kebab-case")]
pub enum Fix {
    CreatePage { name: String },
    CreateView { name: String },
    AddEnvKey { key: String },
    Replace { with: String },
}

pub fn diagnose(index: &Index, file: &Path) -> Vec<Diag> {
    let Some(facts) = index.files.get(file) else {
        return vec![];
    };
    facts
        .refs
        .iter()
        .filter_map(|r| diagnose_ref(index, r))
        .collect()
}

fn diag(
    r: &Ref,
    severity: Severity,
    code: &'static str,
    message: String,
    fixes: Vec<Fix>,
) -> Option<Diag> {
    Some(Diag {
        span: r.span,
        severity,
        code,
        message,
        fixes,
    })
}

fn diagnose_ref(index: &Index, r: &Ref) -> Option<Diag> {
    let v = r.value.as_str();
    if v.is_empty() {
        return None;
    }
    match &r.kind {
        RefKind::Page => {
            if index.pages.is_empty() || index.pages.contains_key(v) {
                return None;
            }
            let (hint, fix) = suggest(v, index.pages.keys());
            diag(
                r,
                Severity::Error,
                "missing-page",
                format!("Inertia page `{v}` doesn't exist in resources/js/pages.{hint}"),
                fix.into_iter()
                    .chain([Fix::CreatePage {
                        name: v.to_string(),
                    }])
                    .collect(),
            )
        }
        RefKind::View { optional } => {
            let key = view_key(v)?;
            if *optional
                || index.views.is_empty()
                || index.views.contains_key(&key)
                || index.defines.contains(v)
            {
                return None;
            }
            let (hint, fix) = suggest(v, index.views.keys().chain(index.defines.iter()));
            diag(
                r,
                Severity::Error,
                "missing-view",
                format!("View `{v}` doesn't exist in resources/views.{hint}"),
                fix.into_iter()
                    .chain([Fix::CreateView {
                        name: v.to_string(),
                    }])
                    .collect(),
            )
        }
        RefKind::RouteName { pattern: true, .. } => {
            let names = index.route_names();
            let re = glob(v)?;
            if names.keys().any(|n| re.is_match(n)) {
                return None;
            }
            diag(
                r,
                Severity::Warning,
                "unknown-route",
                format!("No route name matches `{v}`."),
                vec![],
            )
        }
        RefKind::RouteName {
            pattern: false,
            params,
        } => {
            let names = index.route_names();
            match names.get(v) {
                Some(route) => {
                    let params = params.as_ref()?;
                    let wanted = uri_params(&route.uri);
                    if let Some((missing, _)) =
                        wanted.iter().find(|(p, req)| *req && !params.contains(p))
                    {
                        return diag(
                            r,
                            Severity::Warning,
                            "missing-route-parameter",
                            format!(
                                "Route `{v}` ({}) needs the `{missing}` parameter.",
                                route.uri
                            ),
                            vec![],
                        );
                    }
                    if let Some(extra) =
                        params.iter().find(|p| !wanted.iter().any(|(w, _)| w == *p))
                    {
                        return diag(
                            r,
                            Severity::Hint,
                            "extra-route-parameter",
                            format!(
                                "`{extra}` isn't a parameter of `{v}` ({}); it becomes a query string value.",
                                route.uri
                            ),
                            vec![],
                        );
                    }
                    None
                }
                None => {
                    if !index.has_route_list()
                        && index
                            .dynamic_route_suffixes()
                            .iter()
                            .any(|s| v.ends_with(s))
                    {
                        return None;
                    }
                    let (hint, fix) = suggest(v, names.keys());
                    let (sev, tail) = if index.has_route_list() {
                        (Severity::Error, "")
                    } else {
                        (Severity::Warning, " (static check; route:list hasn't run)")
                    };
                    diag(
                        r,
                        sev,
                        "unknown-route",
                        format!("Route `{v}` isn't defined{tail}.{hint}"),
                        fix.into_iter().collect(),
                    )
                }
            }
        }
        RefKind::HandlerName => {
            let handlers = index.route_handlers();
            let matches: Vec<&String> =
                handlers.iter().filter(|h| is_handler_named(h, v)).collect();
            match matches.len() {
                1 => None,
                0 => {
                    let names: Vec<String> =
                        handlers.iter().map(|h| short_name(h, handlers)).collect();
                    let (hint, fix) = suggest(v, names.iter());
                    let (sev, tail) = if index.has_route_list() {
                        (Severity::Error, "")
                    } else {
                        (Severity::Warning, " (static check; route:list hasn't run)")
                    };
                    diag(
                        r,
                        sev,
                        "unknown-handler",
                        format!("No route's handler is `{v}`{tail}.{hint}"),
                        fix.into_iter().collect(),
                    )
                }
                _ => diag(
                    r,
                    Severity::Warning,
                    "ambiguous-handler",
                    format!(
                        "`{v}` matches more than one handler: {}. Name more of its path.",
                        matches
                            .iter()
                            .map(|m| format!("`{m}`"))
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                    vec![],
                ),
            }
        }
        RefKind::Env { required } => {
            if index.env.contains_key(v) {
                return None;
            }
            if *required {
                diag(
                    r,
                    Severity::Warning,
                    "missing-env",
                    format!("`{v}` is required but isn't in .env.example or .env."),
                    vec![Fix::AddEnvKey { key: v.to_string() }],
                )
            } else {
                diag(
                    r,
                    Severity::Information,
                    "missing-env",
                    format!("`{v}` isn't in .env.example or .env, so the default is used."),
                    vec![Fix::AddEnvKey { key: v.to_string() }],
                )
            }
        }
        RefKind::Table => {
            if index.tables.is_empty() || index.tables.contains_key(v) {
                return None;
            }
            let (hint, fix) = suggest(v, index.tables.keys());
            diag(
                r,
                Severity::Warning,
                "unknown-table",
                format!("No migration creates the `{v}` table.{hint}"),
                fix.into_iter().collect(),
            )
        }
        RefKind::Column { table } => {
            let t = index.tables.get(table)?;
            if t.columns.is_empty() || t.columns.contains(v) {
                return None;
            }
            let (hint, fix) = suggest(v, t.columns.iter());
            diag(
                r,
                Severity::Warning,
                "unknown-column",
                format!("The `{table}` table has no `{v}` column.{hint}"),
                fix.into_iter().collect(),
            )
        }
    }
}

/// The index key for a view name: dot notation, so `posts/show.html` (a
/// Laravel Rust path name) is `posts.show`. Namespaced views (`mail::layout`)
/// come from packages and are not checked: None.
pub fn view_key(name: &str) -> Option<String> {
    if name.contains("::") {
        return None;
    }
    if name.contains('/') || name.ends_with(".html") {
        return Some(name.trim_end_matches(".html").replace('/', "."));
    }
    Some(name.to_string())
}

/// A `RouteIs` glob as a regex: `*` matches any text.
fn glob(pattern: &str) -> Option<Regex> {
    let escaped = regex::escape(pattern).replace(r"\*", ".*");
    Regex::new(&format!("^{escaped}$")).ok()
}

/// The shortest `::` suffix of `handler` that names it alone.
pub fn short_name(handler: &str, all: &std::collections::BTreeSet<String>) -> String {
    let parts: Vec<&str> = handler.split("::").collect();
    for n in 2..=parts.len() {
        let candidate = parts[parts.len() - n..].join("::");
        if all
            .iter()
            .filter(|h| is_handler_named(h, &candidate))
            .count()
            == 1
        {
            return candidate;
        }
    }
    handler.to_string()
}

fn suggest<'a>(value: &str, options: impl Iterator<Item = &'a String>) -> (String, Option<Fix>) {
    let best = options
        .map(|o| (levenshtein(&value.to_lowercase(), &o.to_lowercase()), o))
        .filter(|(d, o)| *d <= (value.len().max(o.len()) / 3).clamp(1, 3))
        .min_by_key(|(d, o)| (*d, (*o).clone()));
    match best {
        Some((_, o)) => (
            format!(" Did you mean `{o}`?"),
            Some(Fix::Replace { with: o.clone() }),
        ),
        None => (String::new(), None),
    }
}

fn levenshtein(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut cur = vec![i; b.len() + 1];
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + cost);
        }
        prev = cur;
    }
    prev[b.len()]
}

// ----- completion -----------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub enum Want {
    Page,
    View,
    Route,
    Handler,
    Env,
    Table,
    Column(String),
}

pub struct Context {
    pub want: Want,
    /// UTF-16 column where the typed text inside the quotes starts.
    pub start: u32,
}

fn rx(cell: &'static OnceLock<Vec<(Regex, u8)>>, list: &[(&str, u8)]) -> &'static Vec<(Regex, u8)> {
    cell.get_or_init(|| {
        list.iter()
            .map(|(p, k)| (Regex::new(&format!("{p}$")).unwrap(), *k))
            .collect()
    })
}

const W_PAGE: u8 = 0;
const W_VIEW: u8 = 1;
const W_ROUTE: u8 = 2;
const W_HANDLER: u8 = 3;
const W_ENV: u8 = 4;
const W_TABLE: u8 = 5;
const W_COLUMN: u8 = 6;

/// What a cursor inside a string literal is asking for, from the line text
/// before the cursor.
pub fn completion_context(
    framework: Framework,
    is_template: bool,
    prefix: &str,
    doc: &str,
) -> Option<Context> {
    static GO: OnceLock<Vec<(Regex, u8)>> = OnceLock::new();
    static GO_TPL: OnceLock<Vec<(Regex, u8)>> = OnceLock::new();
    static RS: OnceLock<Vec<(Regex, u8)>> = OnceLock::new();
    static RS_TPL: OnceLock<Vec<(Regex, u8)>> = OnceLock::new();
    let table: &Vec<(Regex, u8)> = match (framework, is_template) {
        (Framework::Go, false) => rx(
            &GO,
            &[
                (r#"inertia\.Render\(\s*"(?P<v>[^"]*)"#, W_PAGE),
                (r#"\.Inertia\(\s*"[^"]*"\s*,\s*"(?P<v>[^"]*)"#, W_PAGE),
                (r#"ErrorPage:\s*"(?P<v>[^"]*)"#, W_PAGE),
                (
                    r#"Component\(\)\s*string\s*\{\s*return\s*"(?P<v>[^"]*)"#,
                    W_PAGE,
                ),
                (r#"web\.View\(\s*"(?P<v>[^"]*)"#, W_VIEW),
                (r#"\.View\(\s*"[^"]*"\s*,\s*"(?P<v>[^"]*)"#, W_VIEW),
                (
                    r#"urls\.(?:Route|SignedRoute|TemporarySignedRoute|TemporarySignedRouteUntil|Has)\(\s*[^,()]+,\s*"(?P<v>[^"]*)"#,
                    W_ROUTE,
                ),
                (
                    r#"(?:web\.RedirectRoute|\.RouteIs)\(\s*"(?P<v>[^"]*)"#,
                    W_ROUTE,
                ),
                (
                    r#"(?P<recv>\w+)\.(?:String|Require|Bool|Int|List|Lookup|Value)\(\s*"(?P<v>[^"]*)"#,
                    W_ENV,
                ),
                (r#"rule\.(?:Unique|Exists)\(\s*"(?P<v>[^"]*)"#, W_TABLE),
                (
                    r#"rule\.(?:Unique|Exists)\(\s*"(?P<t>[^"]+)"\s*,\s*"(?P<v>[^"]*)"#,
                    W_COLUMN,
                ),
            ],
        ),
        (Framework::Go, true) => rx(
            &GO_TPL,
            &[
                (r#"[{(|]\s*-?\s*route\s+"(?P<v>[^"]*)"#, W_ROUTE),
                (r#"\{\{-?\s*template\s+"(?P<v>[^"]*)"#, W_VIEW),
            ],
        ),
        (Framework::Rust, false) => rx(
            &RS,
            &[
                (r#"inertia::render\(\s*"(?P<v>[^"]*)"#, W_PAGE),
                (r#"\.inertia\(\s*"[^"]*"\s*,\s*"(?P<v>[^"]*)"#, W_PAGE),
                (r#"(?:^|[^.\w])view\(\s*"(?P<v>[^"]*)"#, W_VIEW),
                (r#"\.view\(\s*"[^"]*"\s*,\s*"(?P<v>[^"]*)"#, W_VIEW),
                (
                    r#"(?P<recv>\w+)\.(?:get|require)(?:::<[^>]*>)?\(\s*"(?P<v>[^"]*)"#,
                    W_ENV,
                ),
                (r#"#\[\s*env\(\s*"(?P<v>[^"]*)"#, W_ENV),
                (r#"\b(?:unique|exists)\(\s*"(?P<v>[^"]*)"#, W_TABLE),
                (
                    r#"\b(?:unique|exists)\(\s*"(?P<t>[^"]+)"\s*,\s*"(?P<v>[^"]*)"#,
                    W_COLUMN,
                ),
            ],
        ),
        (Framework::Rust, true) => rx(
            &RS_TPL,
            &[
                (r#"\broute\s*\(\s*"(?P<v>[^"]*)"#, W_HANDLER),
                (
                    r#"\{%-?\s*(?:extends|include|import|from)\s+"(?P<v>[^"]*)"#,
                    W_VIEW,
                ),
            ],
        ),
    };
    for (re, kind) in table {
        let Some(c) = re.captures(prefix) else {
            continue;
        };
        if let Some(recv) = c.name("recv")
            && !is_env_receiver(framework, recv.as_str(), doc)
        {
            continue;
        }
        let v = c.name("v").unwrap();
        let start = crate::text::utf16_len(&prefix[..v.start()]);
        let want = match *kind {
            W_PAGE => Want::Page,
            W_VIEW => Want::View,
            W_ROUTE => Want::Route,
            W_HANDLER => Want::Handler,
            W_ENV => Want::Env,
            W_TABLE => Want::Table,
            _ => Want::Column(
                c.name("t")
                    .map(|t| t.as_str().to_string())
                    .unwrap_or_default(),
            ),
        };
        return Some(Context { want, start });
    }
    None
}

fn is_env_receiver(framework: Framework, recv: &str, doc: &str) -> bool {
    if recv == "env" {
        return true;
    }
    let pattern = match framework {
        Framework::Go => format!(r"\b{}\s+\*?config\.Env\b", regex::escape(recv)),
        Framework::Rust => format!(
            r"\b{}\s*:\s*&?(?:mut\s+)?(?:\w+::)*Env\b",
            regex::escape(recv)
        ),
    };
    Regex::new(&pattern).is_ok_and(|re| re.is_match(doc))
}

#[derive(Debug, Clone, Serialize)]
pub struct Item {
    pub label: String,
    pub detail: String,
    pub kind: &'static str,
}

pub fn complete(index: &Index, want: &Want) -> Vec<Item> {
    let rel = |p: &Path| rel_path(&index.root, p);
    match want {
        Want::Page => index
            .pages
            .iter()
            .map(|(n, p)| Item {
                label: n.clone(),
                detail: rel(p),
                kind: "file",
            })
            .collect(),
        Want::View => {
            let mut items: Vec<Item> = index
                .views
                .iter()
                .map(|(n, p)| Item {
                    label: n.clone(),
                    detail: rel(p),
                    kind: "file",
                })
                .collect();
            if index.framework == Framework::Go {
                for d in &index.defines {
                    if !index.views.contains_key(d) {
                        items.push(Item {
                            label: d.clone(),
                            detail: "{{define}} block".into(),
                            kind: "reference",
                        });
                    }
                }
            }
            items
        }
        Want::Route => index
            .route_names()
            .iter()
            .map(|(n, r)| Item {
                label: n.clone(),
                detail: format!("{} {}", methods(&r.methods), r.uri),
                kind: "reference",
            })
            .collect(),
        Want::Handler => {
            let all = index.route_handlers();
            all.iter()
                .map(|h| {
                    let uris: Vec<String> = index
                        .routes_for_handler(h)
                        .iter()
                        .map(|r| format!("{} {}", methods(&r.methods), r.uri))
                        .collect();
                    Item {
                        label: short_name(h, all),
                        detail: if uris.is_empty() {
                            h.clone()
                        } else {
                            uris.join(", ")
                        },
                        kind: "function",
                    }
                })
                .collect()
        }
        Want::Env => index
            .env
            .iter()
            .map(|(k, locs)| Item {
                label: k.clone(),
                detail: locs
                    .iter()
                    .map(|l| rel(&l.file))
                    .collect::<Vec<_>>()
                    .join(", "),
                kind: "constant",
            })
            .collect(),
        Want::Table => index
            .tables
            .iter()
            .map(|(t, d)| Item {
                label: t.clone(),
                detail: format!("{} columns", d.columns.len()),
                kind: "struct",
            })
            .collect(),
        Want::Column(table) => index
            .tables
            .get(table)
            .map(|t| {
                t.columns
                    .iter()
                    .map(|c| Item {
                        label: c.clone(),
                        detail: format!("{table}.{c}"),
                        kind: "field",
                    })
                    .collect()
            })
            .unwrap_or_default(),
    }
}

fn methods(m: &[String]) -> String {
    let shown: Vec<&str> = m
        .iter()
        .map(|s| s.as_str())
        .filter(|s| *s != "HEAD")
        .collect();
    if shown.is_empty() {
        "ANY".into()
    } else {
        shown.join("|")
    }
}

pub fn rel_path(root: &Path, p: &Path) -> String {
    p.strip_prefix(root)
        .unwrap_or(p)
        .to_string_lossy()
        .replace('\\', "/")
}

// ----- navigation -----------------------------------------------------------

pub fn ref_at<'a>(index: &'a Index, file: &Path, line: u32, col: u32) -> Option<&'a Ref> {
    index
        .files
        .get(file)?
        .refs
        .iter()
        .find(|r| r.span.contains(line, col))
}

pub fn file_location(path: &Path) -> Location {
    Location {
        file: path.to_path_buf(),
        span: Span {
            line: 0,
            start: 0,
            end: 0,
        },
    }
}

pub fn definition(index: &Index, r: &Ref) -> Vec<Location> {
    let v = r.value.as_str();
    match &r.kind {
        RefKind::Page => index
            .pages
            .get(v)
            .map(|p| vec![file_location(p)])
            .unwrap_or_default(),
        RefKind::View { .. } => view_key(v)
            .and_then(|k| index.views.get(&k))
            .map(|p| vec![file_location(p)])
            .unwrap_or_default(),
        RefKind::RouteName { pattern: false, .. } => index
            .route_names()
            .get(v)
            .and_then(|r| r.location.clone())
            .into_iter()
            .collect(),
        RefKind::RouteName { pattern: true, .. } => {
            let Some(re) = glob(v) else { return vec![] };
            index
                .route_names()
                .values()
                .filter(|r| r.name.as_deref().is_some_and(|n| re.is_match(n)))
                .filter_map(|r| r.location.clone())
                .collect()
        }
        RefKind::HandlerName => {
            let handlers = index.route_handlers();
            handlers
                .iter()
                .filter(|h| is_handler_named(h, v))
                .filter_map(|h| index.find_handler_fn(h).map(|f| f.location.clone()))
                .collect()
        }
        RefKind::Env { .. } => index
            .env
            .get(v)
            .map(|locs| {
                locs.iter()
                    .map(|l| Location {
                        file: l.file.clone(),
                        span: Span {
                            line: l.line,
                            start: 0,
                            end: v.len() as u32,
                        },
                    })
                    .collect()
            })
            .unwrap_or_default(),
        RefKind::Table => index
            .tables
            .get(v)
            .map(|t| vec![t.location.clone()])
            .unwrap_or_default(),
        RefKind::Column { table } => index
            .tables
            .get(table)
            .map(|t| vec![t.location.clone()])
            .unwrap_or_default(),
    }
}

pub fn references(index: &Index, r: &Ref) -> Vec<Location> {
    let mut out = Vec::new();
    for (file, facts) in &index.files {
        for other in &facts.refs {
            if other.value == r.value && other.kind.same_target(&r.kind) {
                out.push(Location {
                    file: file.clone(),
                    span: other.span,
                });
            }
        }
    }
    out
}

pub fn hover(index: &Index, r: &Ref) -> Option<String> {
    let v = r.value.as_str();
    let rel = |p: &Path| rel_path(&index.root, p);
    let uses = references(index, r).len();
    let used = if uses > 1 {
        format!("\n\nUsed in {uses} places.")
    } else {
        String::new()
    };
    let body = match &r.kind {
        RefKind::Page => format!(
            "**Inertia page** `{v}`\n\n{}",
            index
                .pages
                .get(v)
                .map(|p| format!("`{}`", rel(p)))
                .unwrap_or_else(|| "Not found in resources/js/pages.".into())
        ),
        RefKind::View { .. } => format!(
            "**View** `{v}`\n\n{}",
            view_key(v)
                .and_then(|k| index.views.get(&k))
                .map(|p| format!("`{}`", rel(p)))
                .unwrap_or_else(|| if v.contains("::") {
                    "A view registered by a package.".into()
                } else if index.defines.contains(v) {
                    "A `{{define}}` block.".into()
                } else {
                    "Not found in resources/views.".into()
                })
        ),
        RefKind::RouteName { pattern: true, .. } => {
            let re = glob(v)?;
            let names: Vec<&String> = index
                .route_names()
                .keys()
                .filter(|n| re.is_match(n))
                .collect();
            format!(
                "**Route pattern** `{v}` matches {} route(s)\n\n{}",
                names.len(),
                names
                    .iter()
                    .take(12)
                    .map(|n| format!("- `{n}`"))
                    .collect::<Vec<_>>()
                    .join("\n")
            )
        }
        RefKind::RouteName { .. } => match index.route_names().get(v) {
            Some(route) => format!(
                "**Route** `{v}`\n\n`{} {}`{}{}\n\n_{}_",
                methods(&route.methods),
                route.uri,
                route
                    .handler
                    .as_ref()
                    .map(|h| format!("\n\nHandler: `{h}`"))
                    .unwrap_or_default(),
                route
                    .location
                    .as_ref()
                    .map(|l| format!("\n\nDefined in `{}:{}`", rel(&l.file), l.span.line + 1))
                    .unwrap_or_default(),
                if route.from_route_list || index.has_route_list() {
                    "Checked against route:list"
                } else {
                    "Read from source; route:list hasn't run"
                }
            ),
            None => format!("**Route** `{v}` isn't defined."),
        },
        RefKind::HandlerName => {
            let handlers = index.route_handlers();
            let m: Vec<&String> = handlers.iter().filter(|h| is_handler_named(h, v)).collect();
            match m.as_slice() {
                [h] => {
                    let routes: Vec<String> = index
                        .routes_for_handler(h)
                        .iter()
                        .map(|r| format!("- `{} {}`", methods(&r.methods), r.uri))
                        .collect();
                    format!("**Route handler** `{h}`\n\n{}", routes.join("\n"))
                }
                [] => format!("**Route handler** `{v}`: no route's handler matches."),
                many => format!(
                    "**Route handler** `{v}` is ambiguous:\n\n{}",
                    many.iter()
                        .map(|h| format!("- `{h}`"))
                        .collect::<Vec<_>>()
                        .join("\n")
                ),
            }
        }
        RefKind::Env { required } => {
            let mut s = format!(
                "**Env** `{v}`{}",
                if *required { " (required)" } else { "" }
            );
            match index.env.get(v) {
                Some(locs) => {
                    for l in locs {
                        let name = l.file.file_name().and_then(|n| n.to_str()).unwrap_or("");
                        // Values are shown from example files only; .env may hold secrets.
                        let value = if name.contains("example") {
                            std::fs::read_to_string(&l.file)
                                .ok()
                                .and_then(|t| t.lines().nth(l.line as usize).map(|s| s.to_string()))
                                .and_then(|line| {
                                    line.split_once('=').map(|(_, v)| v.trim().to_string())
                                })
                                .map(|v| {
                                    if v.is_empty() {
                                        " (empty)".to_string()
                                    } else {
                                        format!(" = `{v}`")
                                    }
                                })
                                .unwrap_or_default()
                        } else {
                            " (set)".to_string()
                        };
                        s.push_str(&format!("\n\n`{}:{}`{value}", rel(&l.file), l.line + 1));
                    }
                }
                None => s.push_str("\n\nNot in .env.example or .env."),
            }
            s
        }
        RefKind::Table => match index.tables.get(v) {
            Some(t) => format!(
                "**Table** `{v}`\n\nColumns: {}\n\nCreated in `{}`",
                t.columns
                    .iter()
                    .map(|c| format!("`{c}`"))
                    .collect::<Vec<_>>()
                    .join(", "),
                rel(&t.location.file)
            ),
            None => format!("**Table** `{v}`: no migration creates it."),
        },
        RefKind::Column { table } => format!("**Column** `{table}.{v}`"),
    };
    Some(body + &used)
}

// ----- quick fixes ----------------------------------------------------------

pub enum Edit {
    CreateFile {
        path: PathBuf,
        content: String,
    },
    Append {
        path: PathBuf,
        text: String,
        create: bool,
    },
    Replace {
        with: String,
    },
}

pub fn fix_edit(index: &Index, fix: &Fix) -> (String, Edit) {
    match fix {
        Fix::CreatePage { name } => {
            let path = index
                .root
                .join("resources/js/pages")
                .join(format!("{name}.{}", index.page_extension));
            (
                format!(
                    "Create page resources/js/pages/{name}.{}",
                    index.page_extension
                ),
                Edit::CreateFile {
                    path,
                    content: page_stub(name, &index.page_extension),
                },
            )
        }
        Fix::CreateView { name } => {
            let rel = format!("resources/views/{}.html", name.replace('.', "/"));
            let content = match index.framework {
                Framework::Go => format!("{{{{/* {name} */}}}}\n<div>\n</div>\n"),
                Framework::Rust => format!("{{# {name} #}}\n<div>\n</div>\n"),
            };
            (
                format!("Create view {rel}"),
                Edit::CreateFile {
                    path: index.root.join(&rel),
                    content,
                },
            )
        }
        Fix::AddEnvKey { key } => {
            let path = index.root.join(".env.example");
            let create = !path.exists();
            let needs_newline = std::fs::read_to_string(&path)
                .map(|t| !t.is_empty() && !t.ends_with('\n'))
                .unwrap_or(false);
            (
                format!("Add {key} to .env.example"),
                Edit::Append {
                    path,
                    text: format!("{}{key}=\n", if needs_newline { "\n" } else { "" }),
                    create,
                },
            )
        }
        Fix::Replace { with } => (
            format!("Change to `{with}`"),
            Edit::Replace { with: with.clone() },
        ),
    }
}

fn page_stub(name: &str, ext: &str) -> String {
    let component: String = name
        .rsplit('/')
        .next()
        .unwrap_or(name)
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect();
    let component = if component.is_empty() {
        "Page".to_string()
    } else {
        component
    };
    match ext {
        "vue" => format!(
            "<script setup lang=\"ts\">\n</script>\n\n<template>\n    <div>{component}</div>\n</template>\n"
        ),
        "svelte" => format!("<script lang=\"ts\">\n</script>\n\n<div>{component}</div>\n"),
        _ => format!(
            "export default function {component}() {{\n    return (\n        <>\n            <div>{component}</div>\n        </>\n    );\n}}\n"
        ),
    }
}

/// Per-severity counts, for summaries.
pub fn counts(diags: &[Diag]) -> BTreeMap<&'static str, usize> {
    let mut m = BTreeMap::new();
    for d in diags {
        *m.entry(match d.severity {
            Severity::Error => "error",
            Severity::Warning => "warning",
            Severity::Information => "info",
            Severity::Hint => "hint",
        })
        .or_insert(0) += 1;
    }
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contexts() {
        let c = completion_context(Framework::Go, false, r#"    return inertia.Render("Us"#, "")
            .unwrap();
        assert_eq!(c.want, Want::Page);
        assert_eq!(c.start, 27);
        let c = completion_context(
            Framework::Go,
            false,
            r#"link, err := urls.Route(r, "us"#,
            "",
        )
        .unwrap();
        assert_eq!(c.want, Want::Route);
        assert!(completion_context(Framework::Go, false, r#"x := strings.String(""#, "").is_none());
        let c = completion_context(
            Framework::Go,
            false,
            r#"_ = e.Require(""#,
            "func f(e *config.Env) {",
        )
        .unwrap();
        assert_eq!(c.want, Want::Env);
        let c = completion_context(
            Framework::Rust,
            false,
            r#"    #[validate(unique("posts", "sl"#,
            "",
        )
        .unwrap();
        assert_eq!(c.want, Want::Column("posts".into()));
        let c = completion_context(Framework::Rust, true, r#"<a href="{{ route(""#, "").unwrap();
        assert_eq!(c.want, Want::Handler);
        let c =
            completion_context(Framework::Rust, false, r#"let x = env.get::<u64>(""#, "").unwrap();
        assert_eq!(c.want, Want::Env);
    }

    #[test]
    fn suggestions() {
        let opts = vec!["users.show".to_string(), "users.index".to_string()];
        let (hint, fix) = suggest("user.show", opts.iter());
        assert!(hint.contains("users.show"));
        assert_eq!(
            fix,
            Some(Fix::Replace {
                with: "users.show".into()
            })
        );
        assert!(suggest("billing", opts.iter()).1.is_none());
    }
}

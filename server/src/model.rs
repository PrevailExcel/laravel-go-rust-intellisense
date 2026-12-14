//! The index every editor feature reads: what an application defines (pages,
//! views, routes, env keys, tables) and what its code references.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Framework {
    Go,
    Rust,
}

impl Framework {
    pub fn label(self) -> &'static str {
        match self {
            Framework::Go => "Laravel Go",
            Framework::Rust => "Laravel Rust",
        }
    }
}

/// A range on one line. Columns are UTF-16 code units, as LSP counts them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Span {
    pub line: u32,
    pub start: u32,
    pub end: u32,
}

impl Span {
    pub fn contains(&self, line: u32, col: u32) -> bool {
        self.line == line && col >= self.start && col <= self.end
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Location {
    pub file: PathBuf,
    pub span: Span,
}

#[derive(Debug, Clone, Serialize)]
pub struct RouteDef {
    /// Go route names. Laravel Rust routes have no names.
    pub name: Option<String>,
    pub uri: String,
    pub methods: Vec<String>,
    /// Go: the handler as route:list prints it. Rust: the full handler path,
    /// such as `app::http::handlers::posts::show`.
    pub handler: Option<String>,
    /// Where the route is registered, when it was found in source.
    pub location: Option<Location>,
    pub from_route_list: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct TableDef {
    pub columns: BTreeSet<String>,
    pub location: Location,
}

#[derive(Debug, Clone, Serialize)]
pub struct HandlerFn {
    /// Full path, such as `app::http::handlers::posts::show`.
    pub path: String,
    pub location: Location,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RefKind {
    /// An Inertia component name, such as `Users/Show`.
    Page,
    /// A view name in dot notation, such as `posts.show`.
    View {
        /// `{% include ... ignore missing %}`: never reported missing.
        optional: bool,
    },
    /// A Go route name, or a `RouteIs` pattern when `pattern` is true.
    RouteName {
        pattern: bool,
        /// Name/value pairs passed after the name, when every name is a literal.
        params: Option<Vec<String>>,
    },
    /// A Laravel Rust template `route("..")` name: a `::` suffix of a handler path.
    HandlerName,
    /// An environment variable name.
    Env { required: bool },
    /// A table name in a validation rule.
    Table,
    /// A column name in a validation rule.
    Column { table: String },
}

impl RefKind {
    #[allow(dead_code)]
    pub fn label(&self) -> &'static str {
        match self {
            RefKind::Page => "Inertia page",
            RefKind::View { .. } => "view",
            RefKind::RouteName { .. } => "route",
            RefKind::HandlerName => "route handler",
            RefKind::Env { .. } => "env key",
            RefKind::Table => "table",
            RefKind::Column { .. } => "column",
        }
    }

    /// Two refs point at the same thing (for find references).
    pub fn same_target(&self, other: &RefKind) -> bool {
        use RefKind::*;
        matches!(
            (self, other),
            (Page, Page)
                | (View { .. }, View { .. })
                | (
                    RouteName { pattern: false, .. },
                    RouteName { pattern: false, .. }
                )
                | (HandlerName, HandlerName)
                | (Env { .. }, Env { .. })
                | (Table, Table)
        ) || matches!((self, other), (Column { table: a }, Column { table: b }) if a == b)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Ref {
    pub kind: RefKind,
    pub value: String,
    pub span: Span,
}

#[derive(Debug, Clone, Serialize)]
pub struct EnvKey {
    pub file: PathBuf,
    pub line: u32,
}

/// What one source file contributes to the index.
#[derive(Debug, Default, Clone, Serialize)]
pub struct FileFacts {
    pub refs: Vec<Ref>,
    pub routes: Vec<RouteDef>,
    pub tables: Vec<(String, TableDef)>,
    pub handlers: Vec<HandlerFn>,
    /// Go `{{define "name"}}` blocks.
    pub defines: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Index {
    pub framework: Framework,
    pub version: Option<String>,
    pub root: PathBuf,
    /// Rust library name (`app` in the skeleton), the first segment of handler paths.
    pub crate_name: Option<String>,
    pub pages: BTreeMap<String, PathBuf>,
    pub page_extension: String,
    pub views: BTreeMap<String, PathBuf>,
    pub defines: BTreeSet<String>,
    pub env: BTreeMap<String, Vec<EnvKey>>,
    pub tables: BTreeMap<String, TableDef>,
    pub handlers: Vec<HandlerFn>,
    pub static_routes: Vec<RouteDef>,
    pub listed_routes: Option<Vec<RouteDef>>,
    pub files: BTreeMap<PathBuf, FileFacts>,
    /// Derived caches; rebuilt by [`Index::finalize`].
    #[serde(skip)]
    pub names_cache: BTreeMap<String, RouteDef>,
    #[serde(skip)]
    pub handlers_cache: BTreeSet<String>,
}

impl Index {
    /// Every route known, route:list rows first (they are exact).
    pub fn routes(&self) -> impl Iterator<Item = &RouteDef> {
        self.listed_routes
            .iter()
            .flatten()
            .chain(self.static_routes.iter())
    }

    pub fn has_route_list(&self) -> bool {
        self.listed_routes.is_some()
    }

    /// Rebuilds the caches after routes change.
    pub fn finalize(&mut self) {
        self.names_cache = self.compute_route_names();
        self.handlers_cache = self
            .routes()
            .filter_map(|r| r.handler.clone())
            .filter(|h| h.contains("::"))
            .collect();
    }

    /// Route names, each once, with the best route for it.
    pub fn route_names(&self) -> &BTreeMap<String, RouteDef> {
        &self.names_cache
    }

    fn compute_route_names(&self) -> BTreeMap<String, RouteDef> {
        let mut names: BTreeMap<String, RouteDef> = BTreeMap::new();
        for route in self.routes() {
            if let Some(name) = &route.name {
                if name.is_empty() || name.starts_with('*') {
                    continue;
                }
                match names.get_mut(name) {
                    None => {
                        names.insert(name.clone(), route.clone());
                    }
                    Some(existing) => {
                        if existing.location.is_none() && route.location.is_some() {
                            existing.location = route.location.clone();
                        }
                    }
                }
            }
        }
        names
    }

    /// Literal tails of route names built at runtime (`name + "users.edit"`).
    pub fn dynamic_route_suffixes(&self) -> Vec<&str> {
        self.routes()
            .filter_map(|r| r.name.as_deref()?.strip_prefix('*'))
            .collect()
    }

    /// Full handler paths that serve routes.
    pub fn route_handlers(&self) -> &BTreeSet<String> {
        &self.handlers_cache
    }

    pub fn find_handler_fn(&self, path: &str) -> Option<&HandlerFn> {
        self.handlers.iter().find(|h| h.path == path)
    }

    pub fn routes_for_handler(&self, path: &str) -> Vec<&RouteDef> {
        self.routes()
            .filter(|r| r.handler.as_deref() == Some(path))
            .collect()
    }
}

/// Whether `name` names `handler` in a Laravel Rust template: the full path or
/// any suffix of it that starts after a `::` (mirrors the framework's `is_named`).
pub fn is_handler_named(handler: &str, name: &str) -> bool {
    handler == name
        || handler
            .strip_suffix(name)
            .is_some_and(|parent| parent.ends_with("::"))
}

/// The placeholders of a route URI: `(name, required)`. `{post:slug}` gives `post`.
pub fn uri_params(uri: &str) -> Vec<(String, bool)> {
    let mut out = Vec::new();
    let mut rest = uri;
    while let Some(open) = rest.find('{') {
        let after = &rest[open + 1..];
        let Some(close) = after.find('}') else { break };
        let inner = &after[..close];
        let optional = inner.ends_with('?');
        let inner = inner.trim_end_matches('?');
        let name = inner
            .split(':')
            .next()
            .unwrap_or(inner)
            .trim_start_matches('*')
            .to_string();
        if !name.is_empty() {
            out.push((name, !optional));
        }
        rest = &after[close + 1..];
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handler_names_follow_the_framework() {
        let h = "app::http::handlers::posts::show";
        assert!(is_handler_named(h, "posts::show"));
        assert!(is_handler_named(h, "show"));
        assert!(is_handler_named(h, h));
        assert!(!is_handler_named(h, "osts::show"));
        assert!(!is_handler_named(h, "posts"));
    }

    #[test]
    fn uri_params_read_bindings_and_optionals() {
        assert_eq!(
            uri_params("/posts/{post:slug}/comments/{comment?}"),
            vec![("post".into(), true), ("comment".into(), false)]
        );
        assert_eq!(
            uri_params("{account}.example.com"),
            vec![("account".into(), true)]
        );
    }
}

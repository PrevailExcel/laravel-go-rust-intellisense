//! Laravel Rust: reads routes, handlers, pages, views, env keys, rule tables
//! and migrations from Rust source with tree-sitter-rust.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::sync::OnceLock;

use regex::Regex;
use tree_sitter::Node;

use crate::go_adapter::{columns_for, join_uri};
use crate::model::{FileFacts, HandlerFn, Location, Ref, RefKind, RouteDef, TableDef};
use crate::text::{LineIndex, unquote};
use crate::ts::{call_args, descendants, named_children, parse, text_of};

const ROUTER_CHAIN: &[&str] = &[
    "prefix",
    "domain",
    "middleware",
    "precognitive",
    "with_head",
    "scope_bindings",
    "without_scoped_bindings",
];
const ROUTE_METHODS: &[&str] = &[
    "get",
    "post",
    "put",
    "patch",
    "delete",
    "options",
    "any",
    "fallback",
    "view",
    "inertia",
    "redirect",
    "permanent_redirect",
];

/// `module_path` is the file's module path inside the crate, such as
/// `app::http::handlers::posts`, or None for files outside `src/`.
pub fn analyze(path: &Path, text: &str, module_path: Option<&str>) -> FileFacts {
    let Some(tree) = parse(tree_sitter_rust::LANGUAGE.into(), text) else {
        return FileFacts::default();
    };
    let root = tree.root_node();
    let mut w = Walker {
        path,
        src: text,
        li: LineIndex::new(text),
        facts: FileFacts::default(),
        env_idents: env_idents(root, text),
        bare_render: render_imported(text),
    };
    if let Some(module) = module_path {
        w.collect_handlers(root, module);
    }
    let mut scope: Vec<HashMap<String, String>> = vec![HashMap::new()];
    w.walk(root, &mut scope);
    w.facts
}

fn render_imported(text: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"use\s+laravel::inertia::(\{[^}]*\brender\b[^}]*\}|render\s*;)").unwrap()
    })
    .is_match(text)
}

fn env_idents(root: Node, src: &str) -> HashSet<String> {
    let mut out: HashSet<String> = ["env".to_string()].into_iter().collect();
    for n in descendants(root) {
        if n.kind() == "parameter" {
            let ty = n
                .child_by_field_name("type")
                .map(|t| text_of(t, src))
                .unwrap_or("");
            let base = ty.trim_start_matches('&').trim_start_matches("mut ").trim();
            if (base == "Env" || base.ends_with("::Env"))
                && let Some(p) = n.child_by_field_name("pattern")
            {
                out.insert(text_of(p, src).trim_start_matches("mut ").to_string());
            }
        }
    }
    out
}

struct Walker<'a> {
    path: &'a Path,
    src: &'a str,
    li: LineIndex<'a>,
    facts: FileFacts,
    env_idents: HashSet<String>,
    bare_render: bool,
}

impl<'a> Walker<'a> {
    fn collect_handlers(&mut self, root: Node, module: &str) {
        for item in named_children(root) {
            if item.kind() == "function_item"
                && let Some(name) = item.child_by_field_name("name")
            {
                let path = format!("{module}::{}", text_of(name, self.src));
                let location = Location {
                    file: self.path.to_path_buf(),
                    span: self.li.span(name.start_byte(), name.end_byte()),
                };
                self.facts.handlers.push(HandlerFn { path, location });
            }
        }
    }

    fn lit(&self, node: Node) -> Option<(String, usize, usize)> {
        match node.kind() {
            "string_literal" | "raw_string_literal" => {
                unquote(self.src, node.start_byte(), node.end_byte())
            }
            _ => None,
        }
    }

    fn push_ref(&mut self, kind: RefKind, node: Node) -> bool {
        if let Some((value, s, e)) = self.lit(node) {
            self.facts.refs.push(Ref {
                kind,
                value,
                span: self.li.span(s, e),
            });
            true
        } else {
            false
        }
    }

    fn loc(&self, node: Node) -> Location {
        let (s, e) = self
            .lit(node)
            .map(|l| (l.1, l.2))
            .unwrap_or((node.start_byte(), node.end_byte()));
        Location {
            file: self.path.to_path_buf(),
            span: self.li.span(s, e),
        }
    }

    /// `receiver.method(...)` -> (receiver, method), looking through `::<T>`.
    fn method(&self, call: Node<'a>) -> Option<(Node<'a>, &'a str)> {
        let mut f = call.child_by_field_name("function")?;
        if f.kind() == "generic_function" {
            f = f.child_by_field_name("function")?;
        }
        if f.kind() != "field_expression" {
            return None;
        }
        Some((
            f.child_by_field_name("value")?,
            text_of(f.child_by_field_name("field")?, self.src),
        ))
    }

    /// The path of a free function call: `inertia::render`, `view`.
    fn path_call(&self, call: Node<'a>) -> Option<&'a str> {
        let mut f = call.child_by_field_name("function")?;
        if f.kind() == "generic_function" {
            f = f.child_by_field_name("function")?;
        }
        matches!(f.kind(), "identifier" | "scoped_identifier").then(|| text_of(f, self.src))
    }

    fn eval_router(&self, node: Node, scope: &[HashMap<String, String>]) -> Option<String> {
        match node.kind() {
            "identifier" => {
                let name = text_of(node, self.src);
                scope.iter().rev().find_map(|f| f.get(name).cloned())
            }
            "reference_expression" | "parenthesized_expression" => {
                self.eval_router(named_children(node).into_iter().last()?, scope)
            }
            "call_expression" => {
                let (recv, m) = self.method(node)?;
                if !ROUTER_CHAIN.contains(&m) {
                    return None;
                }
                let base = self.eval_router(recv, scope)?;
                if m == "prefix" {
                    let p = call_args(node)
                        .into_iter()
                        .next()
                        .and_then(|a| self.lit(a))
                        .map(|l| l.0)?;
                    return Some(join_uri(&base, &p));
                }
                Some(base)
            }
            _ => None,
        }
    }

    fn walk(&mut self, node: Node, scope: &mut Vec<HashMap<String, String>>) {
        match node.kind() {
            "function_item" | "closure_expression" => {
                let mut frame = HashMap::new();
                let api = node.kind() == "function_item"
                    && self.path.components().any(|c| c.as_os_str() == "routes")
                    && self.path.file_stem().is_some_and(|s| s == "api");
                if let Some(params) = node.child_by_field_name("parameters") {
                    for p in named_children(params) {
                        if p.kind() == "parameter" {
                            let ty = p
                                .child_by_field_name("type")
                                .map(|t| text_of(t, self.src))
                                .unwrap_or("");
                            if ty.contains("Router")
                                && let Some(pat) = p.child_by_field_name("pattern")
                            {
                                let prefix = if api {
                                    "/api".to_string()
                                } else {
                                    String::new()
                                };
                                frame.insert(
                                    text_of(pat, self.src)
                                        .trim_start_matches("mut ")
                                        .to_string(),
                                    prefix,
                                );
                            }
                        }
                    }
                }
                scope.push(frame);
                for c in named_children(node) {
                    self.walk(c, scope);
                }
                scope.pop();
                return;
            }
            "let_declaration" => {
                if let Some(v) = node.child_by_field_name("value") {
                    self.walk(v, scope);
                    if let (Some(p), Some(prefix)) = (
                        node.child_by_field_name("pattern"),
                        self.eval_router(v, scope),
                    ) && let Some(f) = scope.last_mut()
                    {
                        f.insert(
                            text_of(p, self.src).trim_start_matches("mut ").to_string(),
                            prefix,
                        );
                    }
                }
                return;
            }
            "attribute_item" => {
                self.on_attribute(node);
                return;
            }
            "macro_invocation" => {
                if let Some(m) = node.child_by_field_name("macro")
                    && let Some(helper) = crate::framework_tables::rust_helper(text_of(m, self.src))
                {
                    let location = Location {
                        file: self.path.to_path_buf(),
                        span: self.li.span(node.start_byte(), node.end_byte()),
                    };
                    for (table, cols) in crate::framework_tables::tables(helper) {
                        let columns = cols.iter().map(|c| c.to_string()).collect();
                        self.facts.tables.push((
                            table.to_string(),
                            TableDef {
                                columns,
                                location: location.clone(),
                            },
                        ));
                    }
                }
            }
            "call_expression" => {
                if let Some((recv, m)) = self.method(node)
                    && m == "group"
                    && let Some(prefix) = self.eval_router(recv, scope)
                {
                    self.walk(recv, scope);
                    for arg in call_args(node) {
                        if arg.kind() == "closure_expression" {
                            let mut frame = HashMap::new();
                            if let Some(params) = arg.child_by_field_name("parameters") {
                                for p in named_children(params) {
                                    let pat = if p.kind() == "parameter" {
                                        p.child_by_field_name("pattern")
                                    } else {
                                        Some(p)
                                    };
                                    if let Some(pat) = pat {
                                        frame.insert(
                                            text_of(pat, self.src)
                                                .trim_start_matches("mut ")
                                                .to_string(),
                                            prefix.clone(),
                                        );
                                    }
                                }
                            }
                            scope.push(frame);
                            if let Some(body) = arg.child_by_field_name("body") {
                                self.walk(body, scope);
                            }
                            scope.pop();
                        } else {
                            self.walk(arg, scope);
                        }
                    }
                    return;
                }
            }
            _ => {}
        }
        for c in named_children(node) {
            self.walk(c, scope);
        }
        if node.kind() == "call_expression" {
            self.on_call(node, scope);
        }
    }

    fn on_call(&mut self, call: Node, scope: &[HashMap<String, String>]) {
        let args = call_args(call);
        if let Some(path) = self.path_call(call) {
            let last = path.rsplit("::").next().unwrap_or(path);
            if path.ends_with("inertia::render") || (path == "render" && self.bare_render) {
                if let Some(a) = args.first() {
                    self.push_ref(RefKind::Page, *a);
                }
            } else if last == "view" && (path == "view" || path.ends_with("view::view")) {
                if let Some(a) = args.first() {
                    self.push_ref(RefKind::View { optional: false }, *a);
                }
            } else if path.ends_with("Rule::unique") || path.ends_with("Rule::exists") {
                self.table_refs(&args);
            }
            return;
        }
        let Some((recv, m)) = self.method(call) else {
            return;
        };
        if (m == "get" || m == "require")
            && recv.kind() == "identifier"
            && self.env_idents.contains(text_of(recv, self.src))
        {
            if let Some(a) = args.first() {
                self.push_ref(
                    RefKind::Env {
                        required: m == "require",
                    },
                    *a,
                );
            }
            return;
        }
        if (m == "create" || m == "table")
            && args.len() == 2
            && args[1].kind() == "closure_expression"
            && text_of(recv, self.src).contains("schema")
        {
            self.on_schema(&args);
            return;
        }
        if ROUTE_METHODS.contains(&m) {
            let Some(prefix) = self.eval_router(recv, scope) else {
                return;
            };
            let (uri_node, handler) = match m {
                "fallback" => (None, args.first().copied()),
                _ => (args.first().copied(), args.get(1).copied()),
            };
            let uri = uri_node
                .and_then(|n| self.lit(n))
                .map(|l| l.0)
                .unwrap_or_else(|| "{fallback}".into());
            let methods: Vec<String> = match m {
                "get" | "view" | "inertia" | "redirect" | "permanent_redirect" => {
                    vec!["GET".into(), "HEAD".into()]
                }
                "any" | "fallback" => vec![],
                other => vec![other.to_uppercase()],
            };
            let handler = match m {
                "inertia" => {
                    if let Some(h) = handler {
                        self.push_ref(RefKind::Page, h);
                    }
                    handler
                        .and_then(|h| self.lit(h))
                        .map(|l| format!("inertia {}", l.0))
                }
                "view" => {
                    if let Some(h) = handler {
                        self.push_ref(RefKind::View { optional: false }, h);
                    }
                    handler
                        .and_then(|h| self.lit(h))
                        .map(|l| format!("view {}", l.0))
                }
                "redirect" | "permanent_redirect" => Some("redirect".into()),
                _ => handler.map(|h| match h.kind() {
                    "identifier" | "scoped_identifier" => format!("@{}", text_of(h, self.src)),
                    _ => "Closure".into(),
                }),
            };
            self.facts.routes.push(RouteDef {
                name: None,
                uri: join_uri(&prefix, &uri),
                methods,
                handler,
                location: Some(
                    uri_node
                        .map(|n| self.loc(n))
                        .unwrap_or_else(|| self.loc(call)),
                ),
                from_route_list: false,
            });
        }
    }

    fn table_refs(&mut self, args: &[Node]) {
        if let Some(t) = args.first() {
            let table = self.lit(*t).map(|l| l.0);
            self.push_ref(RefKind::Table, *t);
            if let (Some(table), Some(c)) = (table, args.get(1)) {
                self.push_ref(RefKind::Column { table }, *c);
            }
        }
    }

    fn on_attribute(&mut self, node: Node) {
        static ENV: OnceLock<Regex> = OnceLock::new();
        static RULE: OnceLock<Regex> = OnceLock::new();
        let env = ENV.get_or_init(|| Regex::new(r#"^#\[\s*env\s*\(\s*"([^"\n]*)""#).unwrap());
        let rule = RULE.get_or_init(|| {
            Regex::new(r#"\b(?:unique|exists)\s*\(\s*"([^"\n]*)"(?:\s*,\s*"([^"\n]*)")?"#).unwrap()
        });
        let text = text_of(node, self.src);
        let base = node.start_byte();
        if let Some(c) = env.captures(text) {
            let m = c.get(1).unwrap();
            let required = text.contains("required");
            self.facts.refs.push(Ref {
                kind: RefKind::Env { required },
                value: m.as_str().to_string(),
                span: self.li.span(base + m.start(), base + m.end()),
            });
            return;
        }
        if text.contains("validate") {
            for c in rule.captures_iter(text) {
                let t = c.get(1).unwrap();
                self.facts.refs.push(Ref {
                    kind: RefKind::Table,
                    value: t.as_str().to_string(),
                    span: self.li.span(base + t.start(), base + t.end()),
                });
                if let Some(col) = c.get(2) {
                    self.facts.refs.push(Ref {
                        kind: RefKind::Column {
                            table: t.as_str().to_string(),
                        },
                        value: col.as_str().to_string(),
                        span: self.li.span(base + col.start(), base + col.end()),
                    });
                }
            }
        }
    }

    fn on_schema(&mut self, args: &[Node]) {
        let Some((table, _, _)) = self.lit(args[0]) else {
            return;
        };
        let closure = args[1];
        let param = closure
            .child_by_field_name("parameters")
            .and_then(|p| named_children(p).into_iter().next())
            .map(|p| {
                let pat = if p.kind() == "parameter" {
                    p.child_by_field_name("pattern").unwrap_or(p)
                } else {
                    p
                };
                text_of(pat, self.src).to_string()
            });
        let mut columns = BTreeSet::new();
        if let (Some(param), Some(body)) = (param, closure.child_by_field_name("body")) {
            for n in descendants(body) {
                if n.kind() != "call_expression" {
                    continue;
                }
                let Some((recv, m)) = self.method(n) else {
                    continue;
                };
                if text_of(recv, self.src) != param {
                    continue;
                }
                let first = call_args(n)
                    .into_iter()
                    .next()
                    .and_then(|a| self.lit(a))
                    .map(|l| l.0);
                columns.extend(columns_for(m, first.as_deref()));
            }
        }
        let location = self.loc(args[0]);
        self.facts
            .tables
            .push((table, TableDef { columns, location }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn routes_handlers_and_refs() {
        let src = r#"use laravel::prelude::*;
use crate::http::handlers::{posts, welcome};

pub fn routes(route: &mut Router) {
    route.get("/", welcome::show);
    route.prefix("/admin").group(|route| {
        route.get("/posts/{post}", posts::show);
    });
    route.inertia("/about", "About");
    route.view("/terms", "legal.terms");
    route.fallback(async || laravel::abort(404));
}
"#;
        let f = analyze(
            &PathBuf::from("src/routes/web.rs"),
            src,
            Some("app::routes::web"),
        );
        let uris: Vec<(&str, Option<&str>)> = f
            .routes
            .iter()
            .map(|r| (r.uri.as_str(), r.handler.as_deref()))
            .collect();
        assert!(uris.contains(&("/", Some("@welcome::show"))));
        assert!(uris.contains(&("/admin/posts/{post}", Some("@posts::show"))));
        assert!(uris.contains(&("/about", Some("inertia About"))));
        assert!(
            f.refs
                .iter()
                .any(|r| r.kind == RefKind::Page && r.value == "About")
        );
        assert!(
            f.refs
                .iter()
                .any(|r| matches!(r.kind, RefKind::View { .. }) && r.value == "legal.terms")
        );
        assert_eq!(f.handlers[0].path, "app::routes::web::routes");
    }

    #[test]
    fn handler_refs_env_rules_and_schema() {
        let src = r#"use laravel::inertia::{self, Page, props};
use laravel::view::View;

pub async fn show(user: User) -> Page {
    inertia::render("Users/Show", props! { user })
}
pub async fn about() -> View { view("about", ()) }

#[derive(Clone, Section)]
pub struct Stripe {
    #[env("STRIPE_KEY", required)]
    pub key: String,
}

#[laravel::input]
pub struct StorePost {
    #[validate(required, unique("posts", "slug"))]
    slug: String,
}

fn section(env: &Env) -> u64 { env.get::<u64>("SESSION_LIFETIME").unwrap_or(120) }

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema().create("posts", |table| {
        table.id();
        table.string("slug").unique();
        table.timestamps();
    }).await
}
"#;
        let f = analyze(
            &PathBuf::from("src/http/handlers/users.rs"),
            src,
            Some("app::http::handlers::users"),
        );
        let has = |k: &RefKind, v: &str| f.refs.iter().any(|r| &r.kind == k && r.value == v);
        assert!(has(&RefKind::Page, "Users/Show"));
        assert!(has(&RefKind::View { optional: false }, "about"));
        assert!(has(&RefKind::Env { required: true }, "STRIPE_KEY"));
        assert!(has(&RefKind::Env { required: false }, "SESSION_LIFETIME"));
        assert!(has(&RefKind::Table, "posts"));
        assert!(has(
            &RefKind::Column {
                table: "posts".into()
            },
            "slug"
        ));
        let g = analyze(
            &PathBuf::from("database/migrations/x.rs"),
            "laravel::cache::tables!();\n",
            None,
        );
        assert!(g.tables.iter().any(|(n, _)| n == "cache_locks"));
        let (t, def) = &f.tables[0];
        assert_eq!(t, "posts");
        assert!(def.columns.contains("slug") && def.columns.contains("created_at"));
        assert!(
            f.handlers
                .iter()
                .any(|h| h.path == "app::http::handlers::users::show")
        );
    }
}

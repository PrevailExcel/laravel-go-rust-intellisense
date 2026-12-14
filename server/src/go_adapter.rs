//! Laravel Go: reads routes, pages, views, route names, env keys, rule
//! tables and migrations from Go source with tree-sitter-go.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use tree_sitter::Node;

use crate::model::{FileFacts, Location, Ref, RefKind, RouteDef, TableDef};
use crate::text::{LineIndex, unquote};
use crate::ts::{call_args, descendants, named_children, parse, text_of};

#[derive(Debug, Clone, Default)]
struct RouterCtx {
    name: String,
    uri: String,
}

const ROUTER_CHAIN: &[&str] = &[
    "Prefix",
    "Name",
    "Domain",
    "Middleware",
    "Precognitive",
    "Without",
    "WithHead",
    "JSON",
    "Limits",
    "Timeout",
    "Where",
];

const ROUTE_METHODS: &[&str] = &[
    "Get",
    "Post",
    "Put",
    "Patch",
    "Delete",
    "Options",
    "Any",
    "Match",
    "Handle",
    "Redirect",
    "PermanentRedirect",
    "View",
    "Inertia",
    "Fallback",
];

const ENV_METHODS: &[&str] = &[
    "String", "Require", "Bool", "Int", "List", "Lookup", "Value",
];

pub fn analyze(path: &Path, text: &str) -> FileFacts {
    let Some(tree) = parse(tree_sitter_go::LANGUAGE.into(), text) else {
        return FileFacts::default();
    };
    let mut walker = Walker {
        path,
        src: text,
        li: LineIndex::new(text),
        facts: FileFacts::default(),
        env_idents: env_idents(tree.root_node(), text),
        route_calls: HashMap::new(),
    };
    let mut scope = vec![HashMap::new()];
    walker.walk(tree.root_node(), &mut scope);
    walker.facts
}

/// Names bound to a `*config.Env`, plus the conventional `env`.
fn env_idents(root: Node, src: &str) -> HashSet<String> {
    let mut out: HashSet<String> = ["env".to_string()].into_iter().collect();
    for n in descendants(root) {
        if n.kind() == "parameter_declaration" {
            let ty = n
                .child_by_field_name("type")
                .map(|t| text_of(t, src))
                .unwrap_or("");
            if ty.trim_start_matches('*').ends_with("config.Env") {
                for c in named_children(n) {
                    if c.kind() == "identifier" {
                        out.insert(text_of(c, src).to_string());
                    }
                }
            }
        }
    }
    out
}

type Scope = Vec<HashMap<String, RouterCtx>>;

struct Walker<'a> {
    path: &'a Path,
    src: &'a str,
    li: LineIndex<'a>,
    facts: FileFacts,
    env_idents: HashSet<String>,
    /// Route-registering call node id -> (index in facts.routes, name prefix).
    route_calls: HashMap<usize, (usize, String)>,
}

impl<'a> Walker<'a> {
    fn walk(&mut self, node: Node, scope: &mut Scope) {
        match node.kind() {
            "function_declaration" | "method_declaration" | "func_literal" => {
                self.on_function(node);
                let mut frame = HashMap::new();
                let api = node.kind() == "function_declaration"
                    && node
                        .child_by_field_name("name")
                        .map(|n| text_of(n, self.src))
                        == Some("API");
                if let Some(params) = node.child_by_field_name("parameters") {
                    for p in named_children(params) {
                        let ty = p
                            .child_by_field_name("type")
                            .map(|t| text_of(t, self.src))
                            .unwrap_or("");
                        if ty.trim_start_matches('*').ends_with("routing.Router") {
                            for c in named_children(p) {
                                if c.kind() == "identifier" {
                                    let ctx = RouterCtx {
                                        name: String::new(),
                                        uri: if api { "/api".into() } else { String::new() },
                                    };
                                    frame.insert(text_of(c, self.src).to_string(), ctx);
                                }
                            }
                        }
                    }
                }
                scope.push(frame);
                for c in named_children(node) {
                    if Some(c) != node.child_by_field_name("parameters") {
                        self.walk(c, scope);
                    }
                }
                scope.pop();
                return;
            }
            "short_var_declaration" | "assignment_statement" => {
                let left = node.child_by_field_name("left");
                let right = node.child_by_field_name("right");
                if let Some(r) = right {
                    self.walk(r, scope);
                }
                if let (Some(l), Some(r)) = (left, right) {
                    let ls = named_children(l);
                    let rs = named_children(r);
                    for (lv, rv) in ls.iter().zip(rs.iter()) {
                        if lv.kind() == "identifier"
                            && let Some(ctx) = self.eval_router(*rv, scope)
                            && let Some(frame) = scope.last_mut()
                        {
                            frame.insert(text_of(*lv, self.src).to_string(), ctx);
                        }
                    }
                }
                return;
            }
            "call_expression" => {
                if let Some((operand, field)) = self.selector(node)
                    && field == "Group"
                    && let Some(ctx) = self.eval_router(operand, scope)
                {
                    self.walk(operand, scope);
                    for arg in call_args(node) {
                        if arg.kind() == "func_literal" {
                            self.walk_group_closure(arg, ctx.clone(), scope);
                        } else {
                            self.walk(arg, scope);
                        }
                    }
                    return;
                }
            }
            "keyed_element" => self.on_keyed(node),
            _ => {}
        }
        for c in named_children(node) {
            self.walk(c, scope);
        }
        if node.kind() == "call_expression" {
            self.on_call(node, scope);
        }
    }

    fn walk_group_closure(&mut self, lit: Node, ctx: RouterCtx, scope: &mut Scope) {
        let mut frame = HashMap::new();
        if let Some(params) = lit.child_by_field_name("parameters") {
            for p in named_children(params) {
                for c in named_children(p) {
                    if c.kind() == "identifier" {
                        frame.insert(text_of(c, self.src).to_string(), ctx.clone());
                    }
                }
            }
        }
        scope.push(frame);
        if let Some(body) = lit.child_by_field_name("body") {
            self.walk(body, scope);
        }
        scope.pop();
    }

    /// `operand.Field(...)` -> (operand, "Field").
    fn selector(&self, call: Node<'a>) -> Option<(Node<'a>, &'a str)> {
        let f = call.child_by_field_name("function")?;
        if f.kind() != "selector_expression" {
            return None;
        }
        Some((
            f.child_by_field_name("operand")?,
            text_of(f.child_by_field_name("field")?, self.src),
        ))
    }

    fn eval_router(&self, node: Node, scope: &Scope) -> Option<RouterCtx> {
        match node.kind() {
            "identifier" => {
                let name = text_of(node, self.src);
                scope.iter().rev().find_map(|f| f.get(name).cloned())
            }
            "parenthesized_expression" => {
                self.eval_router(named_children(node).into_iter().next()?, scope)
            }
            "call_expression" => {
                let (operand, field) = self.selector(node)?;
                if !ROUTER_CHAIN.contains(&field) {
                    return None;
                }
                let mut ctx = self.eval_router(operand, scope)?;
                let first = call_args(node)
                    .into_iter()
                    .next()
                    .and_then(|a| self.lit(a))
                    .map(|l| l.0);
                match field {
                    "Prefix" => {
                        let p = first.unwrap_or_default();
                        ctx.uri = join_uri(&ctx.uri, &p);
                    }
                    "Name" => {
                        if let Some(a) = call_args(node).into_iter().next() {
                            ctx.name.push_str(&self.name_part(a))
                        }
                    }
                    _ => {}
                }
                Some(ctx)
            }
            _ => None,
        }
    }

    /// A string literal's value and its content byte range.
    fn lit(&self, node: Node) -> Option<(String, usize, usize)> {
        match node.kind() {
            "interpreted_string_literal" | "raw_string_literal" => {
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
        let (s, e) = match self.lit(node) {
            Some((_, s, e)) => (s, e),
            None => (node.start_byte(), node.end_byte()),
        };
        Location {
            file: self.path.to_path_buf(),
            span: self.li.span(s, e),
        }
    }

    /// Name/value pairs after a route name, when every name is a literal.
    fn pair_names(&self, args: &[Node]) -> Option<Vec<String>> {
        if args.is_empty() {
            return Some(Vec::new());
        }
        if !args.len().is_multiple_of(2) {
            return None;
        }
        args.iter()
            .step_by(2)
            .map(|a| self.lit(*a).map(|l| l.0))
            .collect()
    }

    fn on_function(&mut self, node: Node) {
        // func (Page) Component() string { return "Users/Show" }
        if node.kind() != "method_declaration" {
            return;
        }
        let name = node
            .child_by_field_name("name")
            .map(|n| text_of(n, self.src));
        if name != Some("Component") {
            return;
        }
        let Some(body) = node.child_by_field_name("body") else {
            return;
        };
        for n in descendants(body) {
            if n.kind() == "return_statement" {
                for c in descendants(n) {
                    if self.push_ref(RefKind::Page, c) {
                        return;
                    }
                }
            }
        }
    }

    fn on_keyed(&mut self, node: Node) {
        let kids = named_children(node);
        if kids.len() < 2 {
            return;
        }
        let key = unwrap_literal_element(kids[0]);
        if text_of(key, self.src) == "ErrorPage" {
            let value = unwrap_literal_element(kids[kids.len() - 1]);
            self.push_ref(RefKind::Page, value);
        }
    }

    fn on_call(&mut self, call: Node, scope: &Scope) {
        let args = call_args(call);
        let Some((operand, field)) = self.selector(call) else {
            return;
        };
        let operand_text = text_of(operand, self.src);

        match (operand_text, field) {
            ("inertia", "Render") => {
                if let Some(a) = args.first() {
                    self.push_ref(RefKind::Page, *a);
                }
                return;
            }
            ("web", "View") => {
                if let Some(a) = args.first() {
                    self.push_ref(RefKind::View { optional: false }, *a);
                }
                return;
            }
            ("web", "RedirectRoute") => {
                if let Some(a) = args.first() {
                    let params = self.pair_names(&args[1..]);
                    self.push_ref(
                        RefKind::RouteName {
                            pattern: false,
                            params,
                        },
                        *a,
                    );
                }
                return;
            }
            (
                "urls",
                "Route"
                | "SignedRoute"
                | "TemporarySignedRoute"
                | "TemporarySignedRouteUntil"
                | "Has",
            ) => {
                if let Some(a) = args.get(1) {
                    let skip = match field {
                        "Route" | "SignedRoute" => Some(2),
                        "Has" => None,
                        _ => Some(3),
                    };
                    let params = match skip {
                        Some(n) if args.len() >= n => self.pair_names(&args[n..]),
                        Some(_) => None,
                        None => Some(Vec::new()),
                    };
                    self.push_ref(
                        RefKind::RouteName {
                            pattern: false,
                            params,
                        },
                        *a,
                    );
                }
                return;
            }
            ("rule", "Unique" | "Exists") => {
                if let Some(t) = args.first() {
                    let table = self.lit(*t).map(|l| l.0);
                    self.push_ref(RefKind::Table, *t);
                    if let (Some(table), Some(c)) = (table, args.get(1)) {
                        self.push_ref(RefKind::Column { table }, *c);
                    }
                }
                return;
            }
            ("schema", "Create" | "Table") => {
                self.on_schema(&args);
                return;
            }
            _ => {}
        }

        if let Some(helper) = crate::framework_tables::go_helper(operand_text, field) {
            let location = self.loc(call);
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
            return;
        }

        if field == "RouteIs" {
            for a in &args {
                self.push_ref(
                    RefKind::RouteName {
                        pattern: true,
                        params: None,
                    },
                    *a,
                );
            }
            return;
        }

        if operand.kind() == "identifier"
            && self.env_idents.contains(operand_text)
            && ENV_METHODS.contains(&field)
        {
            if let Some(a) = args.first() {
                self.push_ref(
                    RefKind::Env {
                        required: field == "Require",
                    },
                    *a,
                );
            }
            return;
        }

        if field == "Name"
            && let Some((idx, prefix)) = self.route_calls.get(&operand.id()).cloned()
        {
            if let Some(a) = args.first() {
                let name = normalize_dynamic(&format!("{prefix}{}", self.name_part(*a)));
                let loc = self.loc(*a);
                let route = &mut self.facts.routes[idx];
                route.name = Some(name);
                route.location = Some(loc);
            }
            return;
        }

        if field == "Resource" || field == "Singleton" {
            if let Some(ctx) = self.eval_router(operand, scope) {
                self.on_resource(field == "Singleton", &ctx, &args);
            }
            return;
        }

        if ROUTE_METHODS.contains(&field) {
            let Some(ctx) = self.eval_router(operand, scope) else {
                return;
            };
            let (uri_node, methods): (Option<Node>, Vec<String>) = match field {
                "Match" => (
                    args.get(1).copied(),
                    self.string_list(args.first().copied()),
                ),
                "Any" => (args.first().copied(), vec![]),
                "Fallback" => (None, vec![]),
                "Get" | "View" | "Inertia" | "Redirect" | "PermanentRedirect" => {
                    (args.first().copied(), vec!["GET".into(), "HEAD".into()])
                }
                "Handle" => (args.first().copied(), vec![]),
                other => (args.first().copied(), vec![other.to_uppercase()]),
            };
            let uri = uri_node
                .and_then(|n| self.lit(n))
                .map(|l| l.0)
                .unwrap_or_else(|| "{fallback}".into());
            let uri = if field == "Handle" {
                uri.split_once(' ')
                    .map(|(_, p)| p.to_string())
                    .unwrap_or(uri)
            } else {
                uri
            };
            if field == "Inertia"
                && let Some(a) = args.get(1)
            {
                self.push_ref(RefKind::Page, *a);
            }
            if field == "View"
                && let Some(a) = args.get(1)
            {
                self.push_ref(RefKind::View { optional: false }, *a);
            }
            let handler = match field {
                "Inertia" => args
                    .get(1)
                    .and_then(|a| self.lit(*a))
                    .map(|l| format!("inertia {}", l.0)),
                "View" => args
                    .get(1)
                    .and_then(|a| self.lit(*a))
                    .map(|l| format!("view {}", l.0)),
                "Redirect" | "PermanentRedirect" => Some("redirect".into()),
                _ => args
                    .last()
                    .filter(|_| field != "Fallback" || !args.is_empty())
                    .map(|a| handler_label(text_of(*a, self.src))),
            };
            let location = uri_node
                .map(|n| self.loc(n))
                .or_else(|| Some(self.loc(call)));
            self.facts.routes.push(RouteDef {
                name: None,
                uri: join_uri(&ctx.uri, &uri),
                methods,
                handler,
                location,
                from_route_list: false,
            });
            self.route_calls
                .insert(call.id(), (self.facts.routes.len() - 1, ctx.name.clone()));
        }
    }

    /// A name argument: a literal, or `*suffix` when it is built at runtime
    /// (`name + "users.edit"`), so refs ending in the suffix are accepted.
    fn name_part(&self, node: Node) -> String {
        if let Some((v, _, _)) = self.lit(node) {
            return v;
        }
        if node.kind() == "binary_expression"
            && let Some(right) = node.child_by_field_name("right")
            && let Some((v, _, _)) = self.lit(right)
        {
            return format!("*{v}");
        }
        "*".into()
    }

    fn string_list(&self, node: Option<Node>) -> Vec<String> {
        let Some(node) = node else { return vec![] };
        descendants(node)
            .into_iter()
            .filter_map(|n| self.lit(n))
            .map(|l| l.0.to_uppercase())
            .collect()
    }

    fn on_resource(&mut self, singleton: bool, ctx: &RouterCtx, args: &[Node]) {
        let Some(name_node) = args.first() else {
            return;
        };
        let Some((name, _, _)) = self.lit(*name_node) else {
            return;
        };
        let name = name.trim_matches('/').to_string();
        let mut actions: Vec<String> = Vec::new();
        let mut parameter: Option<String> = None;
        if let Some(lit) = args.get(1) {
            for n in descendants(*lit) {
                if n.kind() == "keyed_element" {
                    let kids = named_children(n);
                    if kids.len() < 2 {
                        continue;
                    }
                    let key = text_of(unwrap_literal_element(kids[0]), self.src).to_string();
                    if key == "Parameter" {
                        parameter = self
                            .lit(unwrap_literal_element(kids[kids.len() - 1]))
                            .map(|l| l.0);
                    } else {
                        actions.push(key.to_lowercase());
                    }
                }
            }
        }
        let parameter = parameter.unwrap_or_else(|| singular(&name).replace('-', "_"));
        let collection = format!("/{name}");
        let member = if singleton {
            collection.clone()
        } else {
            format!("{collection}/{{{parameter}}}")
        };
        let table: &[(&str, &[&str], String)] = &[
            ("index", &["GET", "HEAD"], collection.clone()),
            ("create", &["GET", "HEAD"], format!("{collection}/create")),
            ("store", &["POST"], collection.clone()),
            ("show", &["GET", "HEAD"], member.clone()),
            ("edit", &["GET", "HEAD"], format!("{member}/edit")),
            ("update", &["PUT", "PATCH"], member.clone()),
            ("destroy", &["DELETE"], member.clone()),
        ];
        let location = self.loc(*name_node);
        for (action, methods, uri) in table {
            if singleton && *action == "index" {
                continue;
            }
            if !actions.iter().any(|a| a == action) {
                continue;
            }
            self.facts.routes.push(RouteDef {
                name: Some(format!("{}{}.{}", ctx.name, name, action)),
                uri: join_uri(&ctx.uri, uri),
                methods: methods.iter().map(|m| m.to_string()).collect(),
                handler: None,
                location: Some(location.clone()),
                from_route_list: false,
            });
        }
    }

    fn on_schema(&mut self, args: &[Node]) {
        let Some(table_node) = args.get(1) else {
            return;
        };
        let Some((table, _, _)) = self.lit(*table_node) else {
            return;
        };
        let mut columns = std::collections::BTreeSet::new();
        if let Some(func) = args.get(2).filter(|f| f.kind() == "func_literal") {
            let param = func
                .child_by_field_name("parameters")
                .and_then(|p| named_children(p).into_iter().next())
                .and_then(|p| {
                    named_children(p)
                        .into_iter()
                        .find(|c| c.kind() == "identifier")
                })
                .map(|p| text_of(p, self.src).to_string());
            if let (Some(param), Some(body)) = (param, func.child_by_field_name("body")) {
                for n in descendants(body) {
                    if n.kind() != "call_expression" {
                        continue;
                    }
                    let Some((op, method)) = self.selector(n) else {
                        continue;
                    };
                    if text_of(op, self.src) != param {
                        continue;
                    }
                    let first = call_args(n)
                        .into_iter()
                        .next()
                        .and_then(|a| self.lit(a))
                        .map(|l| l.0);
                    columns.extend(columns_for(method, first.as_deref()));
                }
            }
        }
        let location = self.loc(*table_node);
        self.facts
            .tables
            .push((table, TableDef { columns, location }));
    }
}

/// `admin.*users.edit` -> `*users.edit`: once part of a name is dynamic only
/// the literal tail after it is known.
fn normalize_dynamic(name: &str) -> String {
    match name.rfind('*') {
        Some(i) => format!("*{}", &name[i + 1..]),
        None => name.to_string(),
    }
}

fn unwrap_literal_element(node: Node) -> Node {
    if node.kind() == "literal_element" {
        named_children(node).into_iter().next().unwrap_or(node)
    } else {
        node
    }
}

/// The handler as route:list shows it: `welcome.Show`.
fn handler_label(expr: &str) -> String {
    if expr.starts_with("func") {
        "Closure".into()
    } else {
        expr.trim_start_matches('&').to_string()
    }
}

pub fn join_uri(prefix: &str, uri: &str) -> String {
    if prefix.is_empty() {
        return uri.to_string();
    }
    let p = prefix.trim_end_matches('/');
    let u = uri.trim_start_matches('/');
    if u.is_empty() {
        p.to_string()
    } else {
        format!("{p}/{u}")
    }
}

pub fn singular(word: &str) -> String {
    if let Some(stem) = word.strip_suffix("ies") {
        format!("{stem}y")
    } else if word.ends_with("sses")
        || word.ends_with("xes")
        || word.ends_with("ches")
        || word.ends_with("shes")
    {
        word[..word.len() - 2].to_string()
    } else if let Some(stem) = word.strip_suffix('s').filter(|_| !word.ends_with("ss")) {
        stem.to_string()
    } else {
        word.to_string()
    }
}

/// Columns a schema blueprint call adds. Shared by both adapters (Go names are
/// PascalCase, Rust snake_case; both are compared case-insensitively).
pub fn columns_for(method: &str, first: Option<&str>) -> Vec<String> {
    let m = method.to_lowercase().replace('_', "");
    if m.starts_with("drop")
        || m.starts_with("rename")
        || matches!(
            m.as_str(),
            "index"
                | "unique"
                | "primary"
                | "foreign"
                | "fulltext"
                | "spatialindex"
                | "after"
                | "comment"
                | "default"
        )
    {
        return vec![];
    }
    match m.as_str() {
        "id" | "increments" | "bigincrements" if first.is_none() => vec!["id".into()],
        "timestamps" | "timestampstz" | "nullabletimestamps" => {
            vec!["created_at".into(), "updated_at".into()]
        }
        "remembertoken" => vec!["remember_token".into()],
        "softdeletes" | "softdeletestz" => vec![first.unwrap_or("deleted_at").to_string()],
        "morphs" | "nullablemorphs" | "uuidmorphs" | "ulidmorphs" | "nullableuuidmorphs"
        | "nullableulidmorphs" => first
            .map(|f| vec![format!("{f}_id"), format!("{f}_type")])
            .unwrap_or_default(),
        _ => first.map(|f| vec![f.to_string()]).unwrap_or_default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn run(src: &str) -> FileFacts {
        analyze(&PathBuf::from("routes/web.go"), src)
    }

    #[test]
    fn routes_with_groups_names_and_resources() {
        let f = run(r#"package routes
func Web(route *routing.Router, cfg *config.Config) {
    route.Get("/", welcome.Show).Name("home")
    admin := route.Prefix("/admin").Name("admin.")
    admin.Get("/users", adminusers.Index).Name("users.index")
    route.Name("blog.").Prefix("/blog").Group(func(route *routing.Router) {
        route.Get("/{post:slug}", posts.Show).Name("show")
    })
    route.Resource("photos", routing.Resource{Index: photos.Index, Show: photos.Show})
    route.Inertia("/about", "About")
}
func API(route *routing.Router, cfg *config.Config) {
    route.Get("/version", version).Name("version")
}"#);
        let names: Vec<(String, String)> = f
            .routes
            .iter()
            .map(|r| (r.name.clone().unwrap_or_default(), r.uri.clone()))
            .collect();
        assert!(names.contains(&("home".into(), "/".into())));
        assert!(names.contains(&("admin.users.index".into(), "/admin/users".into())));
        assert!(names.contains(&("blog.show".into(), "/blog/{post:slug}".into())));
        assert!(names.contains(&("photos.index".into(), "/photos".into())));
        assert!(names.contains(&("photos.show".into(), "/photos/{photo}".into())));
        assert!(!names.iter().any(|(n, _)| n == "photos.store"));
        assert!(names.contains(&("version".into(), "/api/version".into())));
        assert!(
            f.refs
                .iter()
                .any(|r| r.kind == RefKind::Page && r.value == "About")
        );
        let d = run(r#"package m
func R(route *routing.Router, name string) { route.Get("/x", h).Name(name + "login-security.edit") }"#);
        assert_eq!(d.routes[0].name.as_deref(), Some("*login-security.edit"));
    }

    #[test]
    fn references_in_handlers() {
        let f = run(r#"package users
func Show(r *web.Request) *web.Response {
    link, _ := urls.Route(r, "users.show", "user", 7)
    _ = urls.Has(r, "dashboard")
    if r.RouteIs("admin.*") {}
    _ = env.String("SESSION_DOMAIN", "")
    _ = web.View("posts.create", nil)
    _ = rule.Unique("posts", "slug")
    return inertia.Render("Users/Show", inertia.Props{"link": link})
}
func configure(cfg *config.Config, e *config.Env) { _ = e.Require("STRIPE_KEY") }
type ShowPage struct{}
func (ShowPage) Component() string { return "Users/Show" }
var o = laravel.Options{Middleware: inertia.Middleware{ErrorPage: "Error"}}"#);
        let has = |k: &RefKind, v: &str| f.refs.iter().any(|r| &r.kind == k && r.value == v);
        assert!(has(
            &RefKind::RouteName {
                pattern: false,
                params: Some(vec!["user".into()])
            },
            "users.show"
        ));
        assert!(has(
            &RefKind::RouteName {
                pattern: false,
                params: Some(vec![])
            },
            "dashboard"
        ));
        assert!(has(
            &RefKind::RouteName {
                pattern: true,
                params: None
            },
            "admin.*"
        ));
        assert!(has(&RefKind::Env { required: false }, "SESSION_DOMAIN"));
        assert!(has(&RefKind::Env { required: true }, "STRIPE_KEY"));
        assert!(has(&RefKind::View { optional: false }, "posts.create"));
        assert!(has(&RefKind::Table, "posts"));
        assert!(has(
            &RefKind::Column {
                table: "posts".into()
            },
            "slug"
        ));
        assert_eq!(
            f.refs
                .iter()
                .filter(|r| r.kind == RefKind::Page && r.value == "Users/Show")
                .count(),
            2
        );
        assert!(has(&RefKind::Page, "Error"));
        let r = f.refs.iter().find(|r| r.value == "Users/Show").unwrap();
        assert_eq!(r.span.line, 8);
    }

    #[test]
    fn migrations_define_tables() {
        let f = run(r#"package migrations
func createUsersTable(ctx context.Context) error {
    return schema.Create(ctx, "users", func(table *schema.Blueprint) {
        table.ID()
        table.String("email").Unique()
        table.Timestamps()
        table.Index("email")
    })
}"#);
        let (name, t) = &f.tables[0];
        assert_eq!(name, "users");
        let g = run(
            "package migrations\nfunc c(ctx context.Context) error { return queue.CreateTables(ctx) }",
        );
        assert!(
            g.tables
                .iter()
                .any(|(n, t)| n == "failed_jobs" && t.columns.contains("job_id"))
        );
        let cols: Vec<&str> = t.columns.iter().map(|s| s.as_str()).collect();
        assert_eq!(cols, vec!["created_at", "email", "id", "updated_at"]);
    }
}

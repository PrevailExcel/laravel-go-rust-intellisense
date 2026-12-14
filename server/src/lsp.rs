//! The language server: stdio LSP over the index.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::Result;
use crossbeam_channel::{Receiver, Sender, after, select, unbounded};
use lsp_server::{Connection, ExtractError, Message, Notification, Request, RequestId, Response};
use lsp_types::notification::Notification as _;
use lsp_types::request::Request as _;
use lsp_types::*;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::analysis::{self, Diag, Edit, Severity};
use crate::model::{Index, Location as Loc, RouteDef};
use crate::project::{self, Detected, FileRole};
use crate::text::LineIndex;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    /// Run the app's `route:list --json` in the background for exact routes.
    pub route_list: bool,
    /// Override the command, such as `go run ./cmd/app route:list --json`.
    pub route_list_command: Option<String>,
    pub route_list_timeout_secs: u64,
    /// Show the information-level note for optional env keys missing from .env.example.
    pub env_info: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            route_list: true,
            route_list_command: None,
            route_list_timeout_secs: 300,
            env_info: true,
        }
    }
}

struct ProjectState {
    detected: Detected,
    index: Index,
    listed: Option<Vec<RouteDef>>,
    running: bool,
    due: Option<Instant>,
    route_list_error: Option<String>,
}

pub const REFRESH_COMMAND: &str = "laravel-go-rust.refreshRoutes";
pub const STATUS_METHOD: &str = "laravelGoRust/status";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Status {
    projects: Vec<ProjectStatus>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ProjectStatus {
    root: String,
    framework: String,
    version: Option<String>,
    routes: usize,
    pages: usize,
    views: usize,
    route_list: &'static str,
    message: Option<String>,
}

pub fn serve() -> Result<()> {
    let (conn, io) = Connection::stdio();
    let caps = ServerCapabilities {
        text_document_sync: Some(TextDocumentSyncCapability::Options(
            TextDocumentSyncOptions {
                open_close: Some(true),
                change: Some(TextDocumentSyncKind::FULL),
                save: Some(TextDocumentSyncSaveOptions::Supported(true)),
                ..Default::default()
            },
        )),
        completion_provider: Some(CompletionOptions {
            trigger_characters: Some(vec!["\"".into(), "/".into(), ".".into(), ":".into()]),
            ..Default::default()
        }),
        hover_provider: Some(HoverProviderCapability::Simple(true)),
        definition_provider: Some(OneOf::Left(true)),
        references_provider: Some(OneOf::Left(true)),
        code_action_provider: Some(CodeActionProviderCapability::Options(CodeActionOptions {
            code_action_kinds: Some(vec![CodeActionKind::QUICKFIX]),
            ..Default::default()
        })),
        execute_command_provider: Some(ExecuteCommandOptions {
            commands: vec![REFRESH_COMMAND.into()],
            ..Default::default()
        }),
        ..Default::default()
    };
    let (id, params) = conn.initialize_start()?;
    let init: InitializeParams = serde_json::from_value(params)?;
    let result = json!({
        "capabilities": caps,
        "serverInfo": { "name": "laravel-go-rust-ls", "version": env!("CARGO_PKG_VERSION") }
    });
    conn.initialize_finish(id, result)?;

    let settings: Settings = init
        .initialization_options
        .clone()
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default();
    let mut roots: Vec<PathBuf> = init
        .workspace_folders
        .clone()
        .unwrap_or_default()
        .iter()
        .filter_map(|f| f.uri.to_file_path().ok())
        .collect();
    #[allow(deprecated)]
    if roots.is_empty()
        && let Some(p) = init.root_uri.as_ref().and_then(|u| u.to_file_path().ok())
    {
        roots.push(p);
    }
    let watch = init
        .capabilities
        .workspace
        .as_ref()
        .and_then(|w| w.did_change_watched_files.as_ref())
        .and_then(|d| d.dynamic_registration)
        .unwrap_or(false);

    let (tx, rx) = unbounded();
    let mut server = Server {
        conn,
        projects: vec![],
        docs: HashMap::new(),
        settings,
        tx,
        published: HashMap::new(),
        next_id: 1,
    };
    server.load(&roots);
    if watch {
        server.register_watchers();
    }
    server.run(rx)?;
    // The writer thread ends once every sender is gone.
    drop(server);
    io.join()?;
    Ok(())
}

struct Server {
    conn: Connection,
    projects: Vec<ProjectState>,
    docs: HashMap<PathBuf, String>,
    settings: Settings,
    tx: Sender<(usize, Result<Vec<RouteDef>, String>)>,
    published: HashMap<PathBuf, Vec<Diagnostic>>,
    next_id: i32,
}

impl Server {
    fn load(&mut self, roots: &[PathBuf]) {
        for root in roots {
            for d in project::find_projects(root) {
                if self.projects.iter().any(|p| p.detected.root == d.root) {
                    continue;
                }
                let index = project::build(&d, &self.docs, None);
                self.log(format!(
                    "{} {} at {}: {} routes, {} pages, {} views",
                    d.framework.label(),
                    d.version.clone().unwrap_or_default(),
                    d.root.display(),
                    index.static_routes.len(),
                    index.pages.len(),
                    index.views.len()
                ));
                self.projects.push(ProjectState {
                    detected: d,
                    index,
                    listed: None,
                    running: false,
                    due: None,
                    route_list_error: None,
                });
            }
        }
        if self.projects.is_empty() {
            self.log("No Laravel Go or Laravel Rust application found in the workspace.".into());
        }
        if self.settings.route_list {
            for p in &mut self.projects {
                p.due = Some(Instant::now());
            }
        }
        self.publish_all();
        self.send_status();
    }

    fn register_watchers(&mut self) {
        let globs = [
            "**/*.go",
            "**/*.rs",
            "**/resources/js/pages/**",
            "**/resources/views/**",
            "**/.env",
            "**/.env.*",
            "**/go.mod",
            "**/Cargo.toml",
            "**/Cargo.lock",
        ];
        let options = DidChangeWatchedFilesRegistrationOptions {
            watchers: globs
                .iter()
                .map(|g| FileSystemWatcher {
                    glob_pattern: GlobPattern::String((*g).into()),
                    kind: None,
                })
                .collect(),
        };
        let params = RegistrationParams {
            registrations: vec![Registration {
                id: "laravel-go-rust-watch".into(),
                method: notification::DidChangeWatchedFiles::METHOD.into(),
                register_options: serde_json::to_value(options).ok(),
            }],
        };
        let id = self.next_request_id();
        let _ = self.conn.sender.send(Message::Request(Request::new(
            id,
            request::RegisterCapability::METHOD.into(),
            params,
        )));
    }

    fn next_request_id(&mut self) -> RequestId {
        self.next_id += 1;
        RequestId::from(format!("lgr-{}", self.next_id))
    }

    fn run(&mut self, routes_rx: Receiver<(usize, Result<Vec<RouteDef>, String>)>) -> Result<()> {
        loop {
            // Checked every pass: a busy editor sends messages faster than the tick.
            self.start_due_route_lists();
            let tick = after(Duration::from_millis(400));
            select! {
                recv(self.conn.receiver) -> msg => {
                    let Ok(msg) = msg else { return Ok(()) };
                    match msg {
                        Message::Request(req) => {
                            if self.conn.handle_shutdown(&req)? {
                                return Ok(());
                            }
                            let resp = self.on_request(req);
                            self.conn.sender.send(Message::Response(resp))?;
                        }
                        Message::Notification(n) => self.on_notification(n),
                        Message::Response(_) => {}
                    }
                }
                recv(routes_rx) -> msg => {
                    if let Ok((i, result)) = msg {
                        self.on_route_list(i, result);
                    }
                }
                recv(tick) -> _ => {}
            }
        }
    }

    fn start_due_route_lists(&mut self) {
        if !self.settings.route_list {
            return;
        }
        let now = Instant::now();
        if !self
            .projects
            .iter()
            .any(|p| !p.running && p.due.is_some_and(|d| d <= now))
        {
            return;
        }
        for (i, p) in self.projects.iter_mut().enumerate() {
            if p.running || !p.due.is_some_and(|d| d <= now) {
                continue;
            }
            p.due = None;
            p.running = true;
            let root = p.detected.root.clone();
            let framework = p.detected.framework;
            let custom = self.settings.route_list_command.clone();
            let timeout = Duration::from_secs(self.settings.route_list_timeout_secs.max(10));
            let tx = self.tx.clone();
            std::thread::spawn(move || {
                let result = crate::routelist::run(&root, framework, custom.as_deref(), timeout);
                let _ = tx.send((i, result));
            });
        }
        self.send_status();
    }

    fn on_route_list(&mut self, i: usize, result: Result<Vec<RouteDef>, String>) {
        let Some(p) = self.projects.get_mut(i) else {
            return;
        };
        p.running = false;
        match result {
            Ok(routes) => {
                let n = routes.len();
                p.route_list_error = None;
                p.listed = Some(routes.clone());
                p.index.listed_routes = Some(routes);
                p.index.finalize();
                let msg = format!(
                    "route:list returned {n} routes for {}",
                    p.detected.root.display()
                );
                self.log(msg);
            }
            Err(e) => {
                p.route_list_error = Some(e.clone());
                self.log(format!("route:list failed: {e}"));
            }
        }
        self.publish_all();
        self.send_status();
    }

    fn send_status(&self) {
        let status = Status {
            projects: self
                .projects
                .iter()
                .map(|p| ProjectStatus {
                    root: p.detected.root.display().to_string(),
                    framework: p.detected.framework.label().into(),
                    version: p.detected.version.clone(),
                    routes: p.index.routes().count(),
                    pages: p.index.pages.len(),
                    views: p.index.views.len(),
                    route_list: if p.running {
                        "running"
                    } else if p.route_list_error.is_some() {
                        "failed"
                    } else if p.listed.is_some() {
                        "ok"
                    } else if self.settings.route_list {
                        "pending"
                    } else {
                        "off"
                    },
                    message: p.route_list_error.clone(),
                })
                .collect(),
        };
        let _ = self
            .conn
            .sender
            .send(Message::Notification(Notification::new(
                STATUS_METHOD.into(),
                status,
            )));
    }

    fn log(&self, message: String) {
        let params = LogMessageParams {
            typ: MessageType::INFO,
            message,
        };
        let _ = self
            .conn
            .sender
            .send(Message::Notification(Notification::new(
                notification::LogMessage::METHOD.into(),
                params,
            )));
    }

    fn project_for(&self, path: &Path) -> Option<usize> {
        self.projects
            .iter()
            .enumerate()
            .filter(|(_, p)| path.starts_with(&p.detected.root))
            .max_by_key(|(_, p)| p.detected.root.components().count())
            .map(|(i, _)| i)
    }

    fn rebuild(&mut self, i: usize) {
        let p = &mut self.projects[i];
        p.index = project::build(&p.detected, &self.docs, p.listed.clone());
    }

    /// Re-reads one changed file without walking the disk.
    fn refresh_file(&mut self, i: usize, path: &Path) {
        let p = &mut self.projects[i];
        let text = self
            .docs
            .get(path)
            .cloned()
            .or_else(|| std::fs::read_to_string(path).ok());
        match text.and_then(|t| project::analyze_file(&p.detected, path, &t)) {
            Some(facts) => {
                p.index.files.insert(path.to_path_buf(), facts);
            }
            None => {
                p.index.files.remove(path);
            }
        }
        project::rederive(&mut p.index);
    }

    fn on_notification(&mut self, n: Notification) {
        match n.method.as_str() {
            notification::DidOpenTextDocument::METHOD => {
                if let Ok(p) = serde_json::from_value::<DidOpenTextDocumentParams>(n.params)
                    && let Ok(path) = p.text_document.uri.to_file_path()
                {
                    self.docs.insert(path.clone(), p.text_document.text);
                    if let Some(i) = self.project_for(&path) {
                        self.refresh_file(i, &path);
                        self.publish_all();
                    }
                }
            }
            notification::DidChangeTextDocument::METHOD => {
                if let Ok(p) = serde_json::from_value::<DidChangeTextDocumentParams>(n.params)
                    && let (Ok(path), Some(change)) = (
                        p.text_document.uri.to_file_path(),
                        p.content_changes.into_iter().last(),
                    )
                {
                    self.docs.insert(path.clone(), change.text);
                    if let Some(i) = self.project_for(&path) {
                        self.refresh_file(i, &path);
                        self.publish_all();
                    }
                }
            }
            notification::DidSaveTextDocument::METHOD => {
                if let Ok(p) = serde_json::from_value::<DidSaveTextDocumentParams>(n.params)
                    && let Ok(path) = p.text_document.uri.to_file_path()
                {
                    self.after_disk_change(&[path]);
                }
            }
            notification::DidCloseTextDocument::METHOD => {
                if let Ok(p) = serde_json::from_value::<DidCloseTextDocumentParams>(n.params)
                    && let Ok(path) = p.text_document.uri.to_file_path()
                {
                    self.docs.remove(&path);
                    if let Some(i) = self.project_for(&path) {
                        self.refresh_file(i, &path);
                        self.publish_all();
                    }
                }
            }
            notification::DidChangeWatchedFiles::METHOD => {
                if let Ok(p) = serde_json::from_value::<DidChangeWatchedFilesParams>(n.params) {
                    let paths: Vec<PathBuf> = p
                        .changes
                        .iter()
                        .filter_map(|c| c.uri.to_file_path().ok())
                        .collect();
                    self.after_disk_change(&paths);
                }
            }
            notification::DidChangeConfiguration::METHOD => {
                if let Ok(p) = serde_json::from_value::<DidChangeConfigurationParams>(n.params) {
                    let v = p
                        .settings
                        .get("laravelGoRust")
                        .cloned()
                        .unwrap_or(p.settings);
                    if let Ok(s) = serde_json::from_value::<Settings>(v) {
                        self.settings = s;
                        self.publish_all();
                    }
                }
            }
            _ => {}
        }
    }

    fn after_disk_change(&mut self, paths: &[PathBuf]) {
        let mut touched = std::collections::BTreeSet::new();
        let mut code_changed = std::collections::BTreeSet::new();
        for path in paths {
            if let Some(i) = self.project_for(path) {
                touched.insert(i);
                let role = project::role(&self.projects[i].detected, path);
                if role == FileRole::Code {
                    code_changed.insert(i);
                }
            } else if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                if (name == "go.mod" || name == "Cargo.toml")
                    && let Some(dir) = path.parent()
                {
                    let dir = dir.to_path_buf();
                    self.load(&[dir]);
                }
            }
        }
        for i in touched {
            self.rebuild(i);
        }
        if self.settings.route_list {
            for i in code_changed {
                self.projects[i].due = Some(Instant::now() + Duration::from_secs(2));
            }
        }
        self.publish_all();
        self.send_status();
    }

    fn publish_all(&mut self) {
        let mut next: HashMap<PathBuf, Vec<Diagnostic>> = HashMap::new();
        for p in &self.projects {
            for file in p.index.files.keys() {
                let diags: Vec<Diagnostic> = analysis::diagnose(&p.index, file)
                    .into_iter()
                    .filter(|d| self.settings.env_info || d.severity != Severity::Information)
                    .map(to_lsp_diag)
                    .collect();
                if !diags.is_empty() {
                    next.insert(file.clone(), diags);
                }
            }
        }
        let mut files: Vec<PathBuf> = next.keys().cloned().collect();
        files.extend(
            self.published
                .keys()
                .filter(|k| !next.contains_key(*k))
                .cloned(),
        );
        for file in files {
            let new = next.get(&file).cloned().unwrap_or_default();
            if self.published.get(&file) == Some(&new) {
                continue;
            }
            if let Ok(uri) = Url::from_file_path(&file) {
                let params = PublishDiagnosticsParams {
                    uri,
                    diagnostics: new.clone(),
                    version: None,
                };
                let _ = self
                    .conn
                    .sender
                    .send(Message::Notification(Notification::new(
                        notification::PublishDiagnostics::METHOD.into(),
                        params,
                    )));
            }
            if new.is_empty() {
                self.published.remove(&file);
            } else {
                self.published.insert(file, new);
            }
        }
    }

    fn on_request(&mut self, req: Request) -> Response {
        let id = req.id.clone();
        let result: Result<Value> = (|| -> Result<Value> {
            match req.method.as_str() {
                request::Completion::METHOD => {
                    let p: CompletionParams = cast(req)?;
                    Ok(serde_json::to_value(
                        self.completion(p.text_document_position),
                    )?)
                }
                request::HoverRequest::METHOD => {
                    let p: HoverParams = cast(req)?;
                    Ok(serde_json::to_value(
                        self.hover(p.text_document_position_params),
                    )?)
                }
                request::GotoDefinition::METHOD => {
                    let p: GotoDefinitionParams = cast(req)?;
                    let locs = self.navigate(&p.text_document_position_params, false);
                    Ok(serde_json::to_value(GotoDefinitionResponse::Array(locs))?)
                }
                request::References::METHOD => {
                    let p: ReferenceParams = cast(req)?;
                    Ok(serde_json::to_value(
                        self.navigate(&p.text_document_position, true),
                    )?)
                }
                request::CodeActionRequest::METHOD => {
                    let p: CodeActionParams = cast(req)?;
                    Ok(serde_json::to_value(self.code_actions(p))?)
                }
                request::ExecuteCommand::METHOD => {
                    let p: ExecuteCommandParams = cast(req)?;
                    if p.command == REFRESH_COMMAND {
                        for proj in &mut self.projects {
                            proj.due = Some(Instant::now());
                        }
                        let was = self.settings.route_list;
                        self.settings.route_list = true;
                        self.start_due_route_lists();
                        self.settings.route_list = was;
                    }
                    Ok(Value::Null)
                }
                _ => Ok(Value::Null),
            }
        })();
        match result {
            Ok(v) => Response::new_ok(id, v),
            Err(e) => Response::new_err(
                id,
                lsp_server::ErrorCode::InternalError as i32,
                e.to_string(),
            ),
        }
    }

    fn locate(&self, pos: &TextDocumentPositionParams) -> Option<(usize, PathBuf)> {
        let path = pos.text_document.uri.to_file_path().ok()?;
        Some((self.project_for(&path)?, path))
    }

    fn completion(&self, pos: TextDocumentPositionParams) -> Option<CompletionResponse> {
        let (i, path) = self.locate(&pos)?;
        let text = self
            .docs
            .get(&path)
            .cloned()
            .or_else(|| std::fs::read_to_string(&path).ok())?;
        let li = LineIndex::new(&text);
        let line_text = li.line_text(pos.position.line as usize);
        let cursor =
            li.offset(pos.position.line, pos.position.character) - li.offset(pos.position.line, 0);
        let prefix = &line_text[..cursor.min(line_text.len())];
        let p = &self.projects[i];
        let is_template = path.extension().is_some_and(|e| e == "html");
        let ctx = analysis::completion_context(p.detected.framework, is_template, prefix, &text)?;
        let rest = &line_text[cursor.min(line_text.len())..];
        let tail = rest
            .find('"')
            .filter(|n| !rest[..*n].contains(char::is_whitespace))
            .map(|n| crate::text::utf16_len(&rest[..n]))
            .unwrap_or(0);
        let range = Range {
            start: Position {
                line: pos.position.line,
                character: ctx.start,
            },
            end: Position {
                line: pos.position.line,
                character: pos.position.character + tail,
            },
        };
        let items = analysis::complete(&p.index, &ctx.want)
            .into_iter()
            .map(|it| CompletionItem {
                label: it.label.clone(),
                detail: Some(it.detail),
                kind: Some(match it.kind {
                    "file" => CompletionItemKind::FILE,
                    "function" => CompletionItemKind::FUNCTION,
                    "constant" => CompletionItemKind::CONSTANT,
                    "struct" => CompletionItemKind::STRUCT,
                    "field" => CompletionItemKind::FIELD,
                    _ => CompletionItemKind::REFERENCE,
                }),
                filter_text: Some(it.label.clone()),
                text_edit: Some(CompletionTextEdit::Edit(TextEdit {
                    range,
                    new_text: it.label,
                })),
                ..Default::default()
            })
            .collect();
        Some(CompletionResponse::List(CompletionList {
            is_incomplete: false,
            items,
        }))
    }

    fn hover(&self, pos: TextDocumentPositionParams) -> Option<Hover> {
        let (i, path) = self.locate(&pos)?;
        let index = &self.projects[i].index;
        let r = analysis::ref_at(index, &path, pos.position.line, pos.position.character)?;
        let text = analysis::hover(index, r)?;
        Some(Hover {
            contents: HoverContents::Markup(MarkupContent {
                kind: MarkupKind::Markdown,
                value: text,
            }),
            range: Some(span_range(r.span)),
        })
    }

    fn navigate(&self, pos: &TextDocumentPositionParams, refs: bool) -> Vec<Location> {
        let Some((i, path)) = self.locate(pos) else {
            return vec![];
        };
        let index = &self.projects[i].index;
        let Some(r) = analysis::ref_at(index, &path, pos.position.line, pos.position.character)
        else {
            return vec![];
        };
        let locs = if refs {
            analysis::references(index, r)
        } else {
            analysis::definition(index, r)
        };
        locs.into_iter().filter_map(to_lsp_location).collect()
    }

    fn code_actions(&self, p: CodeActionParams) -> Vec<CodeActionOrCommand> {
        let Ok(path) = p.text_document.uri.to_file_path() else {
            return vec![];
        };
        let Some(i) = self.project_for(&path) else {
            return vec![];
        };
        let index = &self.projects[i].index;
        let mut out = Vec::new();
        for d in analysis::diagnose(index, &path) {
            let r = span_range(d.span);
            if r.end < p.range.start || r.start > p.range.end {
                continue;
            }
            for (n, fix) in d.fixes.iter().enumerate() {
                let (title, edit) = analysis::fix_edit(index, fix);
                let Some(edit) = workspace_edit(&p.text_document.uri, r, edit) else {
                    continue;
                };
                out.push(CodeActionOrCommand::CodeAction(CodeAction {
                    title,
                    kind: Some(CodeActionKind::QUICKFIX),
                    diagnostics: Some(vec![to_lsp_diag(d.clone())]),
                    edit: Some(edit),
                    is_preferred: Some(n == 0),
                    ..Default::default()
                }));
            }
        }
        out
    }
}

fn cast<T: serde::de::DeserializeOwned>(req: Request) -> Result<T> {
    let method = req.method.clone();
    req.extract::<T>(&method)
        .map(|(_, p)| p)
        .map_err(|e| match e {
            ExtractError::JsonError { error, .. } => anyhow::anyhow!(error),
            ExtractError::MethodMismatch(r) => anyhow::anyhow!("unexpected method {}", r.method),
        })
}

fn span_range(s: crate::model::Span) -> Range {
    Range {
        start: Position {
            line: s.line,
            character: s.start,
        },
        end: Position {
            line: s.line,
            character: s.end,
        },
    }
}

fn to_lsp_location(l: Loc) -> Option<Location> {
    Some(Location {
        uri: Url::from_file_path(&l.file).ok()?,
        range: span_range(l.span),
    })
}

fn to_lsp_diag(d: Diag) -> Diagnostic {
    Diagnostic {
        range: span_range(d.span),
        severity: Some(match d.severity {
            Severity::Error => DiagnosticSeverity::ERROR,
            Severity::Warning => DiagnosticSeverity::WARNING,
            Severity::Information => DiagnosticSeverity::INFORMATION,
            Severity::Hint => DiagnosticSeverity::HINT,
        }),
        code: Some(NumberOrString::String(d.code.into())),
        source: Some("laravel-go-rust".into()),
        message: d.message,
        ..Default::default()
    }
}

fn workspace_edit(doc: &Url, at: Range, edit: Edit) -> Option<WorkspaceEdit> {
    let changes: Vec<DocumentChangeOperation> = match edit {
        Edit::Replace { with } => vec![DocumentChangeOperation::Edit(TextDocumentEdit {
            text_document: OptionalVersionedTextDocumentIdentifier {
                uri: doc.clone(),
                version: None,
            },
            edits: vec![OneOf::Left(TextEdit {
                range: at,
                new_text: with,
            })],
        })],
        Edit::CreateFile { path, content } => {
            let uri = Url::from_file_path(&path).ok()?;
            vec![
                DocumentChangeOperation::Op(ResourceOp::Create(CreateFile {
                    uri: uri.clone(),
                    options: Some(CreateFileOptions {
                        overwrite: Some(false),
                        ignore_if_exists: Some(true),
                    }),
                    annotation_id: None,
                })),
                DocumentChangeOperation::Edit(TextDocumentEdit {
                    text_document: OptionalVersionedTextDocumentIdentifier { uri, version: None },
                    edits: vec![OneOf::Left(TextEdit {
                        range: Range::default(),
                        new_text: content,
                    })],
                }),
            ]
        }
        Edit::Append { path, text, create } => {
            let uri = Url::from_file_path(&path).ok()?;
            let existing = std::fs::read_to_string(&path).unwrap_or_default();
            let li = LineIndex::new(&existing);
            let last = existing.matches('\n').count();
            let end = Position {
                line: last as u32,
                character: crate::text::utf16_len(li.line_text(last)),
            };
            let mut ops = Vec::new();
            if create {
                ops.push(DocumentChangeOperation::Op(ResourceOp::Create(
                    CreateFile {
                        uri: uri.clone(),
                        options: Some(CreateFileOptions {
                            overwrite: Some(false),
                            ignore_if_exists: Some(true),
                        }),
                        annotation_id: None,
                    },
                )));
            }
            ops.push(DocumentChangeOperation::Edit(TextDocumentEdit {
                text_document: OptionalVersionedTextDocumentIdentifier { uri, version: None },
                edits: vec![OneOf::Left(TextEdit {
                    range: Range { start: end, end },
                    new_text: text,
                })],
            }));
            ops
        }
    };
    Some(WorkspaceEdit {
        document_changes: Some(DocumentChanges::Operations(changes)),
        ..Default::default()
    })
}

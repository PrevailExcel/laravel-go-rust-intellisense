//! `laravel-go-rust-ls check`: the editor's diagnostics for CI.

use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

use serde::Serialize;

use crate::analysis::{self, Severity};
use crate::project;

#[derive(Clone, Copy, PartialEq)]
pub enum Format {
    Text,
    Json,
    Github,
}

pub struct Options {
    pub format: Format,
    pub route_list: bool,
    pub route_list_command: Option<String>,
    /// Lowest severity that fails the run.
    pub fail_on: Severity,
    /// Lowest severity printed.
    pub show: Severity,
}

#[derive(Serialize)]
struct Finding<'a> {
    file: String,
    line: u32,
    column: u32,
    severity: Severity,
    code: &'a str,
    message: &'a str,
}

fn rank(s: Severity) -> u8 {
    match s {
        Severity::Error => 3,
        Severity::Warning => 2,
        Severity::Information => 1,
        Severity::Hint => 0,
    }
}

/// Returns the process exit code.
pub fn run(path: &Path, opts: &Options) -> i32 {
    let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let projects = project::find_projects(&path);
    if projects.is_empty() {
        eprintln!(
            "No Laravel Go or Laravel Rust application found in {}.",
            path.display()
        );
        return 2;
    }
    let mut failed = false;
    let mut json_out = Vec::new();
    for d in projects {
        let listed = if opts.route_list {
            match crate::routelist::run(
                &d.root,
                d.framework,
                opts.route_list_command.as_deref(),
                Duration::from_secs(900),
            ) {
                Ok(routes) => Some(routes),
                Err(e) => {
                    eprintln!("warning: {e}");
                    None
                }
            }
        } else {
            None
        };
        let index = project::build(&d, &HashMap::new(), listed);
        if opts.format == Format::Text {
            eprintln!(
                "{} {} at {}: {} routes{}, {} pages, {} views, {} env keys, {} tables",
                d.framework.label(),
                d.version
                    .clone()
                    .unwrap_or_else(|| "(unknown version)".into()),
                d.root.display(),
                index.routes().count(),
                if index.has_route_list() {
                    " (route:list)"
                } else {
                    ""
                },
                index.pages.len(),
                index.views.len(),
                index.env.len(),
                index.tables.len()
            );
        }
        let mut total = Vec::new();
        for file in index.files.keys() {
            for diag in analysis::diagnose(&index, file) {
                if rank(diag.severity) >= rank(opts.fail_on) {
                    failed = true;
                }
                if rank(diag.severity) < rank(opts.show) {
                    continue;
                }
                let rel = analysis::rel_path(&d.root, file);
                let shown = path
                    .strip_prefix(&path)
                    .ok()
                    .map(|_| {
                        file.strip_prefix(&path)
                            .unwrap_or(file)
                            .to_string_lossy()
                            .replace('\\', "/")
                    })
                    .unwrap_or(rel);
                match opts.format {
                    Format::Text => println!(
                        "{}:{}:{}: {} [{}] {}",
                        shown,
                        diag.span.line + 1,
                        diag.span.start + 1,
                        match diag.severity {
                            Severity::Error => "error",
                            Severity::Warning => "warning",
                            Severity::Information => "info",
                            Severity::Hint => "hint",
                        },
                        diag.code,
                        diag.message
                    ),
                    Format::Github => println!(
                        "::{} file={},line={},col={},title={}::{}",
                        match diag.severity {
                            Severity::Error => "error",
                            Severity::Warning => "warning",
                            _ => "notice",
                        },
                        shown,
                        diag.span.line + 1,
                        diag.span.start + 1,
                        diag.code,
                        diag.message.replace('%', "%25").replace('\n', "%0A")
                    ),
                    Format::Json => {}
                }
                total.push((shown, diag));
            }
        }
        if opts.format == Format::Json {
            for (file, d) in &total {
                json_out.push(serde_json::json!(Finding {
                    file: file.clone(),
                    line: d.span.line + 1,
                    column: d.span.start + 1,
                    severity: d.severity,
                    code: d.code,
                    message: &d.message,
                }));
            }
        }
        if opts.format == Format::Text {
            let diags: Vec<_> = total.iter().map(|(_, d)| d.clone()).collect();
            let c = analysis::counts(&diags);
            if c.is_empty() {
                eprintln!("No problems found.");
            } else {
                eprintln!(
                    "{}",
                    c.iter()
                        .map(|(k, v)| format!("{v} {k}"))
                        .collect::<Vec<_>>()
                        .join(", ")
                );
            }
        }
    }
    if opts.format == Format::Json {
        println!(
            "{}",
            serde_json::to_string_pretty(&json_out).unwrap_or_default()
        );
    }
    i32::from(failed)
}

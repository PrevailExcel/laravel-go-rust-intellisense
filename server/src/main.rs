//! Laravel Go & Rust IntelliSense: a language server for Laravel Go and
//! Laravel Rust applications.

mod analysis;
mod check;
mod framework_tables;
mod go_adapter;
mod lsp;
mod model;
mod project;
mod routelist;
mod rust_adapter;
mod templates;
mod text;
mod ts;

use std::path::PathBuf;
use std::time::Duration;

use analysis::Severity;

const HELP: &str = "laravel-go-rust-ls: Laravel Go & Rust IntelliSense

USAGE:
    laravel-go-rust-ls [--stdio]          Run the language server on stdio (editors start it this way)
    laravel-go-rust-ls check [PATH]       Report problems, for CI
    laravel-go-rust-ls index [PATH]       Print what was found, as JSON
    laravel-go-rust-ls --version

CHECK OPTIONS:
    --format text|json|github   Output format (default: text; github prints workflow annotations)
    --route-list                Run the app's `route:list --json` first for exact routes
    --route-list-command CMD    Command to run instead (default: `laravel route:list --json`,
                                else `go run . route:list --json` / `cargo run -- route:list --json`)
    --fail-on error|warning|info|hint   Lowest severity that fails the run (default: error)
    --show error|warning|info|hint      Lowest severity printed (default: warning)
";

fn severity(s: &str) -> Severity {
    match s {
        "warning" => Severity::Warning,
        "info" | "information" => Severity::Information,
        "hint" => Severity::Hint,
        _ => Severity::Error,
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cmd = args.first().map(String::as_str).unwrap_or("--stdio");
    match cmd {
        "--stdio" | "serve" | "lsp" => {
            if let Err(e) = lsp::serve() {
                eprintln!("laravel-go-rust-ls: {e}");
                std::process::exit(1);
            }
        }
        "--version" | "-V" | "version" => {
            println!("laravel-go-rust-ls {}", env!("CARGO_PKG_VERSION"))
        }
        "--help" | "-h" | "help" => print!("{HELP}"),
        "check" => {
            let mut path = PathBuf::from(".");
            let mut opts = check::Options {
                format: check::Format::Text,
                route_list: false,
                route_list_command: None,
                fail_on: Severity::Error,
                show: Severity::Warning,
            };
            let mut it = args.iter().skip(1);
            while let Some(a) = it.next() {
                match a.as_str() {
                    "--format" => {
                        opts.format = match it.next().map(String::as_str) {
                            Some("json") => check::Format::Json,
                            Some("github") => check::Format::Github,
                            _ => check::Format::Text,
                        }
                    }
                    "--route-list" => opts.route_list = true,
                    "--route-list-command" => {
                        opts.route_list = true;
                        opts.route_list_command = it.next().cloned();
                    }
                    "--fail-on" => {
                        opts.fail_on = severity(it.next().map(String::as_str).unwrap_or("error"))
                    }
                    "--show" => {
                        opts.show = severity(it.next().map(String::as_str).unwrap_or("warning"))
                    }
                    other if !other.starts_with('-') => path = PathBuf::from(other),
                    other => {
                        eprintln!("unknown option {other}\n\n{HELP}");
                        std::process::exit(2);
                    }
                }
            }
            std::process::exit(check::run(&path, &opts));
        }
        "index" => {
            let path = args
                .get(1)
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("."));
            let path = path.canonicalize().unwrap_or(path);
            let projects = project::find_projects(&path);
            let out: Vec<_> = projects
                .iter()
                .map(|d| {
                    let listed = std::env::var("LGR_ROUTE_LIST").ok().and_then(|_| {
                        routelist::run(&d.root, d.framework, None, Duration::from_secs(900)).ok()
                    });
                    project::build(d, &Default::default(), listed)
                })
                .collect();
            println!("{}", serde_json::to_string_pretty(&out).unwrap_or_default());
        }
        other => {
            eprintln!("unknown command {other}\n\n{HELP}");
            std::process::exit(2);
        }
    }
}

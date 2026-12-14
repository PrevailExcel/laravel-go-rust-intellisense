//! Runs the application's own `route:list --json` for exact route data.

use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde::Deserialize;

use crate::model::{Framework, RouteDef};

#[derive(Deserialize)]
struct Row {
    #[serde(default)]
    methods: Vec<String>,
    #[serde(default)]
    uri: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    handler: Option<String>,
}

/// The command to run: an explicit override, else `laravel route:list --json`
/// when the Laravel CLI is installed, else `go run .` / `cargo run`.
pub fn command_for(framework: Framework, custom: Option<&str>) -> Vec<String> {
    if let Some(c) = custom.filter(|c| !c.trim().is_empty()) {
        return c.split_whitespace().map(String::from).collect();
    }
    if which("laravel") {
        return ["laravel", "route:list", "--json"]
            .map(String::from)
            .to_vec();
    }
    match framework {
        Framework::Go => ["go", "run", ".", "route:list", "--json"]
            .map(String::from)
            .to_vec(),
        Framework::Rust => ["cargo", "run", "--quiet", "--", "route:list", "--json"]
            .map(String::from)
            .to_vec(),
    }
}

fn which(bin: &str) -> bool {
    let Some(paths) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&paths).any(|dir| {
        let p = dir.join(bin);
        p.is_file() || p.with_extension("exe").is_file()
    })
}

pub fn run(
    root: &Path,
    framework: Framework,
    custom: Option<&str>,
    timeout: Duration,
) -> Result<Vec<RouteDef>, String> {
    let cmd = command_for(framework, custom);
    let mut child = Command::new(&cmd[0])
        .args(&cmd[1..])
        .current_dir(root)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("could not run `{}`: {e}", cmd.join(" ")))?;
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if start.elapsed() > timeout => {
                let _ = child.kill();
                return Err(format!(
                    "`{}` took longer than {}s",
                    cmd.join(" "),
                    timeout.as_secs()
                ));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(200)),
            Err(e) => return Err(e.to_string()),
        }
    }
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    parse(&stdout).ok_or_else(|| {
        let err = String::from_utf8_lossy(&out.stderr);
        let tail: Vec<&str> = err
            .lines()
            .rev()
            .take(6)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        format!(
            "`{}` printed no route JSON. {}",
            cmd.join(" "),
            tail.join(" | ")
        )
    })
}

/// Reads the JSON array from command output, skipping build noise.
pub fn parse(stdout: &str) -> Option<Vec<RouteDef>> {
    let start = stdout
        .find("\n[")
        .map(|i| i + 1)
        .or_else(|| stdout.starts_with('[').then_some(0))?;
    let rows: Vec<Row> = serde_json::from_str(stdout[start..].trim()).ok()?;
    Some(
        rows.into_iter()
            .map(|r| RouteDef {
                name: r.name.filter(|n| !n.is_empty()),
                uri: r.uri,
                methods: r.methods,
                handler: r.handler,
                location: None,
                from_route_list: true,
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_go_and_rust_rows() {
        let go = r#"[{"domain":"","methods":["GET","HEAD"],"uri":"/","name":"home","handler":"app/handlers/welcome.Show","middleware":[]}]"#;
        let r = parse(go).unwrap();
        assert_eq!(r[0].name.as_deref(), Some("home"));
        let rust = "   Compiling app\n[{\"methods\":[\"GET\",\"HEAD\"],\"uri\":\"/\",\"domain\":null,\"handler\":\"app::http::handlers::welcome::show\",\"middleware\":[]}]\n";
        let r = parse(rust).unwrap();
        assert_eq!(
            r[0].handler.as_deref(),
            Some("app::http::handlers::welcome::show")
        );
        assert!(r[0].name.is_none());
    }
}

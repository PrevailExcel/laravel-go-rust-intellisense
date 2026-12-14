//! Runs the application's own `route:list --json` for exact route data.

use std::path::{Path, PathBuf};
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
    locate(bin).is_some()
}

/// Finds a program on PATH, then in the folders Go, Rust and the Laravel CLI
/// install to. Editors started from a desktop menu often don't get the PATH
/// a shell profile sets, so `go` or `cargo` can be missing from PATH there.
pub fn locate(bin: &str) -> Option<PathBuf> {
    let candidate = Path::new(bin);
    if candidate.components().count() > 1 {
        return candidate.is_file().then(|| candidate.to_path_buf());
    }
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from);
    if let Some(home) = &home {
        for rel in [
            "go/bin",
            ".cargo/bin",
            ".local/bin",
            ".config/composer/vendor/bin",
            ".composer/vendor/bin",
            ".local/go/bin",
        ] {
            dirs.push(home.join(rel));
        }
        // Go versions installed with `go install golang.org/dl/goX` live in ~/sdk/goX/bin.
        if let Ok(entries) = std::fs::read_dir(home.join("sdk")) {
            let mut sdks: Vec<PathBuf> = entries.flatten().map(|e| e.path().join("bin")).collect();
            sdks.sort();
            dirs.extend(sdks.into_iter().rev());
        }
    }
    for dir in [
        "/usr/local/go/bin",
        "/usr/lib/go/bin",
        "/opt/homebrew/bin",
        "/usr/local/bin",
        "/snap/bin",
        "C:\\Program Files\\Go\\bin",
    ] {
        dirs.push(PathBuf::from(dir));
    }
    dirs.into_iter().find_map(|dir| {
        let p = dir.join(bin);
        if p.is_file() {
            Some(p)
        } else {
            let exe = p.with_extension("exe");
            exe.is_file().then_some(exe)
        }
    })
}

pub fn run(
    root: &Path,
    framework: Framework,
    custom: Option<&str>,
    timeout: Duration,
) -> Result<Vec<RouteDef>, String> {
    let cmd = command_for(framework, custom);
    let Some(program) = locate(&cmd[0]) else {
        let example = match framework {
            Framework::Go => "/usr/local/go/bin/go run . route:list --json",
            Framework::Rust => "/home/you/.cargo/bin/cargo run --quiet -- route:list --json",
        };
        return Err(format!(
            "`{}` wasn't found on PATH or in the usual install folders. Set laravelGoRust.routeListCommand (routeListCommand in other editors) to the full path, such as `{example}`. Run `which {}` in a terminal to find it.",
            cmd[0], cmd[0]
        ));
    };
    let mut command = Command::new(&program);
    // Put the program's folder first on PATH so tools it starts (rustc, the Go compiler) are found too.
    if let Some(dir) = program.parent() {
        let mut paths = vec![dir.to_path_buf()];
        if let Some(existing) = std::env::var_os("PATH") {
            paths.extend(std::env::split_paths(&existing));
        }
        if let Ok(joined) = std::env::join_paths(paths) {
            command.env("PATH", joined);
        }
    }
    let mut child = command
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
    fn locates_programs_off_path() {
        let dir = std::env::temp_dir().join("lgr-locate-test");
        let bin = dir.join("go/bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("fake-go-tool"), "").unwrap();
        let old_home = std::env::var_os("HOME");
        let old_path = std::env::var_os("PATH");
        unsafe {
            std::env::set_var("HOME", &dir);
            std::env::set_var("PATH", "/nonexistent");
        }
        let found = locate("fake-go-tool");
        assert!(locate("definitely-not-a-real-tool").is_none());
        unsafe {
            if let Some(h) = old_home {
                std::env::set_var("HOME", h)
            }
            if let Some(p) = old_path {
                std::env::set_var("PATH", p)
            }
        }
        assert_eq!(found, Some(bin.join("fake-go-tool")));
        let err = run(
            &dir,
            Framework::Go,
            Some("definitely-not-a-real-tool route:list --json"),
            Duration::from_secs(5),
        )
        .unwrap_err();
        assert!(err.contains("which definitely-not-a-real-tool"), "{err}");
    }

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

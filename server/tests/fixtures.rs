//! Runs `check` on the fixture apps, whose mistakes are deliberate, and on
//! clean fixtures, and compares the findings.

use std::path::PathBuf;
use std::process::Command;

use serde_json::Value;

fn check(app: &str) -> (i32, Vec<(String, u64, String)>) {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(app);
    let out = Command::new(env!("CARGO_BIN_EXE_laravel-go-rust-ls"))
        .args([
            "check",
            dir.to_str().unwrap(),
            "--format",
            "json",
            "--show",
            "hint",
        ])
        .output()
        .expect("run check");
    let findings: Vec<Value> = serde_json::from_slice(&out.stdout).expect("json output");
    let rows = findings
        .iter()
        .map(|f| {
            (
                f["file"].as_str().unwrap().to_string(),
                f["line"].as_u64().unwrap(),
                f["code"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    (out.status.code().unwrap_or(-1), rows)
}

fn has(rows: &[(String, u64, String)], file: &str, line: u64, code: &str) -> bool {
    rows.iter()
        .any(|(f, l, c)| f == file && *l == line && c == code)
}

#[test]
fn go_fixture_findings() {
    let (code, rows) = check("go-app");
    assert_eq!(code, 1, "errors fail the run");
    let expected = [
        ("handlers/posts/posts.go", 17, "unknown-route"),
        ("handlers/posts/posts.go", 18, "missing-route-parameter"),
        ("handlers/posts/posts.go", 20, "unknown-route"),
        ("handlers/posts/posts.go", 22, "missing-page"),
        ("handlers/posts/posts.go", 27, "unknown-table"),
        ("handlers/posts/posts.go", 28, "unknown-column"),
        ("handlers/posts/posts.go", 33, "missing-view"),
        ("handlers/posts/posts.go", 38, "missing-env"),
        ("handlers/posts/posts.go", 39, "missing-env"),
        ("resources/views/posts/index.html", 2, "unknown-route"),
        ("routes/web.go", 15, "missing-page"),
    ];
    for (f, l, c) in expected {
        assert!(has(&rows, f, l, c), "missing {f}:{l} {c} in {rows:#?}");
    }
    assert_eq!(
        rows.len(),
        expected.len(),
        "no unexpected findings: {rows:#?}"
    );
}

#[test]
fn rust_fixture_findings() {
    let (code, rows) = check("rust-app");
    assert_eq!(code, 1);
    let expected = [
        ("resources/views/posts/stats.html", 3, "unknown-handler"),
        ("src/config/services.rs", 5, "missing-env"),
        ("src/http/handlers/posts.rs", 9, "missing-page"),
        ("src/http/handlers/posts.rs", 20, "unknown-table"),
        ("src/routes/web.rs", 11, "missing-page"),
        ("src/routes/web.rs", 12, "missing-view"),
    ];
    for (f, l, c) in expected {
        assert!(has(&rows, f, l, c), "missing {f}:{l} {c} in {rows:#?}");
    }
    assert_eq!(
        rows.len(),
        expected.len(),
        "no unexpected findings: {rows:#?}"
    );
}

#[test]
fn github_format_prints_annotations() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/go-app");
    let out = Command::new(env!("CARGO_BIN_EXE_laravel-go-rust-ls"))
        .args(["check", dir.to_str().unwrap(), "--format", "github"])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        text.contains("::error file=handlers/posts/posts.go,line=22,col=25,title=missing-page::")
    );
}

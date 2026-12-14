//! View templates: Go `html/template` and Laravel Rust MiniJinja files under
//! resources/views, plus `.env` files.

use std::sync::OnceLock;

use regex::Regex;

use crate::model::{FileFacts, Framework, Ref, RefKind};
use crate::text::LineIndex;

fn re(cell: &'static OnceLock<Regex>, pattern: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pattern).unwrap())
}

pub fn analyze(framework: Framework, text: &str) -> FileFacts {
    static GO_ROUTE: OnceLock<Regex> = OnceLock::new();
    static GO_TEMPLATE: OnceLock<Regex> = OnceLock::new();
    static GO_DEFINE: OnceLock<Regex> = OnceLock::new();
    static RS_ROUTE: OnceLock<Regex> = OnceLock::new();
    static RS_VIEW: OnceLock<Regex> = OnceLock::new();

    let li = LineIndex::new(text);
    let mut facts = FileFacts::default();
    let mut push = |kind: RefKind, m: regex::Match| {
        facts.refs.push(Ref {
            kind,
            value: m.as_str().to_string(),
            span: li.span(m.start(), m.end()),
        });
    };

    match framework {
        Framework::Go => {
            // {{route "posts.show" "post" .ID}} and (route "x")
            for c in re(&GO_ROUTE, r#"[{(|]\s*-?\s*route\s+"([^"\n]*)""#).captures_iter(text) {
                push(
                    RefKind::RouteName {
                        pattern: false,
                        params: None,
                    },
                    c.get(1).unwrap(),
                );
            }
            for c in
                re(&GO_TEMPLATE, r#"\{\{-?\s*(?:template|block)\s+"([^"\n]*)""#).captures_iter(text)
            {
                push(RefKind::View { optional: false }, c.get(1).unwrap());
            }
            for c in
                re(&GO_DEFINE, r#"\{\{-?\s*(?:define|block)\s+"([^"\n]*)""#).captures_iter(text)
            {
                facts.defines.push(c[1].to_string());
            }
        }
        Framework::Rust => {
            for c in re(&RS_ROUTE, r#"\broute\s*\(\s*"([^"\n]*)""#).captures_iter(text) {
                push(RefKind::HandlerName, c.get(1).unwrap());
            }
            for c in re(
                &RS_VIEW,
                r#"\{%-?\s*(?:extends|include|import|from)\s+"([^"\n]*)"([^%]*)%\}"#,
            )
            .captures_iter(text)
            {
                let optional = c
                    .get(2)
                    .is_some_and(|m| m.as_str().contains("ignore missing"));
                push(RefKind::View { optional }, c.get(1).unwrap());
            }
        }
    }
    facts
}

/// `KEY=value` lines: `(key, line, value)`.
pub fn env_keys(text: &str) -> Vec<(String, u32, String)> {
    static KEY: OnceLock<Regex> = OnceLock::new();
    let key = re(&KEY, r"^\s*(?:export\s+)?([A-Za-z_][A-Za-z0-9_]*)\s*=(.*)$");
    text.lines()
        .enumerate()
        .filter_map(|(i, line)| {
            key.captures(line)
                .map(|c| (c[1].to_string(), i as u32, c[2].trim().to_string()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn go_templates() {
        let f = analyze(
            Framework::Go,
            r#"{{template "layout" .}}{{define "content"}}<a href="{{route "posts.show" "post" .ID}}">{{end}}"#,
        );
        assert!(
            f.refs
                .iter()
                .any(|r| r.value == "posts.show" && matches!(r.kind, RefKind::RouteName { .. }))
        );
        assert!(f.refs.iter().any(|r| r.value == "layout"));
        assert_eq!(f.defines, vec!["content".to_string()]);
    }

    #[test]
    fn rust_templates() {
        let f = analyze(
            Framework::Rust,
            r#"{% extends "layouts.app" %}{% include "partials.promo" ignore missing %}<a href="{{ route("posts::show", post) }}">"#,
        );
        assert!(
            f.refs
                .iter()
                .any(|r| r.value == "posts::show" && r.kind == RefKind::HandlerName)
        );
        assert!(
            f.refs
                .iter()
                .any(|r| r.value == "layouts.app" && r.kind == RefKind::View { optional: false })
        );
        assert!(
            f.refs
                .iter()
                .any(|r| r.value == "partials.promo" && r.kind == RefKind::View { optional: true })
        );
    }

    #[test]
    fn env_files() {
        let keys = env_keys("APP_NAME=Laravel\n# X=1\nexport DB_URL=\"a\"\n");
        assert_eq!(
            keys.iter().map(|k| k.0.as_str()).collect::<Vec<_>>(),
            vec!["APP_NAME", "DB_URL"]
        );
    }
}

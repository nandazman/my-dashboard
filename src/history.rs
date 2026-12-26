//! What a chat did, step by step: its tool calls and its messages. The logs are untrusted and can hold
//! secrets, so every text is masked and cut here, and the page only ever shows it as plain text.

use std::sync::LazyLock;

use regex::Regex;
use serde::Serialize;
use serde_json::Value;

use crate::js;

/// Steps in one answer, and the most when the page asks to go on to a step that it already shows.
pub const PAGE: usize = 10;
pub const MAX_PAGE: usize = 100;

const MAX_LINE: usize = 200;
const MAX_DETAIL: usize = 4000;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Step {
    /// Its place in the log: names it in a request.
    pub id: String,
    /// The tool. None for a message.
    pub tool: Option<String>,
    /// What the call is about, or the start of the message.
    pub text: String,
    pub at: Option<String>,
    pub end: Option<String>,
    /// Of a call: "ok", "failed", "running", "waiting", "quiet" (no news for a while) or "none" (it never got a result).
    pub status: &'static str,
}

/// Newest first.
#[derive(Debug, Default, PartialEq, Serialize)]
pub struct Page {
    pub steps: Vec<Step>,
    /// There are older ones.
    pub more: bool,
    /// None if counting them would mean reading all of a large database.
    pub total: Option<usize>,
}

/// One step in more detail.
#[derive(Debug, Default, PartialEq, Serialize)]
pub struct Detail {
    pub input: String,
    pub output: String,
}

/// Which steps a request asks for.
#[derive(Default)]
pub struct Ask {
    /// Only older ones than this step.
    pub before: Option<String>,
    /// At least down to this step, so that what the user reads does not leave the page.
    pub through: Option<String>,
}

/// The state of a call without a result, from the state of its chat.
pub fn unanswered(chat: &str) -> &'static str {
    match chat {
        "running" => "running",
        "waiting" => "waiting",
        "unknown" => "quiet",
        _ => "none",
    }
}

/// Hides what looks like a key, a password or a login link.
/// ponytail: known shapes only; a secret without a name or a known start is not found.
fn mask(text: &str) -> String {
    static KEYS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?s)-----BEGIN [A-Z ]*PRIVATE KEY-----.*?(?:-----END [A-Z ]*-----|\z)",
            r"|\b(?:sk-[A-Za-z0-9_-]{16,}|gh[pousr]_[A-Za-z0-9]{20,}|github_pat_\w{20,}|glpat-[\w-]{16,}|xox[abeprs]-[\w-]{10,}",
            r"|AKIA[0-9A-Z]{16}|AIza[\w-]{30,}|eyJ[\w-]{8,}\.[\w-]{8,}\.[\w-]*)"
        ))
        .unwrap()
    });
    static NAMED: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r#"(?i)((?:password|passwd|secret(?:[_-]?\w+)?|token|api[_-]?key|access[_-]?key|authorization|cookie)\\?["']?\s*[:=]\s*\\?["']?(?:bearer\s+|basic\s+)?"#,
            r#"|\bbearer\s+|/login\?code=)[^\s"'\\,;]{8,}"#
        ))
        .unwrap()
    });
    let text = KEYS.replace_all(text, "[hidden]");
    NAMED.replace_all(&text, "${1}[hidden]").into_owned()
}

fn short(text: &str, max: usize) -> String {
    // Masked before the cut, which could leave a part of a secret that no longer looks like one.
    let text = mask(&js::cut(text, max * 5));
    let cut = js::cut(&text, max);
    if cut.len() < text.len() {
        cut + "…"
    } else {
        cut
    }
}

pub fn line(text: &str) -> String {
    short(&js::one_line(&js::cut(text, MAX_LINE * 10)), MAX_LINE)
}

pub fn detail(text: &str) -> String {
    short(text, MAX_DETAIL)
}

/// What a call is about: its file, command, pattern, address...
pub fn about(input: &Value) -> String {
    const NAMES: [&str; 14] = [
        "file_path",
        "filePath",
        "notebook_path",
        "command",
        "pattern",
        "query",
        "url",
        "skill",
        "description",
        "path",
        "name",
        "summary",
        "message",
        "prompt",
    ];
    let named = NAMES.iter().find_map(|name| input[*name].as_str());
    // The end of a path says more than its start. The details have all of it.
    if let Some(path) = ["file_path", "filePath", "notebook_path"]
        .iter()
        .find_map(|name| input[*name].as_str())
    {
        let parts: Vec<&str> = path.split(['/', '\\']).collect();
        if parts.len() > 4 {
            return line(&format!("…/{}", parts[parts.len() - 3..].join("/")));
        }
    }
    let any = || input.as_object()?.values().find_map(Value::as_str);
    line(named.or_else(any).unwrap_or(""))
}

/// The input of a call, one line for each field.
pub fn fields(input: &Value) -> String {
    let Some(fields) = input.as_object() else {
        return detail(&js::string(input, ""));
    };
    let lines = fields.iter().map(|(name, value)| match value {
        // Only what can be shown, as an input can hold a whole file.
        Value::String(s) => format!("{name}: {}", js::cut(s, MAX_DETAIL * 5)),
        other => format!("{name}: {other}"),
    });
    detail(&lines.collect::<Vec<_>>().join("\n"))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn hides_secrets_and_keeps_the_rest() {
        for (from, to) in [
            ("key sk-ant-api03-abcdefghijklmnop end", "key [hidden] end"),
            ("OPENAI_API_KEY=abcdefgh123 x", "OPENAI_API_KEY=[hidden] x"),
            (
                r#"{"password": "hunter2hunter2"}"#,
                r#"{"password": "[hidden]"}"#,
            ),
            (
                "Authorization: Bearer abcdefghijk",
                "Authorization: Bearer [hidden]",
            ),
            (
                "http://127.0.0.1:1/login?code=0123456789abcdef",
                "http://127.0.0.1:1/login?code=[hidden]",
            ),
            ("-----BEGIN RSA PRIVATE KEY-----\nabc", "[hidden]"),
            (
                "84123456 input_tokens: 84123456",
                "84123456 input_tokens: 84123456",
            ),
            ("cargo test --release", "cargo test --release"),
        ] {
            assert_eq!(detail(from), to);
        }
        // The cut comes after the mask, so no part of the key is left.
        let long = format!(
            "{} ghp_abcdefghijklmnopqrstuvwxyz",
            "x".repeat(MAX_DETAIL - 10)
        );
        assert!(!detail(&long).contains("ghp_"));
    }

    #[test]
    fn says_what_a_call_is_about() {
        assert_eq!(
            about(&json!({ "description": "Run", "command": "npm\n  test" })),
            "npm test"
        );
        assert_eq!(about(&json!({ "odd": 1, "other": "x" })), "x");
        assert_eq!(about(&json!({})), "");
        assert_eq!(about(&json!({ "file_path": "C:\\a\\b.rs" })), "C:\\a\\b.rs");
        assert_eq!(
            about(&json!({ "filePath": "C:\\a\\b\\c\\d\\e.rs" })),
            "…/c/d/e.rs"
        );
        assert_eq!(
            about(&json!({ "command": "y".repeat(900) }))
                .chars()
                .count(),
            MAX_LINE + 1
        );
        assert_eq!(
            fields(&json!({ "a": "one\ntwo", "b": [1] })),
            "a: one\ntwo\nb: [1]"
        );
        assert!(fields(&json!({ "content": "z".repeat(90_000) })).len() < MAX_DETAIL + 10);
    }
}

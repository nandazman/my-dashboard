//! References from completed Codex tools and public answers. Never emit commands, output or diffs.
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::Path,
    sync::LazyLock,
};

use regex::Regex;
use serde_json::Value;

use crate::{
    codex, files, js,
    meter::SkillUse,
    refs::{Refs, Sources},
    runs,
};

pub fn sources(session: &str) -> Option<Sources> {
    let logs = codex::logs(session)?;
    let mut sources = Sources {
        cwd: runs::folder(&logs.first()?.2),
        ..Sources::default()
    };
    // Bound both log input and subsequent filesystem lookups across all agents.
    let mut remaining = 1000;
    let limit = (16 * 1024 * 1024 / logs.len()).min(2 * 1024 * 1024) as u64;
    for (id, path, cwd) in logs {
        if remaining == 0 {
            break;
        }
        let Ok(mut file) = File::open(path) else {
            continue;
        };
        let start = file.metadata().ok()?.len().saturating_sub(limit);
        file.seek(SeekFrom::Start(start)).ok()?;
        let mut bytes = Vec::new();
        file.take(limit).read_to_end(&mut bytes).ok()?;
        let mut refs = Refs::default();
        let agent = (id != session).then_some(id.clone());
        for line in bytes.split(|&b| b == b'\n').skip(usize::from(start > 0)) {
            if remaining == 0 {
                break;
            }
            if let Ok(text) = std::str::from_utf8(line)
                && (text.contains("item_completed") || text.contains("task_complete"))
                && let Ok(event) = serde_json::from_slice::<Value>(line)
                && event["type"] == "event_msg"
            {
                let payload = &event["payload"];
                if (agent.is_some() || !payload["thread_id"].is_null())
                    && payload["thread_id"] != id
                {
                    continue;
                }
                let at = payload["completed_at_ms"]
                    .as_f64()
                    .map(js::iso)
                    .unwrap_or_else(|| {
                        event["timestamp"]
                            .as_str()
                            .filter(|t| js::parse_iso(t).is_finite())
                            .unwrap_or("")
                            .to_owned()
                    });
                match payload["type"].as_str() {
                    Some("item_completed") => record(
                        &mut refs,
                        &payload["item"],
                        &cwd,
                        &at,
                        &mut remaining,
                        &mut sources.skills,
                        agent.as_deref(),
                    ),
                    // Older Codex logs have no item_completed messages. Never copy parent replies from forked logs.
                    Some("task_complete") if agent.is_none() => {
                        if let Some(text) = payload["last_agent_message"].as_str() {
                            refs.public_mentions(text, &at, &mut remaining);
                        }
                    }
                    _ => {}
                }
            }
        }
        sources.logs.push((agent, refs.into()));
    }
    Some(sources)
}

fn record(
    refs: &mut Refs,
    item: &Value,
    cwd: &str,
    at: &str,
    remaining: &mut usize,
    skills: &mut Vec<SkillUse>,
    agent: Option<&str>,
) {
    if item["type"] == "AgentMessage" && item["phase"] == "final_answer" {
        for block in item["content"].as_array().into_iter().flatten() {
            if block["type"] == "Text"
                && let Some(text) = block["text"].as_str()
            {
                refs.public_mentions(text, at, remaining);
            }
        }
        return;
    }
    if item["type"] != "ImageView" && item["status"] != "completed" {
        return;
    }
    let mut skill = |path: &str| {
        if let Some(dir) = path
            .strip_suffix("/SKILL.md")
            .or_else(|| path.strip_suffix("\\SKILL.md"))
            && let Some(name) = dir.rsplit(['/', '\\']).next()
            && !name.is_empty()
            && name.len() <= 128
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
            && !files::is_secret(name)
            && !skills
                .last()
                .is_some_and(|s| s.skill == name && s.at == at && s.agent.as_deref() == agent)
            && skills.len() < 1000
        {
            skills.push(SkillUse {
                skill: name.to_owned(),
                agent: agent.map(str::to_owned),
                at: at.to_owned(),
                via: "tool",
            });
        }
    };
    let mut add = |base: &str, name: &str, verb| {
        if *remaining == 0
            || base.len() > 1000
            || base.contains(char::is_control)
            || name.is_empty()
            || name.len() > 1000
            || name.contains(char::is_control)
        {
            return;
        }
        let path = Path::new(base).join(name);
        let Some(path) = path.to_str().filter(|p| files::is_local(p)) else {
            return;
        };
        let path = js::normalize(path);
        if !files::is_secret(&path) && crate::history::detail(&path) == path {
            refs.record(path, verb, at);
            *remaining -= 1;
        }
    };
    match item["type"].as_str() {
        Some("ImageView") => {
            if let Some(path) = item["path"].as_str() {
                add(cwd, path, "viewed");
            }
        }
        Some("McpToolCall")
            if item["tool"]
                .as_str()
                .is_some_and(|tool| tool.to_ascii_lowercase().contains("screenshot")) =>
        {
            for key in ["filename", "path", "filePath"] {
                if let Some(path) = item["arguments"][key].as_str() {
                    add(cwd, path, "captured");
                }
            }
        }
        Some("FileChange") => {
            if let Some(changes) = item["changes"].as_object() {
                for (path, change) in changes {
                    match change["type"].as_str() {
                        Some("add") => add(cwd, path, "created"),
                        Some("update") => {
                            add(cwd, change["move_path"].as_str().unwrap_or(path), "edited")
                        }
                        Some("delete") => add(cwd, path, "deleted"),
                        _ => {}
                    }
                }
            }
        }
        Some("CommandExecution") => {
            let dir = item["cwd"].as_str().unwrap_or(cwd);
            if let Some(commands) = item["parsed_cmd"].as_array() {
                for cmd in commands {
                    if cmd["type"] == "read"
                        && let Some(path) = cmd["path"].as_str()
                    {
                        add(dir, path, "read");
                        skill(path);
                    }
                }
            }
            // Compound shell reads are often classified as "unknown". Keep only explicit skill reads.
            static READ: LazyLock<Regex> = LazyLock::new(|| {
                Regex::new(r#"(?i)(?:^|[;&|\n])\s*(?:cat|Get-Content)\s+([^;&|\n]+)"#).unwrap()
            });
            for arg in item["command"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
            {
                if arg.contains("SKILL.md") {
                    for caps in READ.captures_iter(arg) {
                        for word in caps[1].split_whitespace() {
                            skill(word.trim_matches(['"', '\'']));
                        }
                    }
                }
                if arg.contains("screenshot") {
                    for path in crate::refs::captures(arg, Some(dir)) {
                        add(dir, &path, "captured");
                    }
                }
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_completed_public_file_actions() {
        let cwd = std::env::temp_dir();
        let mut refs = Refs::default();
        let mut remaining = 10;
        for item in [
            json!({"type":"FileChange","status":"completed","changes":{
                "new.rs":{"type":"add","content":"hidden-value-for-codex-test"}, ".env":{"type":"update"}}}),
            json!({"type":"CommandExecution","status":"completed","parsed_cmd":[
                {"type":"read","path":"main.rs","cmd":"hidden-value-for-codex-test"}],"aggregated_output":"hidden-value-for-codex-test"}),
            json!({"type":"FileChange","status":"failed","changes":{"bad.rs":{"type":"add"}}}),
            json!({"type":"Reasoning","status":"completed","changes":{"private.rs":{"type":"add"}}}),
        ] {
            record(
                &mut refs,
                &item,
                cwd.to_str().unwrap(),
                "",
                &mut remaining,
                &mut Vec::new(),
                None,
            );
        }
        let list = crate::refs::references(&Sources {
            logs: vec![(None, refs.into())],
            ..Sources::default()
        });
        let items = json!(list.items);
        assert_eq!(list.items.len(), 2);
        assert_eq!(items[0]["name"], "main.rs");
        assert_eq!(items[0]["written"], false);
        assert_eq!(items[1]["name"], "new.rs");
        assert_eq!(items[1]["written"], true);
        assert!(!items.to_string().contains("hidden-value-for-codex-test"));
    }

    #[test]
    fn codex_public_mentions_skills_and_images() {
        let cwd = std::env::temp_dir();
        let mut refs = Refs::default();
        let mut remaining = 10;
        let mut skills = Vec::new();
        for item in [
            json!({"type":"ImageView", "path":"view.png"}),
            json!({"type":"McpToolCall","tool":"browser_take_screenshot","status":"completed","arguments":{"filename":"snap.png"}}),
            json!({"type":"AgentMessage","phase":"final_answer","content":[{"type":"Text","text":"http://localhost:9000/preview http://127.0.0.1/login?code=hidden-example .env.local"}]}),
            json!({"type":"AgentMessage","phase":"commentary","content":[{"type":"Text","text":"http://localhost:9001/private"}]}),
            json!({"type":"CommandExecution","status":"completed","command":["sh","-c","cat .agents/skills/docs/SKILL.md; echo hidden-example"]}),
        ] {
            record(
                &mut refs,
                &item,
                cwd.to_str().unwrap(),
                "",
                &mut remaining,
                &mut skills,
                Some("child"),
            );
        }
        assert_eq!(skills.len(), 1);
        assert_eq!(skills[0].skill, "docs");
        assert_eq!(skills[0].agent.as_deref(), Some("child"));
        let list = crate::refs::references(&Sources {
            logs: vec![(Some("child".into()), refs.into())],
            ..Sources::default()
        });
        let items = json!(list.items).to_string();
        assert_eq!(list.items.len(), 3);
        assert!(
            items.contains("view.png")
                && items.contains("snap.png")
                && items.contains("localhost:9000/preview")
        );
        assert!(
            !items.contains("hidden-example")
                && !items.contains("private")
                && !items.contains(".env")
        );
    }
}

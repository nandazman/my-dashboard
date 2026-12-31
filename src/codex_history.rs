//! Codex history is built only from public completion events, never raw model or tool records.
use std::{
    fs::File,
    io::{BufRead, BufReader, Read, Seek, SeekFrom},
};

use serde_json::{Value, json};

use crate::{
    codex, files,
    history::{self, Ask, Detail, MAX_PAGE, PAGE, Page, Step},
    js,
};

const WINDOW: u64 = 8 * 1024 * 1024;

pub fn read(session: &str, agent: &str, step: &str, ask: &Ask) -> Option<Value> {
    let child = !agent.is_empty();
    let id = if child { agent } else { session };
    if child && id == session {
        return None;
    }
    let (_, path, _) = codex::logs(session)?
        .into_iter()
        .find(|(key, _, _)| key == id)?;
    let mut file = File::open(path).ok()?;
    let len = file.metadata().ok()?.len();

    // A byte offset remains stable as the log grows. Never accept a fragment inside another event.
    let mut seek = |key: &str| {
        let at = key.parse::<u64>().ok().filter(|&at| at < len)?;
        if at != 0 {
            file.seek(SeekFrom::Start(at - 1)).ok()?;
            let mut byte = [0];
            file.read_exact(&mut byte).ok()?;
            if byte != [b'\n'] {
                return None;
            }
        }
        Some(at)
    };
    if !step.is_empty() {
        let at = seek(step)?;
        let mut line = Vec::new();
        BufReader::new(file.take(WINDOW))
            .read_until(b'\n', &mut line)
            .ok()?;
        let (_, detail) = event(&line, at, id, child)?;
        return Some(json!(detail));
    }
    let end = match &ask.before {
        Some(key) => seek(key)?,
        None => len,
    };
    let start = end.saturating_sub(WINDOW);
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut bytes = Vec::new();
    file.take(end - start).read_to_end(&mut bytes).ok()?;
    Some(json!(page(&bytes, start, id, child, ask)))
}

fn page(bytes: &[u8], start: u64, id: &str, child: bool, ask: &Ask) -> Page {
    let mut page = Page::default();
    let mut reached = ask.through.is_none();
    let mut offset = start + bytes.len() as u64;
    for line in bytes.split_inclusive(|&b| b == b'\n').rev() {
        offset -= line.len() as u64;
        if offset == start && start > 0 {
            // shortcut: skip a partial line at the start of a bounded window in very large rollouts.
            break;
        }
        let Some((step, _)) = event(line, offset, id, child) else {
            continue;
        };
        if page.steps.len() >= MAX_PAGE || (page.steps.len() >= PAGE && reached) {
            page.more = true;
            break;
        }
        reached |= ask.through.as_ref() == Some(&step.id);
        page.steps.push(step);
    }
    page
}

fn event(line: &[u8], offset: u64, id: &str, child: bool) -> Option<(Step, Detail)> {
    let text = std::str::from_utf8(line).ok()?;
    if !text.contains("\"event_msg\"") || !text.contains("\"item_completed\"") {
        return None;
    }
    let event: Value = serde_json::from_str(text).ok()?;
    let payload = &event["payload"];
    if event["type"] != "event_msg" || payload["type"] != "item_completed" {
        return None;
    }
    // Forks contain inherited events. A child must positively identify its own records.
    if (child || !payload["thread_id"].is_null()) && payload["thread_id"] != id {
        return None;
    }
    let item = &payload["item"];
    let file = |path: &str| {
        (!files::is_secret(path) && !path.contains(char::is_control))
            .then(|| js::basename(path).to_string())
    };
    let exit = item["exit_code"].as_i64();
    let (tool, summary) = match item["type"].as_str()? {
        "AgentMessage"
            if item["phase"].is_null()
                || matches!(item["phase"].as_str(), Some("commentary" | "final_answer")) =>
        {
            let parts = item["content"]
                .as_array()?
                .iter()
                .filter(|part| part["type"] == "Text")
                .filter_map(|part| part["text"].as_str())
                .collect::<Vec<_>>()
                .join("\n");
            (None, parts)
        }
        "CommandExecution" => {
            let path = item["parsed_cmd"]
                .as_array()
                .and_then(|commands| commands.iter().find_map(|cmd| file(cmd["path"].as_str()?)));
            (
                Some("Command"),
                path.unwrap_or_else(|| "Shell command".into()),
            )
        }
        "FileChange" => {
            let names = item["changes"]
                .as_object()?
                .keys()
                .filter_map(|path| file(path))
                .take(50)
                .collect::<Vec<_>>();
            (Some("Patch"), names.join("\n"))
        }
        "ImageView" => (Some("View image"), file(item["path"].as_str()?)?),
        "McpToolCall" => (Some("MCP"), item["tool"].as_str()?.to_string()),
        "SubAgentActivity" => (Some("Sub-agent"), item["kind"].as_str()?.to_string()),
        "CollabAgentToolCall" => (Some("Sub-agent"), item["tool"].as_str()?.to_string()),
        "Extension" if item["kind"] == "web.search" => (Some("Search"), "Web search".into()),
        "ContextCompaction" => (Some("Compact"), "Conversation context".into()),
        _ => return None,
    };
    let text = history::line(&summary);
    if text.is_empty() {
        return None;
    }
    let status = if tool.is_none() {
        ""
    } else if exit.is_some_and(|code| code != 0)
        || matches!(
            item["status"].as_str(),
            Some("failed" | "error" | "declined" | "cancelled")
        )
    {
        "failed"
    } else {
        "ok"
    };
    let end = payload["completed_at_ms"].as_f64().map(js::iso);
    let at = payload["started_at_ms"]
        .as_f64()
        .map(js::iso)
        .or_else(|| end.clone());
    let step = Step {
        id: offset.to_string(),
        tool: tool.map(String::from),
        text,
        at,
        end,
        status,
    };
    let detail = if tool.is_none() {
        Detail {
            output: history::detail(&summary),
            ..Detail::default()
        }
    } else {
        Detail {
            input: history::detail(&summary),
            output: exit
                .map(|code| format!("Exit code {code}"))
                .unwrap_or_default(),
        }
    };
    Some((step, detail))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_and_inherited_items_stay_out() {
        let wrap = |item: Value| {
            json!({"type":"event_msg","payload":{"type":"item_completed","thread_id":"child","item":item}}).to_string()
        };
        let msg = wrap(
            json!({"type":"AgentMessage","content":[{"type":"Text","text":"Done token=123456789"}]}),
        );
        assert!(event(msg.as_bytes(), 0, "other", true).is_none());
        let (step, detail) = event(msg.as_bytes(), 0, "child", true).unwrap();
        assert_eq!(step.text, "Done token=[hidden]");
        assert_eq!(detail.output, step.text);
        for item in [
            json!({"type":"Reasoning"}),
            json!({"type":"UserMessage"}),
            json!({"type":"AgentMessage","phase":"analysis"}),
        ] {
            assert!(event(wrap(item).as_bytes(), 0, "child", true).is_none());
        }
        let call = wrap(
            json!({"type":"CommandExecution","command":"private","stdout":"private","exit_code":1,"parsed_cmd":[{"path":".env"}]}),
        );
        let (step, detail) = event(call.as_bytes(), 0, "child", true).unwrap();
        assert_eq!(step.status, "failed");
        assert_eq!(detail.input, "Shell command");
        assert_eq!(detail.output, "Exit code 1");
    }

    #[test]
    fn offsets_survive_paging_and_appends() {
        let line = "{\"type\":\"event_msg\",\"payload\":{\"type\":\"item_completed\",\"item\":{\"type\":\"ContextCompaction\"}}}\n";
        let log = line.repeat(PAGE + 2);
        let mut ask = Ask::default();
        let first = page(log.as_bytes(), 0, "main", false, &ask);
        assert!(first.more);
        assert_eq!(first.steps.len(), PAGE);
        assert_eq!(first.steps.last().unwrap().id, (line.len() * 2).to_string());
        ask.through = Some("0".into());
        let held = page(log.as_bytes(), 0, "main", false, &ask);
        assert_eq!(held.steps.len(), PAGE + 2);
        assert!(!held.more);
    }
}

//! Recent local Codex CLI and editor threads. Only public completion events can supply a reply.

use std::{
    collections::HashMap,
    fs::File,
    io::{BufRead, BufReader, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    time::Duration,
};

use rusqlite::{Connection, OpenFlags, params};
use serde_json::Value;

use crate::{
    files, history, js,
    meter::{Context, Usage},
    runs::{self, Agent, Chat, MAX_REQUEST, RECENT_MS, RUNNING_MS, Session},
};

pub fn home() -> Option<PathBuf> {
    match std::env::var_os("CODEX_HOME").filter(|s| !s.is_empty()) {
        Some(path) => Some(PathBuf::from(path)).filter(|p| p.is_absolute()),
        None => Some(std::env::home_dir()?.join(".codex")),
    }
}

pub fn valid_id(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
}

pub fn sessions() -> Vec<Session> {
    let Some(home) = home() else {
        return Vec::new();
    };
    read(&home, None, js::now())
        .unwrap_or_default()
        .into_iter()
        .map(|(s, _)| s)
        .collect()
}

pub fn chat(id: &str) -> Option<Chat> {
    if !valid_id(id) {
        return None;
    }
    let (_, chat) = read(&home()?, Some(id), js::now()).ok()?.pop()?;
    Some(chat)
}

fn index(home: &Path) -> rusqlite::Result<Connection> {
    let db = Connection::open_with_flags(
        home.join("state_5.sqlite"),
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    db.busy_timeout(Duration::from_secs(1))?;
    Ok(db)
}

// Codex on Windows stores paths with `\\?\` before them.
fn path_column(row: &rusqlite::Row, i: usize) -> rusqlite::Result<String> {
    Ok(files::plain(row.get::<_, String>(i)?.as_ref()))
}

fn read(home: &Path, id: Option<&str>, now: f64) -> rusqlite::Result<Vec<(Session, Chat)>> {
    let db = index(home)?;
    let mut query = db.prepare(
        "SELECT id, cwd, substr(title,1,256), created_at, updated_at, rollout_path,
                CASE WHEN ?2 IS NOT NULL THEN substr(first_user_message,1,20000) ELSE '' END
         FROM threads WHERE archived = 0 AND source IN ('cli','vscode')
           AND updated_at >= ?1 AND (?2 IS NULL OR id = ?2)
         ORDER BY updated_at DESC",
    )?;
    let mut rows = query.query(params![((now - RECENT_MS) / 1000.0) as i64, id])?;
    let mut found = Vec::new();
    while let Some(row) = rows.next()? {
        let key: String = row.get(0)?;
        if !valid_id(&key) {
            continue;
        }
        let path = path_column(row, 1)?;
        let title: String = row.get(2)?;
        let created = row.get::<_, i64>(3)? as f64 * 1000.0;
        let mut changed = row.get::<_, i64>(4)? as f64 * 1000.0;
        let cwd = runs::folder(&path);
        let Some(resume) = runs::resume_command("codex", &key, cwd.as_deref()) else {
            continue;
        };
        let fresh = now - changed < RUNNING_MS;
        let file = path_column(row, 5)?;
        let last = latest(home, &key, Path::new(&file), fresh || id.is_some()).unwrap_or_default();
        let waiting = last.waiting;
        let main_working = !waiting && fresh && last.status == "running";
        let mut agents = Vec::new();
        if id.is_none() {
            for child in children(&db, &key, None) {
                changed = changed.max(child.updated);
                agents.push(child.agent(home, now));
            }
        }
        let active = main_working || agents.iter().any(|a| a.status == "running");
        let session = Session {
            id: key,
            project: js::basename(&path).into(),
            cwd,
            resume: Some(resume),
            title: js::cut(&js::one_line(&title), 100),
            parent: None,
            started: Some(js::iso(created)),
            ended: Some((!active && !waiting).then(|| js::iso(changed))),
            waiting,
            waiting_for: if waiting {
                "Waiting for your answer".into()
            } else {
                String::new()
            },
            plain_question: false,
            main_working,
            reading_report: false,
            agents,
            main_usage: last.usage,
            main_context: last.context,
            status: if waiting {
                "waiting"
            } else if active {
                "active"
            } else {
                "idle"
            },
            hidden: false,
            last_activity: js::iso(changed),
            source: Some("codex"),
            opened: None,
            terminal: None,
        };
        let chat = Chat {
            request: js::cut(&row.get::<_, String>(6)?, MAX_REQUEST),
            result: last.result,
            question: None,
        };
        found.push((session, chat));
    }
    Ok(found)
}

struct Child {
    id: String,
    label: String,
    path: PathBuf,
    cwd: String,
    created: f64,
    updated: f64,
    closed: bool,
    prompt: String,
}

// Older indexes may have no spawn edges. Keep their main sessions available.
fn children(db: &Connection, parent: &str, detail: Option<&str>) -> Vec<Child> {
    let Ok(mut q) = db.prepare_cached(
        "SELECT t.id, t.rollout_path, t.cwd, t.created_at, t.updated_at, e.status,
                substr(t.source,1,4096), substr(t.title,1,256),
                CASE WHEN t.id = ?2 AND t.first_user_message != p.first_user_message
                     THEN substr(t.first_user_message,1,20000) ELSE '' END
         FROM thread_spawn_edges e JOIN threads t ON t.id = e.child_thread_id
              JOIN threads p ON p.id = e.parent_thread_id
         WHERE e.parent_thread_id = ?1 AND t.archived = 0 AND t.id != p.id
         ORDER BY t.created_at DESC, t.id DESC LIMIT 128",
    ) else {
        return Vec::new();
    };
    let Ok(rows) = q.query_map(params![parent, detail], |row| {
        let source: Value = serde_json::from_str(&row.get::<_, String>(6)?).unwrap_or_default();
        let spawn = &source["subagent"]["thread_spawn"];
        let title: String = row.get(7)?;
        let label = spawn["agent_path"]
            .as_str()
            .and_then(|path| path.rsplit('/').next())
            .filter(|s| !s.is_empty())
            .or_else(|| spawn["agent_nickname"].as_str())
            .unwrap_or(&title);
        Ok(Child {
            id: row.get(0)?,
            path: path_column(row, 1)?.into(),
            cwd: path_column(row, 2)?,
            created: row.get::<_, i64>(3)? as f64 * 1000.0,
            updated: row.get::<_, i64>(4)? as f64 * 1000.0,
            closed: row.get::<_, String>(5)? == "closed",
            label: js::cut(&js::one_line(label), 100),
            prompt: row.get(8)?,
        })
    }) else {
        return Vec::new();
    };
    let mut found: Vec<_> = rows.flatten().filter(|c| valid_id(&c.id)).collect();
    found.reverse();
    found
}

impl Child {
    fn agent(self, home: &Path, now: f64) -> Agent {
        // Open edges persist after completion. Only the rollout shows a running turn.
        let last = latest(home, &self.id, &self.path, false).unwrap_or_default();
        let status = match last.status {
            "stopped" => "stopped",
            "done" => "done",
            _ if self.closed => "done",
            "running" if now - self.updated < RUNNING_MS => "running",
            _ => "unknown",
        };
        Agent {
            id: self.id,
            description: self.label,
            agent_type: String::new(),
            model: last.model,
            effort: None,
            skills: Vec::new(),
            tools: 0,
            files: 0,
            started: Some(js::iso(self.created)),
            ended: Some(js::iso(self.updated)),
            status,
            waiting_for: None,
            usage: last.usage,
            context: last.context,
        }
    }
}

fn listed(db: &Connection, session: &str, now: f64) -> Option<(String, String)> {
    if !valid_id(session) {
        return None;
    }
    db.query_row(
        "SELECT rollout_path, cwd FROM threads WHERE id = ?1 AND archived = 0
           AND source IN ('cli','vscode') AND updated_at >= ?2",
        params![session, ((now - RECENT_MS) / 1000.0) as i64],
        |row| Ok((path_column(row, 0)?, path_column(row, 1)?)),
    )
    .ok()
}

pub fn logs(session: &str) -> Option<Vec<(String, PathBuf, String)>> {
    let home = home()?;
    let db = index(&home).ok()?;
    let (path, cwd) = listed(&db, session, js::now())?;
    let root = rollout(&home, session, Path::new(&path))?;
    let mut logs = vec![(session.to_owned(), root, cwd)];
    for child in children(&db, session, None) {
        if let Some(path) = rollout(&home, &child.id, &child.path) {
            logs.push((child.id, path, child.cwd));
        }
    }
    Some(logs)
}

pub fn run(id: &str, session: &str) -> Option<(String, String, bool)> {
    let home = home()?;
    let db = index(&home).ok()?;
    listed(&db, session, js::now())?;
    let child = children(&db, session, Some(id))
        .into_iter()
        .find(|c| c.id == id)?;
    let report = latest(&home, id, &child.path, true)?.result;
    let (prompt, encrypted) = if child.prompt.trim().is_empty() {
        rollout(&home, id, &child.path)
            .and_then(|path| File::open(path).ok())
            .and_then(|file| brief(file, id, session))
            .unwrap_or_default()
    } else {
        (history::detail(&child.prompt), false)
    };
    Some((prompt, report, encrypted))
}

fn brief(file: impl Read, id: &str, parent: &str) -> Option<(String, bool)> {
    // shortcut: inherited history over 8 MiB can push the assignment past this detail-only scan.
    let mut lines = BufReader::new(file.take(8 * 1024 * 1024)).lines();
    let meta: Value = serde_json::from_str(&lines.next()?.ok()?).ok()?;
    let thread = &meta["payload"];
    if meta["type"] != "session_meta" || thread["id"] != id || thread["parent_thread_id"] != parent
    {
        return None;
    }
    let path = thread["agent_path"].as_str()?;
    let sender = path.rsplit_once('/')?.0;
    let header = format!("Message Type: NEW_TASK\nTask name: {path}\nSender: {sender}\nPayload:\n");
    // Forks replay other agents' messages before the child's own settings.
    let mut own = false;
    for line in lines {
        let line = line.ok()?;
        if !line.contains(if own {
            "NEW_TASK"
        } else {
            "thread_settings_applied"
        }) {
            continue;
        }
        let event: Value = serde_json::from_str(&line).ok()?;
        let msg = &event["payload"];
        if !own {
            own = event["type"] == "event_msg"
                && msg["type"] == "thread_settings_applied"
                && msg["thread_id"] == id;
            continue;
        }
        if event["type"] != "response_item"
            || msg["type"] != "agent_message"
            || msg["recipient"] != path
            || msg["author"] != sender
        {
            continue;
        }
        let blocks = msg["content"].as_array()?;
        let first = blocks.first()?;
        if first["type"] != "input_text" {
            return None;
        }
        let mut text = first["text"].as_str()?.strip_prefix(&header)?.to_owned();
        for block in &blocks[1..] {
            match block["type"].as_str()? {
                "encrypted_content" => return Some((String::new(), true)),
                "input_text" => text.push_str(block["text"].as_str()?),
                _ => return None,
            }
        }
        return Some((history::detail(&text), false));
    }
    None
}

fn rollout(home: &Path, id: &str, path: &Path) -> Option<PathBuf> {
    let logs = home.join("sessions");
    if !path.starts_with(&logs)
        || path
            .components()
            .any(|c| c == std::path::Component::ParentDir)
    {
        return None;
    }
    let root = logs.canonicalize().ok()?;
    let path = path.canonicalize().ok()?;
    if !path.starts_with(root)
        || !path
            .file_name()?
            .to_str()?
            .ends_with(&format!("-{id}.jsonl"))
        || !path.is_file()
    {
        return None;
    }
    Some(path)
}

#[derive(Default)]
struct Snapshot {
    status: &'static str,
    waiting: bool,
    result: String,
    model: Option<String>,
    usage: Option<Usage>,
    context: Option<Context>,
}

fn usage(value: &Value) -> Option<Usage> {
    // Codex includes cache hits in input and reasoning in output.
    let cache_read = value["cached_input_tokens"].as_u64().unwrap_or(0);
    let cache_write = value["cache_write_input_tokens"].as_u64().unwrap_or(0);
    let input = value["input_tokens"].as_u64()?;
    let output = value["output_tokens"].as_u64()?;
    let totals = Usage {
        input: input.checked_sub(cache_read)?.checked_sub(cache_write)?,
        output,
        cache_read,
        cache_write,
    };
    (!totals.is_empty()).then_some(totals)
}

fn question_event(pending: &mut HashMap<String, bool>, event: &Value) {
    match event["type"].as_str() {
        Some("function_call") => {
            let asynchronous = match event["name"].as_str() {
                Some("request_user_input_async") => true,
                Some("request_user_input") => false,
                _ => return,
            };
            if let Some(id) = event["call_id"].as_str().filter(|s| !s.is_empty())
                && event["status"] != "failed"
            {
                pending.insert(id.to_owned(), asynchronous);
            }
        }
        Some("function_call_output") => {
            let Some(id) = event["call_id"].as_str() else {
                return;
            };
            let Some(&asynchronous) = pending.get(id) else {
                return;
            };
            // Async acceptance confirms delivery. Only the later user message answers it.
            if !asynchronous
                || !event["output"]
                    .as_str()
                    .and_then(|s| serde_json::from_str::<Value>(s).ok())
                    .is_some_and(|v| v["accepted"] == true)
            {
                pending.remove(id);
            }
        }
        Some("message") if event["role"] == "user" => {
            for part in event["content"].as_array().into_iter().flatten() {
                if part["type"] != "input_text" {
                    continue;
                }
                let Some(text) = part["text"]
                    .as_str()
                    .map(str::trim)
                    .and_then(|s| s.strip_prefix("<send_user_message_question_reply>"))
                    .and_then(|s| s.strip_suffix("</send_user_message_question_reply>"))
                else {
                    continue;
                };
                let Ok(replies) = serde_json::from_str::<Vec<Value>>(text) else {
                    continue;
                };
                for reply in replies {
                    if let Some(item) = reply["questionItemId"].as_str()
                        && let Ok((name, id, _)) =
                            serde_json::from_str::<(String, String, usize)>(item)
                        && name == "request_user_input_async"
                        && pending.get(&id) == Some(&true)
                    {
                        pending.remove(&id);
                    }
                }
            }
        }
        _ => {}
    }
}

fn latest(home: &Path, id: &str, path: &Path, detail: bool) -> Option<Snapshot> {
    let path = rollout(home, id, path)?;
    // shortcut: older results and unanswered prompts can fall outside the tail. Revisit if longer turns need tracking.
    let tail = if detail { 512 * 1024 } else { 64 * 1024 };
    let mut file = File::open(path).ok()?;
    let start = file.metadata().ok()?.len().saturating_sub(tail);
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut bytes = Vec::new();
    file.take(tail).read_to_end(&mut bytes).ok()?;
    let mut last = Snapshot::default();
    let mut lines = bytes.split(|&b| b == b'\n');
    if start != 0 {
        lines.next();
    }
    let mut window = None;
    let mut used = None;
    let mut explicit = false;
    let mut compacted = false;
    let mut pending = HashMap::new();
    for line in lines {
        let Ok(text) = std::str::from_utf8(line) else {
            continue;
        };
        if ![
            "token_usage_record",
            "token_count",
            "task_started",
            "task_complete",
            "turn_aborted",
            "context_compacted",
            "turn_context",
            "thread_settings_applied",
            "request_user_input",
        ]
        .iter()
        .any(|key| text.contains(key))
            && (pending.is_empty() || !text.contains("function_call_output"))
        {
            continue;
        }
        let Ok(entry) = serde_json::from_slice::<Value>(line) else {
            continue;
        };
        let event = &entry["payload"];
        if event["thread_id"]
            .as_str()
            .is_some_and(|thread| thread != id)
        {
            continue;
        }
        match entry["type"].as_str() {
            Some("response_item") => question_event(&mut pending, event),
            Some("turn_context" | "token_usage_record") => {
                if let Some(model) = event["model"].as_str() {
                    last.model = Some(js::cut(model, 100));
                }
                if entry["type"] == "token_usage_record" && event["thread_id"] == id {
                    // A fork can inherit its parent's total_token_usage.
                    if let Some(total) = usage(&event["thread_token_usage"]) {
                        last.usage = Some(total);
                        explicit = true;
                        used = event["usage"]["input_tokens"].as_u64();
                        compacted = false;
                    }
                }
            }
            Some("event_msg") => match event["type"].as_str() {
                Some("task_complete") => {
                    pending.clear();
                    last.status = "done";
                    if detail {
                        last.result = js::cut(
                            event["last_agent_message"].as_str().unwrap_or(""),
                            MAX_REQUEST,
                        );
                    }
                }
                Some("turn_aborted") => {
                    pending.clear();
                    last.status = "stopped";
                }
                Some("task_started") => {
                    pending.clear();
                    last.status = "running";
                }
                Some("thread_settings_applied") => pending.clear(),
                Some("context_compacted") => compacted = true,
                Some("token_count") => {
                    last.status = "running";
                    let info = &event["info"];
                    window = info["model_context_window"].as_u64().or(window);
                    if !explicit && let Some(total) = usage(&info["total_token_usage"]) {
                        last.usage = Some(total);
                        used = info["last_token_usage"]["input_tokens"].as_u64();
                        compacted = false;
                    }
                }
                _ => {}
            },
            _ => {}
        }
    }
    last.waiting = !pending.is_empty();
    if used.is_some() {
        last.context = Some(Context::new(
            if compacted { None } else { used },
            window.ok_or("The Codex log does not state the context window."),
            last.model.as_deref().unwrap_or_default(),
        ));
    }
    Some(last)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn codex_questions_wait_for_a_matching_reply_or_turn_end() {
        use serde_json::json;
        let id = "01000000-1111-2222-3333-444444444444";
        let home = std::env::temp_dir().join(format!("codex-prompts-{}", std::process::id()));
        fs::create_dir(&home).unwrap();
        let logs = home.join("sessions");
        fs::create_dir(&logs).unwrap();
        let file = logs.join(format!("rollout-{id}.jsonl"));
        let db = Connection::open(home.join("state_5.sqlite")).unwrap();
        db.execute("CREATE TABLE threads (id, cwd, title, created_at, updated_at, rollout_path, first_user_message, archived, source)", []).unwrap();
        db.execute(
            "INSERT INTO threads VALUES (?1, ?2, 'Thread', 10, 20, ?3, '', 0, 'vscode')",
            params![id, home.to_str().unwrap(), file.to_str().unwrap()],
        )
        .unwrap();
        drop(db);
        let mut log = String::new();
        let mut push = |kind: &str, payload: Value| {
            log.push_str(&json!({"type":kind, "payload":payload}).to_string());
            log.push('\n');
            fs::write(&file, &log).unwrap();
            read(&home, None, 21000.0).unwrap().pop().unwrap().0
        };
        let ask = json!({"type":"function_call","name":"request_user_input_async","call_id":"a"});
        let output = |ok| json!({"type":"function_call_output","call_id":"a","output":json!({"accepted":ok}).to_string()});
        let reply = |call: &str| {
            let item = json!(["request_user_input_async", call, 0]).to_string();
            let body = json!([{"questionItemId":item,"answer":"private"}]);
            json!({"type":"message","role":"user","content":[{"type":"input_text",
                "text":format!("<send_user_message_question_reply>\n{body}\n</send_user_message_question_reply>")}]})
        };
        push("event_msg", json!({"type":"task_started"}));
        push("response_item", ask.clone());
        push("response_item", output(true));
        push(
            "response_item",
            json!({"type":"function_call_output","call_id":"other","output":"x".repeat(114 * 1024)}),
        );
        let session = push("event_msg", json!({"type":"token_count"}));
        assert!(session.waiting && !session.main_working);
        assert_eq!(session.status, "waiting");
        assert_eq!(session.ended, Some(None));
        assert_eq!(session.waiting_for, "Waiting for your answer");
        assert!(push("response_item", reply("other")).waiting);
        assert_eq!(push("response_item", reply("a")).status, "active");
        push("response_item", ask.clone());
        assert!(!push("response_item", output(false)).waiting);
        for end in ["turn_aborted", "task_started", "task_complete"] {
            assert!(push("response_item", ask.clone()).waiting);
            assert!(!push("event_msg", json!({"type":end})).waiting);
        }
        let sync = json!({"type":"function_call","name":"request_user_input","call_id":"a"});
        assert!(push("response_item", sync).waiting);
        assert!(!push("response_item", output(true)).waiting);
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn child_brief_is_addressed_and_never_exposes_encrypted_or_inherited_content() {
        use serde_json::json;
        let meta = json!({"type":"session_meta","payload":{"id":"child","parent_thread_id":"parent","agent_path":"/root/check"}});
        let own = json!({"type":"event_msg","payload":{"type":"thread_settings_applied","thread_id":"child"}});
        let message = |recipient, block: Value| {
            json!({"type":"response_item","payload":{
                "type":"agent_message","recipient":recipient,"author":"/root","content":[
                    {"type":"input_text","text":"Message Type: NEW_TASK\nTask name: /root/check\nSender: /root\nPayload:\n"},
                    block
                ]
            }})
        };
        let inherited = message(
            "/root/check",
            json!({"type":"input_text","text":"inherited"}),
        );
        let sibling = message("/root/other", json!({"type":"input_text","text":"other"}));
        let mut log = format!("{meta}\n{inherited}\n{own}\n{sibling}\n");
        assert_eq!(brief(log.as_bytes(), "child", "parent"), None);
        let plain = message(
            "/root/check",
            json!({"type":"input_text","text":"Task token=123456789"}),
        );
        let secret = message(
            "/root/check",
            json!({"type":"encrypted_content","encrypted_content":"private"}),
        );
        let encrypted = format!("{log}{secret}\n{plain}\n");
        assert_eq!(
            brief(encrypted.as_bytes(), "child", "parent"),
            Some((String::new(), true))
        );
        log.push_str(&plain.to_string());
        assert_eq!(
            brief(log.as_bytes(), "child", "parent"),
            Some(("Task token=[hidden]".into(), false))
        );
        assert_eq!(brief(log.as_bytes(), "child", "wrong"), None);
        assert_eq!(brief(log.as_bytes(), "other", "parent"), None);
    }

    #[test]
    fn only_recent_visible_threads_and_public_answers() {
        let id = "01000000-1111-2222-3333-444444444444";
        let home = std::env::temp_dir().join(format!("codex-dashboard-{}", std::process::id()));
        fs::create_dir(&home).unwrap();
        let logs = home.join("sessions");
        fs::create_dir(&logs).unwrap();
        let file = logs.join(format!("rollout-{id}.jsonl"));
        fs::write(&file, concat!(
            r#"{"type":"event_msg","payload":{"type":"task_complete","last_agent_message":"Hello"}}"#, "\n",
            r#"{"type":"response_item","payload":{"type":"reasoning","text":"private"}}"#, "\n",
            r#"{"type":"event_msg","payload":{"type":"task_started"}}"#, "\n",
            r#"{"type":"event_msg","payload":{"type":"token_count","info":{"model_context_window":8000,"last_token_usage":{"input_tokens":22},"total_token_usage":{"input_tokens":120,"cached_input_tokens":40,"output_tokens":7,"reasoning_output_tokens":3}}}}"#, "\n",
            r#"{"type":"event_msg","payload":{"type":"item_completed","item":{"type":"Reasoning","text":"private"}}}"#, "\n",
            r#"{"type":"event_msg","payload":"#,
        )).unwrap();
        let db = Connection::open(home.join("state_5.sqlite")).unwrap();
        db.execute("CREATE TABLE threads (id, cwd, title, created_at, updated_at, rollout_path, first_user_message, archived, source)", []).unwrap();
        db.execute(
            "INSERT INTO threads VALUES (?1, ?2, 'Thread', 10, 20, ?3, 'Question', 0, 'cli')",
            params![id, home.to_str().unwrap(), file.to_str().unwrap()],
        )
        .unwrap();
        let (session, chat) = read(&home, Some(id), 21000.0).unwrap().pop().unwrap();
        assert_eq!(session.source, Some("codex"));
        assert!(session.main_working);
        assert_eq!(
            session.main_usage,
            Some(Usage {
                input: 80,
                output: 7,
                cache_read: 40,
                cache_write: 0
            })
        );
        assert_eq!(session.main_context.unwrap().used, Some(22));
        assert_eq!(chat.request, "Question");
        assert_eq!(chat.result, "Hello");
        assert!(read(&home, None, 21000.0 + RECENT_MS).unwrap().is_empty());
        assert!(read(&home, Some("../bad"), 21000.0).unwrap().is_empty());
        assert!(latest(&logs, id, &file, true).is_none());
        assert!(read(&home, None, 21000.0).unwrap()[0].0.agents.is_empty());
        let child = "02000000-1111-2222-3333-444444444444";
        let sub = logs.join(format!("rollout-{child}.jsonl"));
        fs::rename(&file, &sub).unwrap();
        let mut data = fs::read_to_string(&sub).unwrap();
        data.push('\n');
        data.push_str(&serde_json::json!({"type":"token_usage_record","payload":{"thread_id":child,"model":"test-model","thread_token_usage":{"input_tokens":15,"output_tokens":4},"usage":{"input_tokens":10}}}).to_string());
        fs::write(&sub, data).unwrap();
        db.execute_batch(
            "CREATE TABLE thread_spawn_edges(parent_thread_id, child_thread_id, status);",
        )
        .unwrap();
        db.execute(
            "INSERT INTO thread_spawn_edges VALUES (?1,?2,'open')",
            params![id, child],
        )
        .unwrap();
        db.execute(
            "INSERT INTO threads VALUES (?1,'','',15,25,?2,'Task',0,?3)",
            params![
                child,
                sub.to_str().unwrap(),
                r#"{"subagent":{"thread_spawn":{"agent_path":"/root/check"}}}"#
            ],
        )
        .unwrap();
        let (session, _) = read(&home, None, 26000.0).unwrap().pop().unwrap();
        assert_eq!(session.agents.len(), 1);
        assert_eq!(session.agents[0].description, "check");
        assert_eq!(session.agents[0].usage.unwrap().input, 15);
        assert_eq!(session.agents[0].context.as_ref().unwrap().max, Some(8000));
        assert_eq!(session.agents[0].model.as_deref(), Some("test-model"));
        assert_eq!(session.agents[0].status, "running");
        assert_eq!(session.status, "active");
        assert!(!session.main_working);
        assert_eq!(session.last_activity, js::iso(25000.0));
        assert!(children(&db, child, Some(id)).is_empty());
        assert_eq!(children(&db, id, Some(child))[0].prompt, "Task");
        fs::write(&sub, r#"{"type":"event_msg","payload":{"type":"task_complete","last_agent_message":"Done"}}"#).unwrap();
        let (session, _) = read(&home, None, 27000.0).unwrap().pop().unwrap();
        assert_eq!(session.agents[0].status, "done");
        assert_eq!(session.status, "idle");
        db.execute("UPDATE threads SET archived = 1 WHERE id = ?1", [child])
            .unwrap();
        assert!(children(&db, id, Some(child)).is_empty());
        db.execute("UPDATE threads SET archived = 1", []).unwrap();
        assert!(read(&home, None, 21000.0).unwrap().is_empty());
        drop(db);
        fs::remove_dir_all(home).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn verbatim_paths_from_the_index_are_read() {
        let id = "01000000-1111-2222-3333-444444444444";
        let child = "02000000-1111-2222-3333-444444444444";
        let home = std::env::temp_dir().join(format!("codex-verbatim-{}", std::process::id()));
        let logs = home.join("sessions");
        fs::create_dir_all(&logs).unwrap();
        let verbatim = |path: &Path| format!(r"\\?\{}", path.display());
        let file = logs.join(format!("rollout-{id}.jsonl"));
        let sub = logs.join(format!("rollout-{child}.jsonl"));
        let done = r#"{"type":"event_msg","payload":{"type":"task_complete","last_agent_message":"Hello"}}"#;
        fs::write(&file, done).unwrap();
        fs::write(&sub, done).unwrap();
        let db = Connection::open(home.join("state_5.sqlite")).unwrap();
        db.execute_batch(
            "CREATE TABLE threads (id, cwd, title, created_at, updated_at, rollout_path, first_user_message, archived, source);
             CREATE TABLE thread_spawn_edges(parent_thread_id, child_thread_id, status);",
        )
        .unwrap();
        for (thread, path) in [(id, &file), (child, &sub)] {
            db.execute(
                "INSERT INTO threads VALUES (?1, ?2, 'Thread', 10, 20, ?3, '', 0, 'cli')",
                params![thread, verbatim(&home), verbatim(path)],
            )
            .unwrap();
        }
        db.execute(
            "INSERT INTO thread_spawn_edges VALUES (?1, ?2, 'open')",
            params![id, child],
        )
        .unwrap();
        let cwd = home.to_str().unwrap();
        let (session, chat) = read(&home, Some(id), 21000.0).unwrap().pop().unwrap();
        assert_eq!(session.cwd.as_deref(), Some(cwd));
        assert!(session.resume.unwrap().contains(cwd));
        assert_eq!(chat.result, "Hello");
        let (path, listed_cwd) = listed(&db, id, 21000.0).unwrap();
        assert_eq!(listed_cwd, cwd);
        assert!(rollout(&home, id, Path::new(&path)).is_some());
        let agent = children(&db, id, None).pop().unwrap();
        assert_eq!(agent.cwd, cwd);
        assert!(rollout(&home, child, &agent.path).is_some());
        drop(db);
        fs::remove_dir_all(home).unwrap();
    }
}

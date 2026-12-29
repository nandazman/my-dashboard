//! What one opencode session was asked and answered, and the files that it wrote, captured or named.
//! As in the rest of opencode.rs, the tables are only read by session_id.

use std::{collections::HashSet, path::Path, sync::Arc};

use serde_json::{Value, json};

use super::{Opencode, Result, find, recent, store::Store, text_of};
use crate::{
    js,
    refs::{Refs, Tracker},
    runs::native,
};

/// The first text that the session got: from the user, or the brief from its parent.
pub(super) fn first_request(db: &Store, session: &str) -> Result<Option<String>> {
    find(db, session, "ASC", |m| {
        if m.data["role"] != "user" {
            return Ok(None);
        }
        let text = text_of(db, session, &m)?;
        Ok((!text.is_empty()).then_some(text))
    })
}

/// The last finished answer, and when it was finished.
pub(super) fn last_result(db: &Store, session: &str) -> Result<Option<(String, String)>> {
    find(db, session, "DESC", |m| {
        if m.data["role"] != "assistant" || m.data["finish"] != "stop" {
            return Ok(None);
        }
        let text = text_of(db, session, &m)?;
        let at = m.completed().map_or_else(String::new, js::iso);
        Ok((!text.is_empty()).then_some((text, at)))
    })
}

impl Opencode {
    /// The brief and the report of a sub-agent of a listed session. None if it is not one.
    pub fn run(&self, id: &str, session: &str, now: f64) -> Option<(String, String)> {
        self.read_run(id, session, now).ok().flatten()
    }

    fn read_run(&self, id: &str, session: &str, now: f64) -> Result<Option<(String, String)>> {
        let Some(db) = Store::open(&self.file)? else {
            return Ok(None);
        };
        let tops = recent(&db, now);
        let top = tops.iter().find(|s| s.id == session);
        if !top.is_some_and(|s| s.members[1..].iter().any(|m| m == id)) {
            return Ok(None);
        }
        let report = last_result(&db, id)?.map(|(text, _)| text);
        Ok(Some((
            first_request(&db, id)?.unwrap_or_default(),
            report.unwrap_or_default(),
        )))
    }
}

/// The files of a finished tool call, as the blocks of a Claude Code log that Tracker reads.
/// The "patch" parts are not used: they also list what others changed in the folder meanwhile.
fn blocks(id: &str, part: &Value, dir: &Path) -> Vec<Value> {
    let (tool, state) = (part["tool"].as_str().unwrap_or(""), &part["state"]);
    let (input, facts) = (&state["input"], &state["metadata"]);
    if state["status"] != "completed" {
        return Vec::new();
    }
    // opencode 2 calls it "path".
    let named = match &input["filePath"] {
        Value::Null => &input["path"],
        path => path,
    };
    let file = |path: &Value| {
        let path = path.as_str().filter(|p| !p.is_empty())?;
        Some(json!({ "file_path": dir.join(native(path)).to_str()? }))
    };
    let mut calls: Vec<(&str, Option<Value>)> = Vec::new();
    match tool {
        "read" => calls.push(("Read", file(named))),
        "write" => calls.push(("Write", file(named))),
        "edit" => calls.push(("Edit", file(named))),
        "apply_patch" => {
            for f in facts["files"].as_array().into_iter().flatten() {
                let to = match &f["movePath"] {
                    Value::Null => &f["filePath"],
                    to => to,
                };
                match f["type"].as_str() {
                    Some("add") => calls.push(("Write", file(to))),
                    Some("update" | "move") => calls.push(("Edit", file(to))),
                    _ => {}
                }
            }
        }
        // The same tool in opencode 2. Of a moved file it tells the new place.
        "patch" => {
            for f in facts["files"].as_array().into_iter().flatten() {
                match f["status"].as_str() {
                    Some("added") => calls.push(("Write", file(&f["file"]))),
                    Some("modified") => calls.push(("Edit", file(&f["file"]))),
                    _ => {}
                }
            }
        }
        // As in a Claude Code log, a command that failed wrote nothing for sure.
        "bash" | "shell" if facts["exit"] != 0 => {}
        _ => calls.push((tool, Some(input.clone()))),
    }
    let answer = if tool == "write" && facts["exists"] == true {
        "The file has been updated"
    } else {
        ""
    };
    let mut found = Vec::new();
    for (i, (name, input)) in calls.into_iter().enumerate() {
        if let Some(input) = input {
            let id = format!("{id} {i}");
            found.push(json!({ "type": "tool_use", "id": id, "name": name, "input": input }));
            found.push(json!({ "type": "tool_result", "tool_use_id": id, "content": answer }));
        }
    }
    found
}

/// The files and addresses of one session. `spoken` are the messages whose texts count: for the main
/// chat all its answers. Of a sub-agent only the report counts, as for Claude Code.
pub(super) fn refs(
    db: &Store,
    session: &str,
    directory: &str,
    spoken: Option<&HashSet<String>>,
) -> Result<Arc<Refs>> {
    let mut track = Tracker::default();
    let filter = "kind = 'text' OR tool IN ('read', 'write', 'edit', 'apply_patch', 'patch', 'bash', 'shell') OR tool LIKE '%screenshot%'";
    db.parts(session, None, filter, |id, message, part| {
        let time = |t: &Value| t["end"].as_f64().or(t["start"].as_f64()).map(js::iso);
        if part["type"] == "text" {
            let hidden = js::truthy(&part["synthetic"]) || js::truthy(&part["ignored"]);
            if !hidden && spoken.is_some_and(|ids| ids.contains(&message)) {
                let at = time(&part["time"]);
                track.hear(part["text"].as_str().unwrap_or(""), at.as_deref());
            }
            return;
        }
        // Another full path replaces the folder of the session.
        let dir = Path::new(directory);
        let dir = match part["state"]["input"]["workdir"].as_str() {
            Some(other) if !other.is_empty() => dir.join(native(other)),
            _ => dir.into(),
        };
        let at = time(&part["state"]["time"]);
        track.read(&blocks(&id, &part, &dir), dir.to_str(), at.as_deref());
    })?;
    if spoken.is_none()
        && let Some((report, at)) = last_result(db, session)?
    {
        track.hear(&report, Some(&at));
    }
    Ok(track.done().1)
}

#[test]
fn reads_are_references_not_writes() {
    let dir = std::env::temp_dir();
    let mut tracker = Tracker::default();
    for path in ["example.rs", ".env"] {
        let part = json!({"tool":"read","state":{"status":"completed","input":{"path":path}}});
        tracker.read(&blocks(path, &part, &dir), dir.to_str(), None);
    }
    let (writes, log) = tracker.done();
    assert!(writes.is_empty());
    let list = crate::refs::references(&crate::refs::Sources {
        logs: vec![(None, log)],
        ..Default::default()
    });
    assert_eq!(list.items.len(), 1);
    assert_eq!(json!(list.items)[0]["name"], "example.rs");
    assert_eq!(json!(list.items)[0]["written"], false);
}

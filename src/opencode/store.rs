//! The database of opencode 1 or 2, always given out in the shape of opencode 1.
//!
//! opencode 2 has its own tables: session_v2, session_message (one row for each message, in the order of
//! `seq`) and session_part (what an answer is made of). It copies the sessions of opencode 1 to them, with the
//! parts inside of the message, and leaves the old tables as they are.

use std::{
    collections::{HashMap, HashSet},
    ops::Deref,
    path::Path,
    time::Duration,
};

use rusqlite::{Connection, OpenFlags, OptionalExtension, Row, params_from_iter};
use serde_json::{Value, json};

use super::{Message, Result};
use crate::js;

/// What opencode 2 puts before the brief of a sub-agent.
const SUB_AGENT: &str = "You are a subagent spawned by another session.\n";

pub(super) struct Store {
    db: Connection,
    pub listed: Vec<Listed>,
    /// The listed sessions that are read from the tables of opencode 2.
    new: HashSet<String>,
}

impl Deref for Store {
    type Target = Connection;

    fn deref(&self) -> &Connection {
        &self.db
    }
}

#[derive(Clone)]
pub(super) struct Listed {
    pub id: String,
    pub parent: Option<String>,
    pub title: String,
    pub directory: String,
    pub created: i64,
    pub changed: i64,
    pub archived: bool,
}

/// What opencode 2 records of the work of a session.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Turn {
    /// It works, or was killed while it did.
    Open,
    Stopped,
    Over,
}

fn listed(db: &Connection, table: &str) -> Result<Vec<Listed>> {
    let mut query = db.prepare(&format!(
        "SELECT id, parent_id, title, directory, time_created, time_updated, time_archived FROM {table}"
    ))?;
    let rows = query.query_map([], |row| {
        let parent: Option<String> = row.get(1)?;
        let title: Option<String> = row.get(2)?;
        Ok(Listed {
            id: row.get(0)?,
            parent: parent.filter(|p| !p.is_empty()),
            // opencode 2 has none until its model made one up.
            title: title.unwrap_or_default(),
            directory: row.get(3)?,
            created: row.get(4)?,
            changed: row.get(5)?,
            archived: row.get::<_, Option<i64>>(6)?.unwrap_or(0) != 0,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

impl Store {
    /// None if the database is missing.
    pub fn open(file: &Path) -> Result<Option<Self>> {
        if !file.exists() {
            return Ok(None);
        }
        let db = Connection::open_with_flags(
            file,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        db.busy_timeout(Duration::from_secs(1))?;
        let has = |table: &str| {
            let sql = "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?";
            let found = db.query_row(sql, [table], |_| Ok(())).optional();
            found.map(|found| found.is_some())
        };
        let mut all = match has("session")? {
            true => listed(&db, "session")?,
            false => Vec::new(),
        };
        let mut new = HashSet::new();
        if has("session_v2")? {
            let copies = listed(&db, "session_v2")?;
            let changed: HashMap<&str, i64> = copies.iter().map(|s| (&*s.id, s.changed)).collect();
            // Set once all sessions of opencode 1 were copied.
            let copied = db.query_row(
                "SELECT time_updated FROM kv WHERE key = 'migration.v1-v2' AND json_extract(value, '$.phase') = 'completed'",
                [],
                |row| row.get::<_, i64>(0),
            );
            let copied = copied.ok();
            // The original until the copy goes on. One without a copy was deleted in opencode 2,
            // unless opencode 1 made it later.
            all.retain(|old| match changed.get(&*old.id) {
                Some(copy) => old.changed >= *copy,
                None => copied.is_none_or(|at| old.changed > at),
            });
            let kept: HashSet<String> = all.iter().map(|s| s.id.clone()).collect();
            for copy in copies {
                if !kept.contains(&copy.id) {
                    new.insert(copy.id.clone());
                    all.push(copy);
                }
            }
        }
        Ok(Some(Self {
            db,
            listed: all,
            new,
        }))
    }

    pub fn is_new(&self, session: &str) -> bool {
        self.new.contains(session)
    }

    /// The table with the row of a session. Both have the same columns.
    pub fn table(&self, session: &str) -> &'static str {
        if self.is_new(session) {
            "session_v2"
        } else {
            "session"
        }
    }

    /// None if only the messages can tell: opencode 1, or a session that opencode 2 only copied.
    pub fn turn(&self, session: &str) -> Result<Option<Turn>> {
        if !self.is_new(session) {
            return Ok(None);
        }
        let sql = "SELECT time_busy, time_idle, idle_outcome FROM session_v2 WHERE id = ?";
        let (busy, idle, outcome) = self.query_row(sql, [session], |row| {
            let time = |at| row.get::<_, Option<i64>>(at);
            Ok((time(0)?, time(1)?, row.get::<_, Option<String>>(2)?))
        })?;
        // The time and outcome of the turn before stay while it works.
        Ok(busy.map(|busy| match outcome.as_deref() {
            _ if idle.is_none_or(|idle| busy > idle) => Turn::Open,
            Some("interrupted") => Turn::Stopped,
            _ => Turn::Over,
        }))
    }

    /// The messages up to a place, or all.
    pub fn messages(&self, session: &str, order: &str) -> String {
        if self.is_new(session) {
            // The others are notes, such as "idle", or what opencode itself told the model.
            format!(
                "SELECT id, data, seq, type FROM session_message WHERE session_id = ? AND type IN ('user', 'assistant', 'compaction') AND (seq, id) <= (?, ?) ORDER BY seq {order}"
            )
        } else {
            format!(
                "SELECT id, data, time_created, NULL FROM message WHERE session_id = ? AND (time_created, id) <= (?, ?) ORDER BY time_created {order}, id {order}"
            )
        }
    }

    /// The message that holds a part of a session.
    pub fn holder(&self, session: &str, part: &str) -> Result<Option<Message>> {
        let (sql, id) = if self.is_new(session) {
            (
                "SELECT id, data, seq, type FROM session_message WHERE id = ? AND session_id = ?",
                part.rsplit_once(':').map_or("", |(message, _)| message),
            )
        } else {
            (
                "SELECT m.id, m.data, m.time_created, NULL FROM part p JOIN message m ON m.id = p.message_id WHERE p.id = ? AND p.session_id = ?",
                part,
            )
        };
        let mut query = self.prepare(sql)?;
        let mut rows = query.query([id, session])?;
        rows.next()?.map(Message::read).transpose()
    }

    /// The parts of one message, or of all answers of a session, for which `filter` holds. It can use `kind`
    /// and `tool`. Those that cannot be read are left out.
    pub fn parts(
        &self,
        session: &str,
        message: Option<&str>,
        filter: &str,
        mut see: impl FnMut(String, String, Value),
    ) -> Result<()> {
        let one = |column: &str| message.map_or(String::new(), |_| format!("AND {column} = ?2"));
        let new = self.is_new(session);
        let (found, name, order) = if new {
            let rows = format!(
                "SELECT p.message_id AS message, p.ordinal AS at, p.data, p.time_created AS made, p.time_updated AS done, m.seq
                 FROM session_part p JOIN session_message m ON m.id = p.message_id WHERE p.session_id = ?1 {}
                 UNION ALL SELECT m.id, c.key, c.value, m.time_created, m.time_updated, m.seq
                 FROM session_message m, json_each(m.data, '$.content') c WHERE m.session_id = ?1 AND m.type = 'assistant' {}",
                one("p.message_id"),
                one("m.id")
            );
            // Such an id sorts as its part does.
            let rows = format!("SELECT printf('%s:%06d', message, at) AS id, * FROM ({rows})");
            (rows, "name", "seq, at")
        } else {
            let one = one("message_id");
            let rows = format!(
                "SELECT id, message_id AS message, data, NULL AS made, NULL AS done FROM part WHERE session_id = ?1 {one}"
            );
            (rows, "tool", "id")
        };
        let read = |key: &str| {
            format!("CASE WHEN json_valid(data) THEN json_extract(data, '$.{key}') END")
        };
        let mut query = self.prepare(&format!(
            "SELECT id, message, data, made, done FROM (SELECT *, {} AS kind, {} AS tool FROM ({found})) WHERE {filter} ORDER BY {order}",
            read("type"),
            read(name)
        ))?;
        let mut rows = query.query(params_from_iter([Some(session), message].iter().flatten()))?;
        while let Some(row) = rows.next()? {
            let Ok(mut part) = json(row, 2) else { continue };
            if new {
                part = old_part(part, row.get(3)?, row.get(4)?);
            }
            see(row.get(0)?, row.get(1)?, part);
        }
        Ok(())
    }

    /// The skills that the user called: opencode 2 records them as messages. With their times.
    pub fn called_skills(&self, session: &str) -> Result<Vec<(String, i64)>> {
        if !self.is_new(session) {
            return Ok(Vec::new());
        }
        let mut query = self.prepare(
            "SELECT json_extract(data, '$.skill'), time_created FROM session_message WHERE session_id = ? AND type = 'skill' ORDER BY seq",
        )?;
        let rows = query.query_map([session], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

pub(super) fn json(row: &Row, column: usize) -> Result<Value> {
    Ok(serde_json::from_str(row.get_ref(column)?.as_str()?)?)
}

impl Message {
    /// A row with its id, data, place, and for opencode 2 its type.
    pub(super) fn read(row: &Row) -> Result<Self> {
        let mut data = json(row, 1)?;
        if let Some(kind) = row.get::<_, Option<String>>(3)? {
            // A summary that replaces the chat before it.
            if kind == "compaction" {
                data["summary"] = json!(data["status"] == "completed");
            }
            data["role"] = json!(kind);
            data["modelID"] = data["model"]["id"].clone();
            data["providerID"] = data["model"]["providerID"].clone();
            if data["error"]["type"] == "aborted" {
                data["error"]["name"] = json!("MessageAbortedError");
            }
        }
        Ok(Self {
            id: row.get(0)?,
            data,
            at: row.get(2)?,
        })
    }

    /// What the user wrote. In opencode 2 it is no part.
    pub(super) fn typed(&self) -> Option<&str> {
        let text = self.data["text"]
            .as_str()
            .filter(|_| self.data["role"] == "user")?;
        Some(text.strip_prefix(SUB_AGENT).unwrap_or(text))
    }
}

/// A part of opencode 2 in the shape of opencode 1. The names of the tools and of their input stay.
fn old_part(mut part: Value, made: i64, done: i64) -> Value {
    if part["type"] == "text" {
        part["time"] = json!({ "start": made, "end": done });
    }
    if part["type"] != "tool" {
        return part;
    }
    let time = part["time"].take();
    let mut state = part["state"].take();
    if !state.is_object() {
        state = json!({});
    }
    let texts = state["content"].as_array().into_iter().flatten();
    let texts: Vec<&str> = texts.filter_map(|c| c["text"].as_str()).collect();
    let output = texts.join("\n");
    // Its answer tells the two apart. A copy from opencode 1 has this already.
    if part["name"] == "write" && state["metadata"]["exists"].is_null() {
        let mut facts = state["metadata"].take();
        if !facts.is_object() {
            facts = json!({});
        }
        facts["exists"] = json!(output.starts_with("Wrote "));
        state["metadata"] = facts;
    }
    if state["status"] != "error" {
        state["output"] = json!(output);
    }
    state["error"] = state["error"]["message"].take();
    let start = if js::truthy(&time["ran"]) {
        &time["ran"]
    } else {
        &time["created"]
    };
    state["time"] = json!({ "start": start, "end": time["completed"] });
    json!({ "type": "tool", "tool": part["name"], "state": state })
}

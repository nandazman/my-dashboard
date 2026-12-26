//! The steps of one opencode session. Messages and parts are read from the newest on by their indexes,
//! and only as many as one answer holds.

use rusqlite::params;
use serde_json::Value;

use super::{Message, Opencode, Result, latest, parts, recent, status_of, store::Store};
use crate::{
    history::{self, Ask, Detail, MAX_PAGE, PAGE, Page, Step},
    js,
};

/// A tool call or a visible text as a step. None for the other parts.
fn step(id: &str, part: &Value, message: &Message, chat: &str) -> Option<Step> {
    let time = |t: &Value| t.as_f64().filter(|t| *t != 0.0).map(js::iso);
    let made = || time(&message.data["time"]["created"]);
    if part["type"] == "text" {
        let hidden = js::truthy(&part["synthetic"]) || js::truthy(&part["ignored"]);
        let text = history::line(part["text"].as_str().unwrap_or(""));
        return (!hidden && !text.is_empty()).then(|| Step {
            id: id.into(),
            tool: None,
            text,
            at: time(&part["time"]["start"]).or_else(made),
            end: None,
            status: "",
        });
    }
    if part["type"] != "tool" {
        return None;
    }
    let state = &part["state"];
    let over = message.completed().is_some() || message.failed();
    let status = match state["status"].as_str() {
        // As in a Claude Code log, a command that ended with an error failed.
        Some("completed") if state["metadata"]["exit"].as_i64().unwrap_or(0) != 0 => "failed",
        Some("completed") => "ok",
        Some("error") => "failed",
        _ if over => "none",
        _ if part["tool"] == "question" => history::unanswered("waiting"),
        _ => history::unanswered(chat),
    };
    Some(Step {
        id: id.into(),
        tool: Some(history::line(part["tool"].as_str().unwrap_or("tool"))),
        text: history::about(&state["input"]),
        at: time(&state["time"]["start"]).or_else(made),
        end: time(&state["time"]["end"]),
        status,
    })
}

impl Opencode {
    /// `agent` is a sub-agent of the listed session, or "" for its main chat. None if it is not one.
    pub fn history(&self, session: &str, agent: &str, ask: &Ask, now: f64) -> Option<Page> {
        self.read_history(session, agent, ask, now).ok().flatten()
    }

    pub fn step(&self, session: &str, agent: &str, id: &str, now: f64) -> Option<Detail> {
        self.read_step(session, agent, id, now).ok().flatten()
    }

    /// The database, and the session of that chat.
    fn chat_of(&self, session: &str, agent: &str, now: f64) -> Result<Option<(Store, String)>> {
        let Some(db) = Store::open(&self.file)? else {
            return Ok(None);
        };
        let tops = recent(&db, now);
        let top = tops.iter().find(|s| s.id == session);
        let found = match agent {
            "" => top.map(|s| s.id.clone()),
            _ => top.and_then(|s| s.members[1..].iter().find(|m| *m == agent).cloned()),
        };
        Ok(found.map(|id| (db, id)))
    }

    fn read_history(
        &self,
        session: &str,
        agent: &str,
        ask: &Ask,
        now: f64,
    ) -> Result<Option<Page>> {
        let Some((db, id)) = self.chat_of(session, agent, now)? else {
            return Ok(None);
        };
        let updated = db.listed.iter().find(|s| s.id == id);
        let updated = updated.map_or(0, |s| s.changed);
        let last = latest(&db, &id)?.and_then(|(last, _)| last);
        let chat = status_of(db.turn(&id)?, last.as_ref(), updated, now);

        // Past every id and time that there is.
        let mut from = (i64::MAX, String::new(), "\u{10ffff}".to_string());
        if let Some(before) = &ask.before {
            let Some(message) = db.holder(&id, before)? else {
                return Ok(None);
            };
            from = (message.at, message.id, before.clone());
        }
        let mut messages = db.prepare(&db.messages(&id, "DESC"))?;
        let mut page = Page::default();
        let mut reached = ask.through.is_none();
        let mut rows = messages.query(params![id, from.0, from.1])?;
        while let Some(row) = rows.next()? {
            // A row that cannot be read leaves the others.
            let Ok(message) = Message::read(row) else {
                continue;
            };
            if message.data["role"] != "assistant" {
                continue;
            }
            let end = if message.id == from.1 {
                &from.2
            } else {
                "\u{10ffff}"
            };
            for (part, data) in parts(&db, &id, &message)?.iter().rev() {
                if part.as_str() >= end {
                    continue;
                }
                let Some(step) = step(part, data, &message, chat) else {
                    continue;
                };
                let many = page.steps.len();
                if many >= MAX_PAGE || (many >= PAGE && reached) {
                    page.more = true;
                    return Ok(Some(page));
                }
                reached |= ask.through.as_ref() == Some(&step.id);
                page.steps.push(step);
            }
        }
        Ok(Some(page))
    }

    fn read_step(&self, session: &str, agent: &str, id: &str, now: f64) -> Result<Option<Detail>> {
        let Some((db, chat)) = self.chat_of(session, agent, now)? else {
            return Ok(None);
        };
        let Some(message) = db.holder(&chat, id)? else {
            return Ok(None);
        };
        let found = parts(&db, &chat, &message)?;
        let Some((_, part)) = found.into_iter().find(|(part, _)| part == id) else {
            return Ok(None);
        };
        // The same parts as in the list: not what the user typed, nor hidden text.
        if message.data["role"] != "assistant" || step(id, &part, &message, "").is_none() {
            return Ok(None);
        }
        if part["type"] == "text" {
            return Ok(Some(Detail {
                output: history::detail(part["text"].as_str().unwrap_or("")),
                ..Detail::default()
            }));
        }
        let state = &part["state"];
        let said = state["output"].as_str().or(state["error"].as_str());
        Ok(Some(Detail {
            input: history::fields(&state["input"]),
            output: history::detail(said.unwrap_or("")),
        }))
    }
}

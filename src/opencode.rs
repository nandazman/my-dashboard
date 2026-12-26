//! opencode sessions, read from its SQLite database. The database is large, so messages and parts
//! are only ever looked up by session_id, and the event table is not read at all.

use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
};

use rusqlite::params;
use serde_json::{Value, json};

use crate::{
    js,
    meter::{Context, Usage},
    models::{WindowReader, Windows},
    refs::Sources,
    runs::{self, Agent, Chat, MAX_REQUEST, Question, RECENT_MS, RUNNING_MS, Session},
};

mod details;
mod history;
mod store;

use store::{Store, Turn};

type Failure = Box<dyn std::error::Error>;
type Result<T> = std::result::Result<T, Failure>;

pub struct Opencode {
    file: PathBuf,
    /// A finished answer no longer changes, so whether it ends with a question is read once.
    /// By session: the message and its time, and the question.
    asks: HashMap<String, (String, Option<String>)>,
    windows: WindowReader,
}

struct Top {
    id: String,
    title: String,
    directory: String,
    created: i64,
    /// The latest change of the session or a sub-agent session.
    changed: i64,
    /// The session and its sub-agent sessions.
    members: Vec<String>,
}

struct Message {
    id: String,
    data: Value,
    /// Its place among the messages of the session.
    at: i64,
}

impl Message {
    fn completed(&self) -> Option<f64> {
        self.data["time"]["completed"]
            .as_f64()
            .filter(|t| *t != 0.0)
    }

    fn failed(&self) -> bool {
        js::truthy(&self.data["error"])
    }

    fn stopped(&self) -> bool {
        self.data["error"]["name"] == "MessageAbortedError"
    }

    /// A failed or aborted answer is over too.
    fn done(&self) -> bool {
        self.completed().is_some() && (self.data["finish"] == "stop" || self.failed())
    }
}

/// Top-level sessions, not archived, that changed in the last 24 hours, or whose sub-agent session did.
fn recent(db: &Store, now: f64) -> Vec<Top> {
    let mut tops = Vec::new();
    let mut kids: HashMap<String, Vec<(String, i64)>> = HashMap::new();
    for s in db.listed.iter().cloned() {
        match s.parent {
            Some(parent) => kids.entry(parent).or_default().push((s.id, s.changed)),
            None if !s.archived => tops.push(Top {
                members: vec![s.id.clone()],
                id: s.id,
                title: s.title,
                directory: s.directory,
                created: s.created,
                changed: s.changed,
            }),
            None => {}
        }
    }
    for top in &mut tops {
        let mut next = 0;
        while next < top.members.len() {
            for (id, changed) in kids.get(&top.members[next]).into_iter().flatten() {
                if !top.members.contains(id) {
                    top.members.push(id.clone());
                    top.changed = top.changed.max(*changed);
                }
            }
            next += 1;
        }
    }
    tops.retain(|s| now - (s.changed as f64) < RECENT_MS);
    tops
}

/// The state of a sub-agent session, as for a Claude Code one.
fn status_of(turn: Option<Turn>, last: Option<&Message>, updated: i64, now: f64) -> &'static str {
    match (turn, last) {
        (Some(Turn::Stopped), _) => "stopped",
        (Some(Turn::Over), _) => "done",
        (None, Some(last)) if last.stopped() => "stopped",
        (None, Some(last)) if last.done() => "done",
        _ if now - (updated as f64) < RUNNING_MS => "running",
        _ => "unknown",
    }
}

/// What the last request of a session held.
fn context(db: &Store, session: &str, windows: &Windows) -> Result<Option<Context>> {
    // Not all of a long session whose provider gives no numbers.
    const MAX_SEEN: usize = 50;
    let mut seen = 0;
    let found = find(db, session, "DESC", |m| {
        seen += 1;
        let t = &m.data["tokens"];
        let count = |v: &Value| v.as_u64().unwrap_or(0);
        let used = count(&t["input"]) + count(&t["cache"]["read"]) + count(&t["cache"]["write"]);
        let summary = js::truthy(&m.data["summary"]);
        let counts = match m.data["role"].as_str() {
            Some("assistant") => used > 0,
            Some("compaction") => summary,
            _ => false,
        };
        if !counts {
            return Ok((seen >= MAX_SEEN).then_some(None));
        }
        let name = |key: &str| m.data[key].as_str().unwrap_or("");
        let model = name("modelID");
        let max = windows.get(&format!("{}/{model}", name("providerID")));
        // A summary was made from all of the chat, and replaces it.
        let used = (!summary).then_some(used);
        let max = max.ok_or("opencode's model list has no maximum for this model.");
        Ok(Some(Some(Context::new(used, max.copied(), model))))
    })?;
    Ok(found.flatten())
}

/// The sub-agents of a session as they started, with the tokens that opencode has added up itself.
fn agents(db: &Store, top: &Top, windows: &Windows, now: f64) -> Result<Vec<Agent>> {
    let mut found = Vec::new();
    for id in &top.members[1..] {
        let mut query = db.prepare(&format!(
            "SELECT title, time_created, time_updated, tokens_input, tokens_output + tokens_reasoning, tokens_cache_write, tokens_cache_read FROM {} WHERE id = ?",
            db.table(id)
        ))?;
        let (title, created, updated, usage) = query.query_row([id], |row| {
            let count = |at| row.get::<_, i64>(at).map(|n| n.max(0) as u64);
            let usage = Usage {
                input: count(3)?,
                output: count(4)?,
                cache_write: count(5)?,
                cache_read: count(6)?,
            };
            let title: Option<String> = row.get(0)?;
            Ok((
                title.unwrap_or_default(),
                row.get::<_, i64>(1)?,
                row.get::<_, i64>(2)?,
                usage,
            ))
        })?;
        let last = latest(db, id)?.and_then(|(last, _)| last);
        let ended = last.as_ref().and_then(Message::completed);
        let agent = Agent {
            id: id.clone(),
            description: js::cut(&js::one_line(&title), 100),
            agent_type: String::new(),
            model: None,
            effort: None,
            skills: Vec::new(),
            tools: 0,
            files: 0,
            started: Some(js::iso(created as f64)),
            ended: Some(js::iso(ended.unwrap_or(updated as f64))),
            status: status_of(db.turn(id)?, last.as_ref(), updated, now),
            waiting_for: None,
            usage: (!usage.is_empty()).then_some(usage),
            context: context(db, id, windows).unwrap_or_default(),
        };
        found.push((created, agent));
    }
    found.sort_by(|(a, x), (b, y)| a.cmp(b).then_with(|| x.id.cmp(&y.id)));
    Ok(found.into_iter().map(|(_, agent)| agent).collect())
}

/// Gives a session's messages to `pick`, one at a time so a long session is not loaded whole,
/// until it returns something.
fn find<T>(
    db: &Store,
    session: &str,
    order: &str,
    mut pick: impl FnMut(Message) -> Result<Option<T>>,
) -> Result<Option<T>> {
    let mut query = db.prepare(&db.messages(session, order))?;
    // Past every place and id that there is.
    let mut rows = query.query(params![session, i64::MAX, ""])?;
    while let Some(row) = rows.next()? {
        if let Some(found) = pick(Message::read(row)?)? {
            return Ok(Some(found));
        }
    }
    Ok(None)
}

/// The parts of a message with their ids, in order.
fn parts(db: &Store, session: &str, message: &Message) -> Result<Vec<(String, Value)>> {
    if let Some(text) = message.typed() {
        return Ok(vec![(
            String::new(),
            json!({ "type": "text", "text": text }),
        )]);
    }
    let mut found = Vec::new();
    db.parts(session, Some(&message.id), "1", |id, _, part| {
        found.push((id, part));
    })?;
    Ok(found)
}

fn text_of(db: &Store, session: &str, message: &Message) -> Result<String> {
    let texts: Vec<String> = parts(db, session, message)?
        .iter()
        .map(|(_, p)| p)
        .filter(|p| {
            p["type"] == "text" && !js::truthy(&p["synthetic"]) && !js::truthy(&p["ignored"])
        })
        .map(|p| js::string(&p["text"], ""))
        .collect();
    Ok(js::trim(&texts.join("\n")).into())
}

/// The last assistant message, and whether the user has written since. None for a session with no message.
fn latest(db: &Store, session: &str) -> Result<Option<(Option<Message>, bool)>> {
    let mut replied = false;
    let last = find(db, session, "DESC", |m| {
        let answer = m.data["role"] == "assistant";
        replied |= m.data["role"] == "user";
        Ok(answer.then_some(m))
    })?;
    Ok((last.is_some() || replied).then_some((last, replied)))
}

/// The unanswered call of the question tool.
fn popup(db: &Store, session: &str, message: &Message) -> Result<Option<Question>> {
    Ok(parts(db, session, message)?
        .iter()
        .map(|(_, p)| p)
        .find(|p| {
            p["type"] == "tool" && p["tool"] == "question" && p["state"]["status"] == "running"
        })
        .map(|call| Question::new(&call["state"]["input"])))
}

/// Whether opencode wrote to the session or a sub-agent session in the last 2 minutes, as for
/// a Claude Code log. A session's own time can stand still while an answer is being written.
fn fresh(db: &Store, s: &Top, now: f64) -> Result<bool> {
    if now - (s.changed as f64) < RUNNING_MS {
        return Ok(true);
    }
    for id in &s.members {
        let table = if db.is_new(id) {
            "session_part"
        } else {
            "part"
        };
        let sql = format!("SELECT max(time_updated) AS at FROM {table} WHERE session_id = ?");
        let at: Option<i64> = db.query_row(&sql, params![id], |row| row.get(0))?;
        if at.is_some_and(|at| now - (at as f64) < RUNNING_MS) {
            return Ok(true);
        }
    }
    Ok(false)
}

impl Opencode {
    pub fn new(file: PathBuf) -> Self {
        let home = std::env::home_dir().unwrap_or_default();
        Self {
            file,
            asks: HashMap::new(),
            windows: WindowReader::new(&|name| std::env::var(name).ok(), &home),
        }
    }

    /// Rows in the shape of the Claude Code ones. Empty when the database is missing or a query fails.
    pub fn sessions(&mut self, now: f64) -> Vec<Session> {
        self.read_sessions(now).unwrap_or_default()
    }

    fn read_sessions(&mut self, now: f64) -> Result<Vec<Session>> {
        let Some(db) = Store::open(&self.file)? else {
            return Ok(Vec::new());
        };
        let mut found = Vec::new();
        for s in recent(&db, now) {
            // Nobody typed anything into a session without messages.
            if let Some((last, replied)) = latest(&db, &s.id)? {
                found.push(self.row(&db, s, last.as_ref(), replied, now)?);
            }
        }
        Ok(found)
    }

    fn row(
        &mut self,
        db: &Store,
        s: Top,
        last: Option<&Message>,
        replied: bool,
        now: f64,
    ) -> Result<Session> {
        let turn = db.turn(&s.id)?;
        let done = match turn {
            Some(turn) => turn != Turn::Open,
            None => last.is_some_and(Message::done),
        };
        let question = match last {
            Some(last) if !done => popup(db, &s.id, last)?,
            _ => None,
        };
        let line = match last {
            Some(last)
                if done
                    && last.done()
                    && !last.failed()
                    && !replied
                    && last.completed().is_some_and(|at| now - at < RECENT_MS) =>
            {
                self.plain_question(db, &s.id, last)?
            }
            _ => None,
        };
        let waiting = question.is_some() || line.is_some();
        // An older database without the token columns still lists its sessions.
        let windows = self.windows.read();
        let agents = agents(db, &s, &windows, now).unwrap_or_default();
        // In opencode 2 a chat can end while its sub-agents go on. They wake it up later.
        let helped = turn.is_some() && agents.iter().any(Agent::runs);
        let status = if waiting {
            "waiting"
        // An answer that stopped mid-way, as when opencode was killed, is not running.
        } else if helped || !done && fresh(db, &s, now)? {
            "active"
        } else {
            "idle"
        };
        let changed = js::iso(s.changed as f64);
        let cwd = runs::folder(&s.directory);
        Ok(Session {
            project: js::basename(&s.directory).into(),
            resume: runs::resume_command("opencode", &s.id, cwd.as_deref()),
            cwd,
            title: js::cut(&js::one_line(&s.title), 100),
            parent: None,
            started: Some(js::iso(s.created as f64)),
            ended: Some(Some(changed.clone())),
            waiting,
            waiting_for: match (&question, &line) {
                (Some(q), _) => js::cut(&js::one_line(&q.text), 120),
                (None, Some(line)) => runs::asked_in_text(line),
                (None, None) => String::new(),
            },
            plain_question: line.is_some(),
            main_working: false,
            reading_report: false,
            agents,
            main_usage: None,
            main_context: context(db, &s.id, &windows).unwrap_or_default(),
            status,
            hidden: false,
            last_activity: changed,
            source: Some("opencode"),
            opened: None,
            terminal: None,
            id: s.id,
        })
    }

    fn plain_question(
        &mut self,
        db: &Store,
        session: &str,
        message: &Message,
    ) -> Result<Option<String>> {
        let key = format!("{} {}", message.id, message.data["time"]["completed"]);
        if let Some((known, line)) = self.asks.get(session)
            && *known == key
        {
            return Ok(line.clone());
        }
        let line = runs::question_in(&text_of(db, session, message)?);
        self.asks.insert(session.into(), (key, line.clone()));
        Ok(line)
    }

    /// The request, last result and open question of a listed session. None if not listed.
    pub fn chat(&self, id: &str, now: f64) -> Option<Chat> {
        self.read_chat(id, now).ok().flatten()
    }

    fn read_chat(&self, id: &str, now: f64) -> Result<Option<Chat>> {
        let Some(db) = Store::open(&self.file)? else {
            return Ok(None);
        };
        if !recent(&db, now).iter().any(|s| s.id == id) {
            return Ok(None);
        }
        let request = details::first_request(&db, id)?.map(|text| js::cut(&text, MAX_REQUEST));
        let result = details::last_result(&db, id)?.map(|(text, _)| text);
        let question = match latest(&db, id)? {
            Some((Some(last), _)) if last.completed().is_none() => popup(&db, id, &last)?,
            _ => None,
        };
        Ok(Some(Chat {
            request: request.unwrap_or_default(),
            result: result.unwrap_or_default(),
            question,
        }))
    }
}

impl Opencode {
    /// The skills and tokens of a listed session and its sub-agent sessions, as /api/refs gives
    /// them for it, and what its files and addresses are made from. None if not listed.
    pub fn extras(&self, id: &str, now: f64) -> Option<(Value, Sources)> {
        self.read_extras(id, now).ok().flatten()
    }

    fn read_extras(&self, id: &str, now: f64) -> Result<Option<(Value, Sources)>> {
        let Some(db) = Store::open(&self.file)? else {
            return Ok(None);
        };
        let Some(top) = recent(&db, now).into_iter().find(|s| s.id == id) else {
            return Ok(None);
        };
        let of = db.listed.iter().filter(|s| top.members.contains(&s.id));
        let of = of.map(|s| (s.id.clone(), (s.title.clone(), s.created, s.changed)));
        let mut members: Vec<_> = of.collect();
        // The session first, then its sub-agent sessions as they started.
        members.sort_by(|(a, x), (b, y)| {
            (b == id)
                .cmp(&(a == id))
                .then(x.1.cmp(&y.1))
                .then_with(|| a.cmp(b))
        });
        let mut skills = Vec::new();
        let mut agents = Vec::new();
        let mut main_usage = None;
        let mut sources = Sources {
            cwd: runs::folder(&top.directory),
            ..Sources::default()
        };
        for (member, (title, created, updated)) in members {
            let agent = (member != id).then_some(member.as_str());
            let mut usage = None;
            let mut last = None;
            let mut answers = HashSet::new();
            find(&db, &member, "ASC", |m| {
                if m.data["role"] == "assistant" {
                    let t = &m.data["tokens"];
                    let count = |v: &Value| v.as_u64().unwrap_or(0);
                    // Reasoning is output too, as Claude Code counts it.
                    let counts = Usage {
                        input: count(&t["input"]),
                        output: count(&t["output"]) + count(&t["reasoning"]),
                        cache_write: count(&t["cache"]["write"]),
                        cache_read: count(&t["cache"]["read"]),
                    };
                    if !counts.is_empty() {
                        Usage::add(&mut usage, counts);
                    }
                    answers.insert(m.id.clone());
                    last = Some(m);
                }
                Ok(None::<()>)
            })?;
            db.parts(&member, None, "tool = 'skill'", |_, _, p| {
                let state = &p["state"];
                let name = state["input"]["name"].as_str();
                // opencode 2 takes an id.
                if state["status"] != "error"
                    && let Some(skill) = name.or(state["input"]["id"].as_str())
                    && !skill.is_empty()
                {
                    let at = state["time"]["start"].as_f64().filter(|t| *t != 0.0);
                    let at = at.map_or_else(String::new, js::iso);
                    skills.push(json!({ "skill": skill, "agent": agent, "at": at, "via": "tool" }));
                }
            })?;
            for (skill, at) in db.called_skills(&member)? {
                let at = js::iso(at as f64);
                skills.push(json!({ "skill": skill, "agent": agent, "at": at, "via": "command" }));
            }
            // A part that cannot be read leaves the skills and tokens.
            let spoken = agent.is_none().then_some(&answers);
            let refs = details::refs(&db, &member, &top.directory, spoken).unwrap_or_default();
            sources.logs.push((agent.map(Into::into), refs));
            if agent.is_none() {
                main_usage = usage;
                continue;
            }
            let status = status_of(db.turn(&member)?, last.as_ref(), updated, now);
            let ended = last.as_ref().and_then(Message::completed);
            let mut found = json!({
                "id": member,
                "description": js::cut(&js::one_line(&title), 100),
                "started": js::iso(created as f64),
                "ended": js::iso(ended.unwrap_or(updated as f64)),
                "status": status,
            });
            if let Some(usage) = usage {
                found["usage"] = json!(usage);
            }
            agents.push(found);
        }
        let mut body = json!({ "skills": skills, "agents": agents });
        if let Some(usage) = main_usage {
            body["mainUsage"] = json!(usage);
        }
        Ok(Some((body, sources)))
    }
}

#[cfg(test)]
mod tests;

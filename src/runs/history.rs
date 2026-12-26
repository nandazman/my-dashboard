//! The steps of one Claude Code log. A log only grows and can be large, so only its new lines are read,
//! and the details of a step come from the lines that hold it.

use std::{
    collections::{HashMap, HashSet, hash_map::DefaultHasher},
    fs::File,
    hash::{Hash, Hasher},
    io::{self, BufRead, BufReader, Seek, SeekFrom},
    path::{Path, PathBuf},
};

use serde_json::Value;

use super::{Entry, entry};
use crate::{
    history::{self, Ask, Detail, MAX_PAGE, PAGE, Page, Step},
    js,
};

const MAX_LOGS: usize = 4;

struct Row {
    step: Step,
    /// Of the message, which can hold more calls.
    message: String,
    /// Of the call.
    call: String,
    /// Where its line starts, and the block in it.
    from: u64,
    block: usize,
    /// Where the line of its result starts.
    result: Option<u64>,
}

#[derive(Default)]
struct Log {
    read: u64,
    rows: Vec<Row>,
    calls: HashMap<String, usize>,
    /// A resumed log repeats entries.
    texts: HashSet<u64>,
}

/// The logs whose history is open now.
#[derive(Default)]
pub struct Histories(Vec<(PathBuf, Log)>);

impl Histories {
    /// `main`: of a main chat, whose log can also hold lines of sub-agents. `chat` is its state.
    pub fn page(&mut self, file: &Path, main: bool, chat: &str, ask: &Ask) -> Option<Page> {
        let log = self.log(file, main).ok()?;
        let place = |id: &Option<String>| match id {
            Some(id) => id.parse::<usize>().ok().map(Some),
            None => Some(None),
        };
        let end = place(&ask.before)?
            .unwrap_or(usize::MAX)
            .min(log.rows.len());
        let mut start = end.saturating_sub(PAGE);
        if let Some(through) = place(&ask.through)? {
            start = start.min(through).max(end.saturating_sub(MAX_PAGE));
        }
        let last = log.rows.last().map_or("", |row| &row.message);
        let steps = log.rows[start..end].iter().rev().map(|row| {
            let mut step = row.step.clone();
            // Claude Code goes on only when every call of a message has its result.
            if step.tool.is_some() && row.result.is_none() {
                step.status = history::unanswered(if row.message == last { chat } else { "" });
            }
            step
        });
        Some(Page {
            steps: steps.collect(),
            more: start > 0,
            total: Some(log.rows.len()),
        })
    }

    pub fn detail(&mut self, file: &Path, main: bool, id: &str) -> Option<Detail> {
        let row = self
            .log(file, main)
            .ok()?
            .rows
            .get(id.parse::<usize>().ok()?)?;
        let said = line_at(file, row.from)?;
        if row.step.tool.is_none() {
            let text = said
                .blocks()
                .get(row.block)
                .map(|b| js::string(&b["text"], ""));
            return Some(Detail {
                output: history::detail(&text.unwrap_or_else(|| said.text())),
                ..Detail::default()
            });
        }
        let output = row.result.and_then(|at| {
            let line = line_at(file, at)?;
            let of = |b: &&Value| b["type"] == "tool_result" && b["tool_use_id"] == *row.call;
            line.blocks().iter().find(of).map(|b| words(&b["content"]))
        });
        Some(Detail {
            input: history::fields(&said.blocks().get(row.block)?["input"]),
            output: history::detail(&output.unwrap_or_default()),
        })
    }

    fn log(&mut self, file: &Path, main: bool) -> io::Result<&Log> {
        let known = self.0.iter().position(|(path, _)| path == file);
        let (_, mut log) = known.map_or_else(Default::default, |at| self.0.remove(at));
        log.read(file, main)?;
        if self.0.len() >= MAX_LOGS {
            self.0.remove(0);
        }
        self.0.push((file.into(), log));
        Ok(&self.0[self.0.len() - 1].1)
    }
}

fn line_at(file: &Path, at: u64) -> Option<Entry> {
    let mut file = BufReader::new(File::open(file).ok()?);
    file.seek(SeekFrom::Start(at)).ok()?;
    let mut line = Vec::new();
    file.read_until(b'\n', &mut line).ok()?;
    entry(&line)
}

/// The text of a tool result.
fn words(content: &Value) -> String {
    let Some(blocks) = content.as_array() else {
        return js::string(content, "");
    };
    let texts = blocks.iter().map(|b| match b["type"].as_str() {
        Some("text") => js::string(&b["text"], ""),
        other => format!("[{}]", other.unwrap_or("data")),
    });
    texts.collect::<Vec<_>>().join("\n")
}

impl Log {
    fn read(&mut self, path: &Path, main: bool) -> io::Result<()> {
        let mut file = File::open(path)?;
        if file.metadata()?.len() < self.read {
            *self = Self::default();
        }
        file.seek(SeekFrom::Start(self.read))?;
        let mut file = BufReader::new(file);
        let mut line = Vec::new();
        while file.read_until(b'\n', &mut line)? > 0 {
            let found = entry(&line);
            // The end of a line that is being written comes later.
            if found.is_none() && !line.ends_with(b"\n") {
                break;
            }
            if let Some(e) = found.filter(|e| !(main && js::truthy(&e.is_sidechain))) {
                self.add(&e, self.read);
            }
            self.read += line.len() as u64;
            line.clear();
        }
        Ok(())
    }

    fn add(&mut self, e: &Entry, from: u64) {
        let time = e.time().map(String::from);
        if e.is("user") {
            for b in e.blocks().iter().filter(|b| b["type"] == "tool_result") {
                let call = b["tool_use_id"].as_str().unwrap_or("");
                if let Some(row) = self.calls.get(call).map(|at| &mut self.rows[*at])
                    && row.result.is_none()
                {
                    let failed = js::truthy(&b["is_error"]);
                    row.step.status = if failed { "failed" } else { "ok" };
                    row.step.end = time.clone();
                    row.result = Some(from);
                }
            }
        }
        if !e.is("assistant") {
            return;
        }
        let message = e.message["id"].as_str().or(e.time()).unwrap_or("");
        let mut add = |tool: Option<String>, text: String, call: &str, block: usize| {
            self.rows.push(Row {
                step: Step {
                    id: self.rows.len().to_string(),
                    tool,
                    text,
                    at: time.clone(),
                    end: None,
                    status: "",
                },
                message: message.into(),
                call: call.into(),
                from,
                block,
                result: None,
            });
            self.rows.len() - 1
        };
        let mut said = |text: &str| {
            let mut hash = DefaultHasher::new();
            (message, text).hash(&mut hash);
            !js::trim(text).is_empty() && self.texts.insert(hash.finish())
        };
        if let Some(text) = e.message["content"].as_str()
            && said(text)
        {
            add(None, history::line(text), "", 0);
        }
        for (i, b) in e.blocks().iter().enumerate() {
            let text = b["text"].as_str().unwrap_or("");
            if b["type"] == "text" && said(text) {
                add(None, history::line(text), "", i);
            }
            let call = b["id"].as_str().unwrap_or("");
            if b["type"] == "tool_use" && !self.calls.contains_key(call) {
                let tool = history::line(b["name"].as_str().unwrap_or("Tool"));
                let at = add(Some(tool), history::about(&b["input"]), call, i);
                self.calls.insert(call.into(), at);
            }
        }
    }
}

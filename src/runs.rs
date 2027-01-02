//! Sessions active in the last 24 hours, plus older ones that ran sub-agents, read from the Claude Code logs.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs, io,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    files, js,
    meter::{self, Context, Counts, Meter, Tally, Usage},
    refs::{Refs, Sources, Tracker},
};

mod history;
pub use history::Histories;

pub const RUNNING_MS: f64 = 2.0 * 60.0 * 1000.0;
const WAITING_MS: f64 = 24.0 * 60.0 * 60.0 * 1000.0;
pub const RECENT_MS: f64 = 24.0 * 60.0 * 60.0 * 1000.0;
pub const MAX_REQUEST: usize = 20_000;

/// What `claude agents --json` says about each open session.
pub type Live = HashMap<String, Open>;

#[derive(Clone, Debug, PartialEq)]
pub struct Open {
    pub status: String,
    pub waiting_for: String,
    /// More than one if the session is open twice.
    pub pids: Vec<u32>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Choice {
    label: String,
    description: String,
}

/// The first question of a popup, in full.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Question {
    pub text: String,
    options: Vec<Choice>,
}

impl Question {
    pub fn new(input: &Value) -> Self {
        let first = &input["questions"][0];
        let options = first["options"].as_array().map_or(&[][..], Vec::as_slice);
        Self {
            text: js::string(&first["question"], "Question for you"),
            options: options
                .iter()
                .map(|o| Choice {
                    label: js::string(&o["label"], ""),
                    description: js::string(&o["description"], ""),
                })
                .collect(),
        }
    }
}

/// The parts of a log line that are used. The rest is skipped without being stored.
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Entry {
    r#type: Value,
    timestamp: Value,
    message: Value,
    origin: Value,
    is_meta: Value,
    is_sidechain: Value,
    is_compact_summary: Value,
    cwd: Value,
    ai_title: Value,
    effort: Value,
    uuid: Value,
}

impl Entry {
    fn is(&self, kind: &str) -> bool {
        self.r#type == kind
    }

    fn blocks(&self) -> &[Value] {
        self.message["content"]
            .as_array()
            .map_or(&[], Vec::as_slice)
    }

    fn text(&self) -> String {
        match &self.message["content"] {
            Value::String(s) => s.clone(),
            _ => self
                .blocks()
                .iter()
                .filter(|b| b["type"] == "text")
                .map(|b| js::string(&b["text"], ""))
                .collect::<Vec<_>>()
                .join("\n"),
        }
    }

    fn time(&self) -> Option<&str> {
        self.timestamp.as_str().filter(|t| !t.is_empty())
    }

    fn at(&self) -> f64 {
        self.time().map_or(f64::NAN, js::parse_iso)
    }

    fn count(&self, meter: &mut Meter) {
        if js::truthy(&self.is_compact_summary) {
            meter.compacted();
        }
        let line = meter::Line {
            user: self.is("user"),
            message: &self.message,
            uuid: self.uuid.as_str(),
            time: self.time(),
            meta: js::truthy(&self.is_meta),
        };
        meter.read(line, || self.text());
    }

    /// A line the user may have typed: not from a sub-agent, a tool or Claude Code itself.
    fn typed(&self) -> bool {
        self.is("user")
            && !js::truthy(&self.is_meta)
            && !js::truthy(&self.is_sidechain)
            && !js::truthy(&self.is_compact_summary)
    }
}

/// User, assistant, title and API request lines only. The rest is large and unused.
fn wanted(line: &str) -> bool {
    line.match_indices("\"type\":\"").any(|(at, key)| {
        let rest = &line[at + key.len()..];
        ["user\"", "assistant\"", "ai-title\"", "api-request\""]
            .iter()
            .any(|kind| rest.starts_with(kind))
    })
}

/// JavaScript accepts half of a surrogate pair in a JSON string, and a log cuts text at any place.
/// Such a half becomes U+FFFD here, so the line is not lost.
fn mend_surrogates(line: &str) -> String {
    let unit =
        |s: &str| -> Option<u16> { u16::from_str_radix(s.strip_prefix("\\u")?.get(..4)?, 16).ok() };
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(at) = rest.find('\\') {
        out += &rest[..at];
        rest = &rest[at..];
        let take = match unit(rest) {
            Some(0xD800..=0xDBFF)
                if matches!(rest.get(6..).and_then(unit), Some(0xDC00..=0xDFFF)) =>
            {
                12
            }
            Some(0xD800..=0xDFFF) => {
                out += "\\ufffd";
                rest = &rest[6..];
                continue;
            }
            // The backslash and the character after it.
            _ => 1 + rest[1..].chars().next().map_or(0, char::len_utf8),
        };
        out += &rest[..take];
        rest = &rest[take..];
    }
    out + rest
}

/// None for a line that is not used, bad or partial.
fn entry(line: &[u8]) -> Option<Entry> {
    let line = String::from_utf8_lossy(line);
    if !wanted(&line) {
        return None;
    }
    let parsed = serde_json::from_str(&line);
    parsed
        .or_else(|_| serde_json::from_str(&mend_surrogates(&line)))
        .ok()
}

/// Calls `each` for every used line.
fn entries(file: &Path, mut each: impl FnMut(Entry)) -> io::Result<()> {
    skills::each_line(file, |line| {
        if let Some(entry) = entry(line) {
            each(entry);
        }
    })
}

/// Git Bash logs paths as /f/dir.
pub fn native(p: &str) -> String {
    let b = p.as_bytes();
    if cfg!(windows)
        && b.first() == Some(&b'/')
        && b.get(1).is_some_and(u8::is_ascii_alphabetic)
        && matches!(b.get(2), None | Some(b'/'))
    {
        let rest = p.get(3..).unwrap_or("");
        return js::normalize(&format!("{}:/{rest}", b[1].to_ascii_uppercase() as char));
    }
    js::normalize(p)
}

/// None when the folder is gone or not on this computer.
pub fn folder(cwd: &str) -> Option<String> {
    files::local_folder(&native(cwd))
}

/// The pages and the desktop notifications tell a permission prompt by this text.
pub const PERMISSION: &str = "Waiting for permission";

/// What a session that Claude Code calls "waiting" waits for.
pub fn popup_text(open: &Open) -> &'static str {
    if open.waiting_for.to_ascii_lowercase().contains("permission") {
        PERMISSION
    } else {
        "Waiting for your answer"
    }
}

/// The last line of an answer, if it ends with a question mark. Closing quotes, brackets and
/// Markdown marks may follow the mark.
pub fn question_in(answer: &str) -> Option<String> {
    let line = answer
        .trim_end_matches(js::is_space)
        .rsplit('\n')
        .next()
        .unwrap_or("");
    line.trim_end_matches(|c| js::is_space(c) || "\"'`*_~”’»)]}>）】」』".contains(c))
        .ends_with(['?', '？'])
        .then(|| js::one_line(line))
}

/// The label of a session that ended its answer with a question.
pub fn asked_in_text(line: &str) -> String {
    js::cut(&format!("Asked a question: {line}"), 120)
}

/// One shell line that goes to the session's folder and resumes it. None for an
/// id that is not plain letters, digits, "-" and "_", since it is pasted into a terminal.
pub fn resume_command(tool: &str, id: &str, cwd: Option<&str>) -> Option<String> {
    let plain = id.len() <= 128
        && id.starts_with(|c: char| c.is_ascii_alphanumeric())
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if !plain {
        return None;
    }
    let run = match tool {
        "codex" => format!("codex resume {id}"),
        "opencode" => format!("opencode --session {id}"),
        _ => format!("claude --resume {id}"),
    };
    let Some(cwd) = cwd else { return Some(run) };
    if cfg!(unix) {
        if cwd.chars().any(char::is_control) {
            return None;
        }
        // Escape backslashes outside quotes too, so fish and POSIX shells agree.
        let mut quoted = String::new();
        for c in cwd.chars() {
            match c {
                '\\' => quoted.push_str(r"'\\'"),
                '\'' => quoted.push_str(r"'\''"),
                _ => quoted.push(c),
            }
        }
        return Some(format!("cd '{quoted}' && {run}"));
    }
    // PowerShell also ends a single-quoted string at a curly quote. Doubling keeps any of them as text.
    let mut quoted = String::new();
    for c in cwd.chars() {
        quoted.push(c);
        if "'‘’‚‛".contains(c) {
            quoted.push(c);
        }
    }
    Some(format!("Set-Location -LiteralPath '{quoted}'; {run}"))
}

/// A question or plan approval in the log.
#[derive(Clone, Debug)]
struct Ask {
    text: String,
    at: f64,
    /// None for a plan approval.
    question: Option<Question>,
}

impl Ask {
    /// Only these two tools are known to wait for the user. A permission prompt is not logged
    /// until it is answered, so any other unanswered call may just be a slow one.
    fn new(call: &Value, at: f64) -> Option<Self> {
        let input = &call["input"];
        let (text, question) = match call["name"].as_str()? {
            "AskUserQuestion" => {
                let question = Question::new(input);
                (question.text.clone(), Some(question))
            }
            "ExitPlanMode" => {
                let plan = js::string(&input["plan"], "");
                let first = js::trim(&plan).split('\n').next().unwrap_or("");
                let hashes = first.trim_start_matches('#');
                let first = if hashes.len() < first.len() {
                    hashes.trim_start_matches(js::is_space)
                } else {
                    first
                };
                (format!("Approve the plan: {first}"), None)
            }
            _ => return None,
        };
        Some(Self {
            text: js::cut(&js::one_line(&text), 120),
            at,
            question,
        })
    }
}

/// Follows the log and finds the question that has no answer yet.
#[derive(Default)]
struct Asking {
    asks: Vec<(String, Ask)>,
    answered: HashSet<String>,
}

impl Asking {
    fn read(&mut self, e: &Entry) {
        let mut replied = false;
        for b in e.blocks() {
            if b["type"] == "tool_use"
                && let Some(ask) = Ask::new(b, e.at())
            {
                let id = js::string(&b["id"], "");
                match self.asks.iter_mut().find(|(known, _)| *known == id) {
                    Some((_, old)) => *old = ask,
                    None => self.asks.push((id, ask)),
                }
            }
            if b["type"] == "tool_result" {
                replied = true;
                self.answered.insert(js::string(&b["tool_use_id"], ""));
            }
        }
        // A typed message means the user moved on, even if the call never got a result.
        if e.is("user")
            && !replied
            && !js::truthy(&e.is_meta)
            && !js::truthy(&e.is_compact_summary)
            && (e.origin["kind"].is_null() || e.origin["kind"] == "human")
            && !e.text().is_empty()
        {
            self.asks.clear();
        }
    }

    /// Resumed logs repeat entries, so results are matched by id, not by order.
    fn pending(self) -> Option<Ask> {
        let answered = self.answered;
        self.asks
            .into_iter()
            .rfind(|(id, _)| !answered.contains(id))
            .map(|(_, ask)| ask)
    }
}

#[derive(Default)]
pub struct AgentLog {
    started: Option<String>,
    ended: Option<String>,
    prompt: String,
    report: String,
    model: Option<String>,
    effort: Option<String>,
    done: bool,
    /// The user stopped it, and nothing came after that.
    stopped: bool,
    skills: Vec<String>,
    tools: usize,
    files: Vec<String>,
    refs: Arc<Refs>,
    counts: Counts,
    ask: Option<Ask>,
}

fn parse_agent(file: &Path) -> io::Result<AgentLog> {
    let mut asking = Asking::default();
    let mut track = Tracker::default();
    let mut meter = Meter::default();
    let mut tools = HashSet::new();
    let mut handbacks = HashSet::new();
    let mut agent = AgentLog::default();
    entries(file, |e| {
        if !e.is("user") && !e.is("assistant") {
            return;
        }
        asking.read(&e);
        track.read(e.blocks(), e.cwd.as_str(), e.time());
        e.count(&mut meter);
        if let Some(time) = e.time() {
            agent.started.get_or_insert_with(|| time.into());
            agent.ended = Some(time.into());
        }
        if e.is("user") {
            if !js::truthy(&e.is_meta) && agent.prompt.is_empty() {
                agent.prompt = e.text();
            }
            // A handback ends the run, so the transcript stops at its tool result.
            agent.done = e.blocks().iter().any(|b| {
                b["type"] == "tool_result"
                    && handbacks.contains(&js::string(&b["tool_use_id"], ""))
                    && !js::truthy(&b["is_error"])
            });
            agent.stopped = e.text().starts_with("[Request interrupted");
            return;
        }
        agent.stopped = false;
        if let Some(model) = e.message["model"].as_str()
            && !model.is_empty()
            && model != "<synthetic>"
        {
            agent.model = Some(model.into());
        }
        if let Some(effort) = e.effort.as_str() {
            agent.effort = Some(effort.into());
        }
        for b in e.blocks().iter().filter(|b| b["type"] == "tool_use") {
            let id = js::string(&b["id"], "");
            if b["name"] == "Skill"
                && let Some(skill) = b["input"]["skill"].as_str()
                && !skill.is_empty()
                && !agent.skills.iter().any(|s| s == skill)
            {
                agent.skills.push(skill.into());
            }
            if b["name"] == "SubagentHandback" {
                handbacks.insert(id.clone());
                agent.report = js::string(&b["input"]["message"], "");
            }
            tools.insert(id);
        }
        let text = e.text();
        let said = js::trim(&text);
        agent.done = !said.is_empty()
            && e.message["stop_reason"]
                .as_str()
                .is_some_and(|stop| !stop.is_empty() && stop != "tool_use");
        if agent.done {
            agent.report = said.into();
        }
    })?;
    agent.tools = tools.len();
    track.hear(&agent.report, agent.ended.as_deref());
    (agent.files, agent.refs) = track.done();
    agent.counts = meter.done();
    agent.ask = asking.pending();
    Ok(agent)
}

/// The first message that the user typed.
struct Typed {
    title: String,
    parent: Option<String>,
    text: String,
}

impl Typed {
    /// A handoff prompt starts "Continued from: <session id>". The line after it names the new session.
    fn new(said: &str) -> Self {
        let plain = js::without_paste_tags(said, " ");
        let mut lines = plain.split('\n').map(js::trim).filter(|l| !l.is_empty());
        let parent = lines
            .next()
            .and_then(|l| l.strip_prefix("Continued from:"))
            .map(|id| id.trim_start_matches(js::is_space))
            .filter(|id| {
                !id.is_empty()
                    && id
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
            });
        Self {
            title: match parent {
                Some(_) => js::one_line(lines.next().unwrap_or("")),
                None => js::one_line(said),
            },
            parent: parent.map(Into::into),
            text: js::cut(js::trim(&js::without_paste_tags(said, "")), MAX_REQUEST),
        }
    }
}

#[derive(Default)]
pub struct SessionLog {
    title: String,
    parent: Option<String>,
    started: Option<String>,
    ended: Option<String>,
    /// The first one is where the session was started.
    cwd: Option<String>,
    /// The prompt of every tool call that has one, by call id.
    prompts: HashMap<String, String>,
    ask: Option<Ask>,
    /// The last answer ends with a question and nothing has happened since.
    plain_ask: Option<Ask>,
    /// The user typed something.
    real: bool,
    request: String,
    /// The last final answer.
    result: String,
    /// The main chat has sent a request and not given its final answer.
    turn_open: bool,
    /// A sub-agent's report came last, or started the open turn.
    reported: bool,
    refs: Arc<Refs>,
    counts: Counts,
}

fn parse_session(file: &Path) -> io::Result<SessionLog> {
    let mut asking = Asking::default();
    let mut track = Tracker::default();
    let mut meter = Meter::default();
    let mut human: Option<Typed> = None;
    let mut plain: Option<Typed> = None;
    let mut ai_title = String::new();
    let mut log = SessionLog::default();
    entries(file, |e| {
        let main = !js::truthy(&e.is_sidechain);
        if e.is("api-request") {
            log.turn_open |= main;
            return;
        }
        if log.cwd.is_none() {
            log.cwd = e.cwd.as_str().map(Into::into);
        }
        if e.is("ai-title")
            && let Some(title) = e.ai_title.as_str()
        {
            ai_title = title.into();
        }
        if let Some(time) = e.time() {
            log.started.get_or_insert_with(|| time.into());
            log.ended = Some(time.into());
        }
        if main {
            asking.read(&e);
            track.read(e.blocks(), e.cwd.as_str(), e.time());
            if e.is("user") || e.is("assistant") {
                e.count(&mut meter);
            }
            if e.is("assistant") {
                track.hear(&e.text(), e.time());
            }
        }
        if e.is("assistant") {
            for b in e.blocks().iter().filter(|b| b["type"] == "tool_use") {
                if let Some(prompt) = b["input"]["prompt"].as_str().filter(|p| !p.is_empty()) {
                    log.prompts.insert(js::string(&b["id"], ""), prompt.into());
                }
            }
            let stop = e.message["stop_reason"].as_str().unwrap_or("");
            if main && stop == "tool_use" {
                log.plain_ask = None;
            }
            if main && !stop.is_empty() && stop != "tool_use" {
                log.turn_open = false;
                log.reported = false;
            }
            // Claude Code writes its own notices, such as a usage limit, as "<synthetic>" answers.
            if main && !stop.is_empty() && stop != "tool_use" && e.message["model"] != "<synthetic>"
            {
                let text = e.text();
                let said = js::trim(&text);
                if !said.is_empty() {
                    log.plain_ask = question_in(said).map(|line| Ask {
                        text: asked_in_text(&line),
                        at: e.at(),
                        question: None,
                    });
                    log.result = said.into();
                }
            }
            return;
        }
        if main && e.is("user") {
            if e.text().starts_with("[Request interrupted") {
                log.turn_open = false;
                log.reported = false;
            } else if !log.turn_open {
                log.reported = ["peer", "task-notification"]
                    .iter()
                    .any(|kind| e.origin["kind"] == *kind);
            }
        }
        if !e.typed() {
            return;
        }
        // A new message from the user answers it.
        log.plain_ask = None;
        if human.is_some() {
            return;
        }
        let text = e.text();
        let said = js::one_line(&text);
        if said.is_empty() || said.starts_with('<') || said.starts_with("[Request interrupted") {
            return;
        }
        if e.origin["kind"] == "human" {
            human = Some(Typed::new(&text));
        } else if !js::truthy(&e.origin) && plain.is_none() {
            plain = Some(Typed::new(&text));
        }
    })?;
    log.ask = asking.pending();
    log.refs = track.done().1;
    log.counts = meter.done();
    if let Some(first) = human.or(plain) {
        log.real = true;
        log.title = first.title;
        log.parent = first.parent;
        log.request = first.text;
    }
    if log.title.is_empty() {
        log.title = js::one_line(&ai_title);
    }
    log.title = js::cut(&log.title, 100);
    Ok(log)
}

/// What a sub-agent's .meta.json says.
#[derive(Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Meta {
    description: Option<String>,
    agent_type: Option<String>,
    model: Option<String>,
    effort: Option<String>,
    tool_use_id: Option<String>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Agent {
    pub id: String,
    pub description: String,
    pub agent_type: String,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub skills: Vec<String>,
    pub tools: usize,
    pub files: usize,
    pub started: Option<String>,
    pub ended: Option<String>,
    pub status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub waiting_for: Option<String>,
    /// None if the log holds no token data.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub usage: Option<Usage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context: Option<Context>,
}

impl Agent {
    /// "unknown" is one that has written nothing for a while, as during a long command.
    pub fn runs(&self) -> bool {
        !matches!(self.status, "done" | "stopped")
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Session {
    pub id: String,
    pub project: String,
    pub cwd: Option<String>,
    pub resume: Option<String>,
    pub title: String,
    pub parent: Option<String>,
    pub started: Option<String>,
    /// The outer None leaves the field out.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ended: Option<Option<String>>,
    pub waiting: bool,
    pub waiting_for: String,
    #[serde(skip_serializing_if = "is_false")]
    pub plain_question: bool,
    /// The main chat itself works, not only its sub-agents.
    #[serde(skip_serializing_if = "is_false")]
    pub main_working: bool,
    /// A sub-agent's report started that work.
    #[serde(skip_serializing_if = "is_false")]
    pub reading_report: bool,
    pub agents: Vec<Agent>,
    /// The tokens of the main chat.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub main_usage: Option<Usage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub main_context: Option<Context>,
    pub status: &'static str,
    /// The user took it off the lists, see hidden.rs.
    #[serde(skip_serializing_if = "is_false")]
    pub hidden: bool,
    pub last_activity: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<&'static str>,
    /// Where it was opened: "app", "dash" or "outside". None if that is not certain, as for every session
    /// that this server did not start and that does not run now.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub opened: Option<&'static str>,
    /// Set if this server runs the session.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub terminal: Option<Terminal>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Terminal {
    pub id: String,
    pub tool: &'static str,
    pub exited: Option<u32>,
    /// Nothing is recorded of the session yet, or ever for a shell.
    pub only: bool,
    /// `dash` shows it in the user's own terminal.
    pub dash: bool,
    /// The id of the shell in which it was typed. It has the pane of that shell until it ends.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shell: Option<String>,
    /// The user closed it in the page, and nothing happened in it since. Its end is no news then.
    #[serde(skip_serializing_if = "is_false")]
    pub closed: bool,
    /// The prompts that /api/answer takes an answer to, see asks.rs.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub asks: Vec<Value>,
}

fn is_false(b: &bool) -> bool {
    !b
}

/// A listed agent's prompt, report and files.
#[derive(Clone)]
pub struct Detail {
    pub id: String,
    parent: Option<Arc<SessionLog>>,
    call: Option<String>,
    log: Arc<AgentLog>,
    file: PathBuf,
}

impl Detail {
    pub fn prompt(&self) -> &str {
        let call = self.call.as_ref();
        self.parent
            .as_ref()
            .and_then(|p| p.prompts.get(call?))
            .unwrap_or(&self.log.prompt)
    }

    pub fn report(&self) -> &str {
        &self.log.report
    }

    pub fn files(&self) -> &[String] {
        &self.log.files
    }
}

/// The request, last result and open question of a session.
#[derive(Debug, Default, PartialEq, Serialize)]
pub struct Chat {
    pub request: String,
    pub result: String,
    pub question: Option<Question>,
}

/// The listed sessions, latest activity first. Texts stay in the shared logs until asked for.
#[derive(Default)]
pub struct Scan {
    pub sessions: Vec<Session>,
    by_id: HashMap<String, Detail>,
    by_session: HashMap<(String, String), Detail>,
    chats: HashMap<String, Option<Arc<SessionLog>>>,
    refs: HashMap<String, Sources>,
    /// The log of each session.
    files: HashMap<String, PathBuf>,
}

/// The log of a main chat or a sub-agent.
pub struct Log {
    pub file: PathBuf,
    pub main: bool,
    /// The state of the chat, as of a sub-agent.
    pub status: &'static str,
}

impl Scan {
    /// `agent` is "" for the main chat.
    pub fn log(&self, session: &str, agent: &str) -> Option<Log> {
        let listed = self.sessions.iter().find(|s| s.id == session)?;
        if agent.is_empty() {
            return Some(Log {
                file: self.files.get(session)?.clone(),
                main: true,
                status: match listed.status {
                    _ if listed.waiting => "waiting",
                    _ if listed.main_working => "running",
                    "active" => "unknown",
                    _ => "done",
                },
            });
        }
        Some(Log {
            file: self.exact(agent, session)?.file.clone(),
            main: false,
            status: listed.agents.iter().find(|a| a.id == agent)?.status,
        })
    }

    /// Agent ids repeat across sessions, so the session's own match comes first.
    pub fn detail(&self, id: &str, session: &str) -> Option<&Detail> {
        self.exact(id, session).or_else(|| self.by_id.get(id))
    }

    /// Only the session's own agent: a file index means nothing in another one.
    pub fn exact(&self, id: &str, session: &str) -> Option<&Detail> {
        self.by_session.get(&(session.into(), id.into()))
    }

    /// What the References view of a session is made from.
    pub fn refs(&self, session: &str) -> Option<&Sources> {
        self.refs.get(session)
    }

    pub fn chat(&self, session: &str) -> Option<Chat> {
        let log = self.chats.get(session)?;
        Some(log.as_ref().map_or_else(Chat::default, |log| Chat {
            request: log.request.clone(),
            result: log.result.clone(),
            question: log.ask.as_ref().and_then(|a| a.question.clone()),
        }))
    }
}

/// A parsed file, reused until its time or size changes.
struct Cached<T> {
    mtime: f64,
    size: u64,
    value: Arc<T>,
}

type Cache<T> = HashMap<PathBuf, Cached<T>>;

/// The parsed file and its time of change. None if it cannot be read.
fn cached<T>(
    cache: &mut Cache<T>,
    file: &Path,
    parse: impl FnOnce(&Path) -> io::Result<T>,
) -> Option<(Arc<T>, f64)> {
    let info = fs::metadata(file).ok()?;
    let (mtime, size) = (js::ms(info.modified().ok()?), info.len());
    if let Some(hit) = cache.get(file)
        && hit.mtime == mtime
        && hit.size == size
    {
        return Some((hit.value.clone(), mtime));
    }
    let value = Arc::new(parse(file).ok()?);
    let entry = Cached {
        mtime,
        size,
        value: value.clone(),
    };
    cache.insert(file.into(), entry);
    Some((value, mtime))
}

/// Fills an empty cache on several threads. A file that fails here is left to `cached`.
fn read_all<T: Send + Sync>(
    files: &HashSet<PathBuf>,
    parse: fn(&Path) -> io::Result<T>,
) -> Cache<T> {
    const THREADS: usize = 8;
    let files: Vec<&PathBuf> = files.iter().collect();
    let next = AtomicUsize::new(0);
    let read = || {
        let mut part = Cache::new();
        while let Some(file) = files.get(next.fetch_add(1, Ordering::Relaxed)) {
            cached(&mut part, file, parse);
        }
        part
    };
    thread::scope(|scope| {
        let threads = 0..THREADS.min(files.len());
        let parts: Vec<_> = threads.map(|_| scope.spawn(read)).collect();
        let parts = parts.into_iter().filter_map(|part| part.join().ok());
        parts.flatten().collect()
    })
}

fn list(dir: &Path) -> Vec<(String, bool)> {
    fs::read_dir(dir).map_or_else(
        |_| Vec::new(),
        |all| {
            all.flatten()
                .map(|f| {
                    let name = f.file_name().to_string_lossy().into_owned();
                    (name, f.file_type().is_ok_and(|t| t.is_dir()))
                })
                .collect()
        },
    )
}

#[derive(Default)]
pub struct Scanner {
    sessions: Cache<SessionLog>,
    agents: Cache<AgentLog>,
    metas: Cache<Meta>,
    /// If set, every other session is left out.
    only: Option<HashSet<String>>,
}

impl Scanner {
    /// For the sessions with these ids.
    pub fn only(ids: HashSet<String>) -> Self {
        Self {
            only: Some(ids),
            ..Self::default()
        }
    }

    /// A sub-agent transcript is not a session.
    fn wants(&self, id: &str) -> bool {
        !id.starts_with("agent-") && self.only.as_ref().is_none_or(|only| only.contains(id))
    }

    /// Reads the logs that the first scan needs, which can be gigabytes. Later scans find few changed files.
    fn read_ahead(&mut self, root: &Path, now: f64, live: &Live) {
        let (mut mains, mut agents) = (HashSet::new(), HashSet::new());
        for (project, _) in list(root) {
            let dir = root.join(project);
            for (name, is_dir) in list(&dir) {
                let path = dir.join(&name);
                if !self.wants(name.strip_suffix(".jsonl").unwrap_or(&name)) {
                    continue;
                }
                if is_dir {
                    let subagents = path.join("subagents");
                    let logs = list(&subagents).into_iter().map(|(name, _)| name);
                    let logs = logs.filter(|n| n.starts_with("agent-") && n.ends_with(".jsonl"));
                    let before = agents.len();
                    agents.extend(logs.map(|name| subagents.join(name)));
                    if agents.len() > before {
                        mains.insert(dir.join(format!("{name}.jsonl")));
                    }
                } else if let Some(id) = name.strip_suffix(".jsonl") {
                    let changed = fs::metadata(&path).and_then(|m| m.modified());
                    let recent = changed.is_ok_and(|at| now - js::ms(at) < RECENT_MS);
                    if recent || live.get(id).is_some_and(|o| o.status == "waiting") {
                        mains.insert(path);
                    }
                }
            }
        }
        self.sessions = read_all(&mains, parse_session);
        self.agents = read_all(&agents, parse_agent);
    }

    pub fn scan(&mut self, root: &Path, now: f64, live: &Live) -> Scan {
        if self.sessions.is_empty() && self.agents.is_empty() {
            self.read_ahead(root, now, live);
        }
        let mut scan = Scan::default();
        // A copied project folder repeats ids. Each copy is read on its own, so its maps stay together.
        let mut copies = BTreeMap::<String, Scan>::new();
        for (project, is_dir) in list(root) {
            if !is_dir {
                continue;
            }
            let dir = root.join(&project);
            let mut seen = HashSet::new();
            for (name, is_dir) in list(&dir) {
                let id = match name.strip_suffix(".jsonl") {
                    _ if is_dir => name.as_str(),
                    Some(id) => id,
                    None => continue,
                };
                if self.wants(id) && seen.insert(id.to_string()) {
                    let mut copy = Scan::default();
                    self.session(&mut copy, &dir, &project, id, now, live.get(id));
                    let Some(found) = copy.sessions.first() else {
                        continue;
                    };
                    if copies
                        .get(id)
                        .is_none_or(|c| c.sessions[0].last_activity < found.last_activity)
                    {
                        copies.insert(id.into(), copy);
                    }
                }
            }
        }
        for copy in copies.into_values() {
            scan.sessions.extend(copy.sessions);
            scan.by_id.extend(copy.by_id);
            scan.by_session.extend(copy.by_session);
            scan.chats.extend(copy.chats);
            scan.refs.extend(copy.refs);
            scan.files.extend(copy.files);
        }
        scan.sessions
            .sort_by(|a, b| b.last_activity.cmp(&a.last_activity));
        scan
    }

    fn session(
        &mut self,
        scan: &mut Scan,
        dir: &Path,
        project: &str,
        session: &str,
        now: f64,
        open: Option<&Open>,
    ) {
        let subagents = dir.join(session).join("subagents");
        let files: Vec<String> = list(&subagents)
            .into_iter()
            .map(|(name, _)| name)
            .filter(|n| {
                n.strip_prefix("agent-")
                    .and_then(|n| n.strip_suffix(".jsonl"))
                    .is_some_and(|id| !id.is_empty())
            })
            .collect();
        let main = dir.join(format!("{session}.jsonl"));
        let main_changed = fs::metadata(&main)
            .and_then(|m| m.modified())
            .map_or(0.0, js::ms);
        let mut changed = main_changed;
        let popup = open.is_some_and(|o| o.status == "waiting");
        // Without sub-agents only recent sessions are listed, so old logs need no parsing.
        if files.is_empty() && !popup && now - changed >= RECENT_MS {
            return;
        }
        let parent = cached(&mut self.sessions, &main, parse_session).map(|(log, _)| log);

        let mut agents = Vec::new();
        let mut refs = HashMap::new();
        for name in files {
            let file = subagents.join(&name);
            let Some((log, mtime)) = cached(&mut self.agents, &file, parse_agent) else {
                continue;
            };
            changed = changed.max(mtime);
            let meta = cached(&mut self.metas, &file.with_extension("meta.json"), |f| {
                Ok(serde_json::from_slice(&fs::read(f)?)?)
            })
            .map_or_else(Meta::default, |(meta, _)| (*meta).clone());
            let id = &name["agent-".len()..name.len() - ".jsonl".len()];
            let status = match &log.ask {
                _ if log.done => "done",
                _ if log.stopped => "stopped",
                Some(ask) if now - ask.at < WAITING_MS => "waiting",
                None if now - mtime < RUNNING_MS => "running",
                _ => "unknown",
            };
            agents.push(Agent {
                id: id.into(),
                description: meta.description.unwrap_or_default(),
                agent_type: meta.agent_type.unwrap_or_default(),
                model: log.model.clone().or(meta.model),
                effort: meta.effort.or_else(|| log.effort.clone()),
                skills: log.skills.clone(),
                tools: log.tools,
                files: log.files.len(),
                started: log.started.clone(),
                ended: log.ended.clone(),
                status,
                waiting_for: match &log.ask {
                    Some(ask) if status == "waiting" => Some(ask.text.clone()),
                    _ => None,
                },
                usage: None,
                context: log.counts.context(),
            });
            refs.insert(id.to_string(), log.refs.clone());
            let detail = Detail {
                id: id.into(),
                parent: parent.clone(),
                call: meta.tool_use_id,
                log,
                file,
            };
            scan.by_id.insert(id.into(), detail.clone());
            scan.by_session.insert((session.into(), id.into()), detail);
        }

        // What Claude Code says now beats the log; "idle" or not listed leaves it to the log.
        let busy = open.is_some_and(|o| o.status == "busy");
        let logged = parent.as_ref().and_then(|p| p.ask.as_ref());
        // A logged popup comes before a question in plain text.
        let asked = logged.or(parent.as_ref().and_then(|p| p.plain_ask.as_ref()));
        let waiting = popup || (!busy && asked.is_some_and(|a| now - a.at < WAITING_MS));
        // Claude Code also says "busy" while only sub-agents run, so the log must show an open turn.
        let main_working = !waiting
            && parent.as_ref().is_some_and(|p| p.turn_open)
            && (busy || now - main_changed < RUNNING_MS);
        // Sessions nobody typed anything into are empty.
        if agents.is_empty() && !waiting && !parent.as_ref().is_some_and(|p| p.real) {
            return;
        }
        let waiting_for = match (logged, asked) {
            _ if !waiting => "",
            (Some(ask), _) => &ask.text,
            _ if popup => open.map_or("", popup_text),
            (None, Some(ask)) => &ask.text,
            (None, None) => "",
        }
        .to_string();
        // A missing time sorts as the word "null", after every date.
        let or_null = |t: &Option<String>| t.clone().unwrap_or_else(|| "null".into());
        agents.sort_by_cached_key(|a| or_null(&a.started));
        // The main chat first, then the sub-agents as they started.
        let mut tally = Tally::default();
        let mut skills = Vec::new();
        let main_usage = parent
            .as_ref()
            .and_then(|p| tally.add(&p.counts, None, &mut skills));
        for a in &mut agents {
            if let Some(detail) = scan.by_session.get(&(session.into(), a.id.clone())) {
                a.usage = tally.add(&detail.log.counts, Some(&a.id), &mut skills);
            }
        }
        let last_ended = || agents.iter().map(|a| &a.ended).max_by_key(|t| or_null(t));
        let own =
            |of: fn(&SessionLog) -> &Option<String>| parent.as_ref().and_then(|p| of(p).clone());
        let cwd = own(|p| &p.cwd).and_then(|cwd| folder(&cwd));
        let own_refs = parent.iter().map(|p| (None, p.refs.clone()));
        let agent_refs = agents
            .iter()
            .map(|a| (Some(a.id.clone()), refs[&a.id].clone()));
        let sources = Sources {
            cwd: cwd.clone(),
            logs: own_refs.chain(agent_refs).collect(),
            skills,
        };
        scan.refs.insert(session.into(), sources);
        let status = if waiting || (!busy && agents.iter().any(|a| a.status == "waiting")) {
            "waiting"
        } else if busy || now - changed < RUNNING_MS {
            "active"
        } else {
            "idle"
        };
        scan.sessions.push(Session {
            id: session.into(),
            project: project.into(),
            resume: resume_command("claude", session, cwd.as_deref()),
            cwd,
            title: parent
                .as_ref()
                .map_or_else(String::new, |p| p.title.clone()),
            parent: own(|p| &p.parent).filter(|p| p != session),
            started: own(|p| &p.started).or_else(|| agents.first().and_then(|a| a.started.clone())),
            ended: own(|p| &p.ended)
                .map(Some)
                .or_else(|| last_ended().cloned()),
            waiting,
            waiting_for,
            plain_question: waiting && !popup && logged.is_none(),
            main_working,
            reading_report: main_working && parent.as_ref().is_some_and(|p| p.reported),
            agents,
            main_usage,
            main_context: parent.as_ref().and_then(|p| p.counts.context()),
            status,
            hidden: false,
            last_activity: js::iso(changed),
            source: None,
            opened: None,
            terminal: None,
        });
        scan.chats.insert(session.into(), parent);
        scan.files.insert(session.into(), main);
    }
}

#[cfg(test)]
pub mod tests;

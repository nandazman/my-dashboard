//! The terminals that this server owns. Each runs claude, codex, opencode or a shell. Clients come and go: a page
//! through `/ws`, and the `dash` program, which starts its own terminal, through `/ws/dash`.

use std::{
    collections::{HashMap, HashSet},
    ffi::OsString,
    fs, io,
    path::PathBuf,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use axum::{
    Router,
    body::Bytes,
    extract::{
        Extension, Query, State,
        ws::{Message, WebSocket, WebSocketUpgrade},
    },
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::{
    sync::{OwnedSemaphorePermit, Semaphore, broadcast::error::RecvError, watch},
    task::JoinSet,
    time::{MissedTickBehavior, interval, sleep, timeout},
};

use crate::{
    Error,
    asks::{self, Asks, Refused},
    auth::{Access, Device, same},
    js, layout, open_session,
    opencode_events::{self, Heard},
    runs::{self, Live},
    session::{Attached, Event, Session, Spec},
    tailscale::Visit,
};

const MAX_RUNNING: usize = 16;
const MAX_CLIENTS: usize = 8; // for each terminal
/// Each holds a connection, of which the server has few.
const MAX_HELD: usize = 32;
/// Long enough to read why it ended.
const KEEP_ENDED_MS: f64 = 10.0 * 60.0 * 1000.0;
const MAX_MESSAGE: usize = 1024 * 1024;
// A client that is slow or gone, or many of them, cannot hold the server up.
const SEND_TIME: Duration = Duration::from_secs(10);
const REQUEST_TIME: Duration = Duration::from_secs(10);
/// A client that has said nothing since the last ping is dropped at the next one.
const PING_EVERY: Duration = Duration::from_secs(15);
/// Nobody can type for so long at most.
const ALONE_TIME: Duration = Duration::from_secs(8);
const FIRST_SIZE: (u16, u16) = (80, 24);
const SAVE_EVERY: Duration = Duration::from_secs(1);
/// When the computer stops, the programs can end just before the server. Those come back too.
const ENDED_BEFORE_MS: f64 = 3000.0;

/// The only programs that can be started.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tool {
    Claude,
    Codex,
    Opencode,
    Shell,
}

impl Tool {
    pub fn parse(name: &str) -> Option<Self> {
        [Self::Claude, Self::Codex, Self::Opencode, Self::Shell]
            .into_iter()
            .find(|tool| tool.name() == name)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Opencode => "opencode",
            Self::Shell => "shell",
        }
    }

    fn command(self) -> io::Result<Vec<String>> {
        // OPEN_SESSION_CMD, a JSON array, replaces the program in tests.
        if let Some(command) = open_session::command_from("OPEN_SESSION_CMD")? {
            return Ok(command);
        }
        Ok(match self {
            Self::Shell if cfg!(windows) => {
                let shell = match skills::program("pwsh.exe") {
                    Ok(_) => "pwsh.exe",
                    Err(_) => "powershell.exe",
                };
                vec![shell.into(), "-NoLogo".into()]
            }
            Self::Shell => vec![std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into())],
            _ => vec![self.name().into()],
        })
    }
}

pub struct Start {
    pub tool: Tool,
    pub args: Vec<String>,
    pub cwd: String,
    /// The environment of the terminal that `dash` runs in.
    pub env: Option<Vec<(String, String)>>,
    pub size: (u16, u16),
    /// The id of the session in the logs, if it is known before the start.
    pub recorded: Option<String>,
    /// The shell of this server in which `dash` was typed.
    pub shell: Option<Arc<Terminal>>,
}

impl Start {
    /// A new session with a first prompt, which a shell does not have.
    pub fn fresh(tool: Tool, prompt: &str, cwd: String) -> Result<Self, Error> {
        let mut recorded = None;
        let args = match tool {
            Tool::Claude => {
                let id = uuid()?;
                recorded = Some(id.clone());
                let [end, prompt] = open_session::args_for(prompt);
                vec!["--session-id".into(), id, end, prompt]
            }
            Tool::Codex => {
                let mut args = Vec::new();
                // Keep the writer lock in this child so its thread can be identified on Linux.
                if cfg!(target_os = "linux") {
                    args.push("--no-daemon".into());
                }
                if !js::trim(prompt).is_empty() {
                    args.extend(["--".into(), prompt.into()]);
                }
                args
            }
            Tool::Opencode => vec![format!("--prompt={prompt}")],
            Tool::Shell => Vec::new(),
        };
        Ok(Self {
            tool,
            args,
            cwd,
            env: None,
            size: FIRST_SIZE,
            recorded,
            shell: None,
        })
    }

    /// Goes on with a session, with the arguments of `runs::resume_command`. None for an id that has none.
    pub fn resume(tool: Tool, id: &str, cwd: String) -> Option<Self> {
        let line = runs::resume_command(tool.name(), id, None)?;
        Some(Self {
            tool,
            args: line.split(' ').skip(1).map(Into::into).collect(),
            cwd,
            env: None,
            size: FIRST_SIZE,
            recorded: Some(id.into()),
            shell: None,
        })
    }

    /// `origin` is that of this server. The one of opencode runs when this returns.
    fn spec(&self, origin: &str) -> Result<Started, Error> {
        let command = self.tool.command()?;
        let path = self.env.iter().flatten();
        let path = path
            .filter(|(name, _)| name.eq_ignore_ascii_case("PATH"))
            .map(|(_, value)| value.as_str())
            .next();
        let program = match path {
            Some(path) => skills::program_on(&command[0], path.as_ref())?,
            None => skills::program(&command[0])?,
        };
        // The terminal would silently start in the home folder.
        if !std::path::Path::new(&self.cwd).is_dir() {
            return Err(format!("{} is not a folder", self.cwd).into());
        }
        let mut args: Vec<OsString> = command[1..].iter().map(Into::into).collect();
        let mut extra = Vec::new();
        let (mut server, mut secret) = (None, None);
        if self.tool == Tool::Claude && asks::hooked(&self.args) {
            let own = crate::new_token()?;
            args.extend(["--settings".into(), asks::settings(origin).into()]);
            extra.push((asks::SECRET_ENV, own.clone()));
            secret = Some(own);
        }
        if self.tool == Tool::Opencode && opencode_events::serves(&self.args) {
            let env = |name: &str| match &self.env {
                Some(env) => env
                    .iter()
                    .find(|(key, _)| key.eq_ignore_ascii_case(name))
                    .map(|(_, value)| value.clone()),
                None => std::env::var(name).ok(),
            };
            let own = opencode_events::Server::new(opencode_events::database(&env))?;
            args.extend(["--server".into(), own.url().into()]);
            extra = own.env();
            server = Some(own);
        }
        args.extend(self.args.iter().map(Into::into));
        let spec = Spec {
            program,
            args,
            cwd: self.cwd.clone(),
            env: self.env.clone(),
            extra,
            cols: self.size.0,
            rows: self.size.1,
        };
        if let Some(server) = &mut server {
            let mut opencode = spec.beside();
            opencode.args(&command[1..]);
            server.run(opencode)?;
        }
        Ok(Started {
            spec,
            server,
            secret,
        })
    }
}

/// What a file keeps of a running terminal, to open it again after a restart of the server.
/// Not its environment, arguments or prompt: they can hold secrets.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Saved {
    pub id: String,
    pub tool: Tool,
    pub cwd: String,
    /// The id in the logs, if there is one yet.
    pub session: Option<String>,
    /// The id of the shell whose pane it has.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shell: Option<String>,
}

struct Started {
    spec: Spec,
    /// Of opencode.
    server: Option<opencode_events::Server>,
    /// Of the hook of claude, see asks.rs.
    secret: Option<String>,
}

/// A random (version 4) UUID.
fn uuid() -> Result<String, Error> {
    let mut raw = [0u8; 16];
    getrandom::fill(&mut raw)?;
    raw[6] = raw[6] & 0x0f | 0x40;
    raw[8] = raw[8] & 0x3f | 0x80;
    let hex = crate::hex(&raw);
    let parts = [
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..],
    ];
    Ok(parts.join("-"))
}

/// Never guess by project or timestamp. A shared daemon can have several threads open.
#[cfg(target_os = "linux")]
fn codex_thread(pid: u32, home: &std::path::Path) -> Option<String> {
    let locks = home.join("thread-writer-locks");
    let mut threads = std::fs::read_dir(format!("/proc/{pid}/fd"))
        .ok()?
        .filter_map(|fd| std::fs::read_link(fd.ok()?.path()).ok())
        .filter(|file| {
            file.parent() == Some(locks.as_path()) && file.extension().is_some_and(|e| e == "lock")
        })
        .filter_map(|file| Some(file.file_stem()?.to_str()?.to_owned()));
    let id = threads.next()?;
    threads.next().is_none().then_some(id)
}

// Codex 0.180 shows prompts in the terminal only. Require the live footer, never copy prompt text.
fn codex_wait(screen: &[String]) -> Option<&'static str> {
    let end = screen.iter().rposition(|line| !line.trim().is_empty())? + 1;
    let lines = &screen[..end];
    let footer = lines[end.saturating_sub(3)..]
        .iter()
        .map(|line| line.trim())
        .collect::<Vec<_>>()
        .join(" ");
    let mut rows = lines.iter().rev().map(|line| line.trim());
    let confirm = "Press enter to confirm or esc to cancel";
    if footer.trim_end_matches(" or o to open thread").ends_with(confirm)
        && rows.clone().any(|line| line.starts_with("› "))
        && rows
            .clone()
            .map(|line| line.trim_start_matches("› "))
            .find(|line| line.starts_with("1. "))
            .is_some_and(|line| line.starts_with("1. Yes, "))
    {
        return Some("Waiting for permission");
    }
    if (footer.contains("to submit answer") || footer.contains("to submit all"))
        && (footer.ends_with("to interrupt")
            || footer.ends_with("to submit answer")
            || footer.ends_with("to submit all"))
        && rows.any(|line| line.starts_with("Question ") && line.contains('/'))
    {
        return Some("Waiting for your answer");
    }
    None
}

pub struct Terminal {
    pub id: String,
    pub tool: Tool,
    cwd: String,
    /// "dash" if it was started there, else "app".
    opened: &'static str,
    started: f64,
    session: Session,
    recorded: Mutex<Option<String>>,
    /// What opencode tells in its events, and where it serves them.
    heard: Mutex<Heard>,
    server: Option<Arc<opencode_events::Server>>,
    /// What claude asks, and the secret with which it tells that.
    pub asks: Asks,
    secret: Option<String>,
    /// Held by who types, so that nobody else does while the server presses keys to stop something.
    keys: tokio::sync::Mutex<()>,
    clients: Arc<Semaphore>,
    /// True while `dash` shows the session in a real terminal. Only that terminal sets the size then:
    /// its window cannot follow a page, so it would draw broken.
    dash: watch::Sender<bool>,
    /// The user closed the session with the button of the page. Never set for any other end.
    closed: AtomicBool,
    /// The shell in which it was typed. Until it ends, it has the pane of that shell, which is not listed.
    shell: Option<Arc<Terminal>>,
}

/// The Esc key. As a single byte, it is lost if a mouse or focus report comes right after it: together they
/// read as another key. claude and opencode take this form too, whether or not they asked for it.
/// ponytail: an editor that they open in the terminal gets it as well, and may not know it.
const ESC: &[u8] = b"\x1b[27u";

impl Terminal {
    fn running(&self) -> bool {
        self.session.state().0.is_none()
    }

    /// The shell in which it was typed, if that still runs.
    fn shell(&self) -> Option<&Arc<Terminal>> {
        self.shell.as_ref().filter(|shell| shell.running())
    }

    /// The shell gets the size too: it has the same pane, and `dash` draws in it.
    fn resize(&self, cols: u16, rows: u16) {
        self.session.resize(cols, rows);
        if let Some(shell) = self.shell() {
            shell.session.resize(cols, rows);
        }
    }

    async fn typed(&self, data: Bytes) {
        // It can answer the prompt, of which claude tells nothing if the answer is "Yes".
        if typed(&data) {
            self.asks.release();
        }
        let esc = matches!(self.tool, Tool::Claude | Tool::Opencode) && *data == *b"\x1b";
        let data = if esc { ESC.into() } else { data };
        self.session.write(data).await;
    }

    pub async fn press(&self, key: &'static [u8]) {
        self.typed(key.into()).await;
    }

    pub fn screen(&self) -> Vec<String> {
        self.session.screen()
    }

    /// Ends the program and all that it started. If `dash` shows it, dash then ends the shell it was typed in.
    /// False if it still runs.
    pub async fn end(&self) -> bool {
        self.closed.store(true, Ordering::Relaxed);
        let ended = self.session.end().await;
        if ended {
            self.end_server().await;
        } else {
            self.closed.store(false, Ordering::Relaxed);
        }
        ended
    }

    /// Ends the server of opencode, after the work in it, so that opencode records that it was interrupted.
    async fn end_server(&self) {
        let Some(server) = &self.server else {
            return;
        };
        let all = |heard: &Heard| heard.busy.iter().cloned().collect();
        let _ = timeout(Duration::from_secs(3), self.interrupt(server, all)).await;
        server.end();
    }

    /// Ends the turns of the sessions that `working` gives, until it gives none. False if that takes too long.
    async fn interrupt(
        &self,
        server: &opencode_events::Server,
        working: impl Fn(&Heard) -> Vec<String>,
    ) -> Result<bool, Error> {
        for _ in 0..30 {
            let sessions = working(&lock(&self.heard));
            if sessions.is_empty() {
                return Ok(true);
            }
            for session in sessions {
                opencode_events::abort(server, &session).await?;
            }
            // The events come a moment after the answer. The end of a sub-agent can make its parent work again.
            sleep(Duration::from_millis(200)).await;
        }
        Ok(false)
    }

    /// The exit code to show. A program that was closed on purpose did not fail.
    fn code(&self, exited: u32) -> u32 {
        if self.closed.load(Ordering::Relaxed) {
            0
        } else {
            exited
        }
    }

    /// Runs `act`, which types, while nobody else can. With `wide`, the lines are long enough for a table
    /// meanwhile. None if the terminal is narrow and `dash` holds its size, or if it takes too long.
    pub async fn alone<T>(&self, wide: bool, act: impl Future<Output = T>) -> Option<T> {
        const NARROW: u16 = 80;
        const WIDE: u16 = 100;
        let _keys = self.keys.lock().await;
        let (cols, rows) = self.session.size();
        let widen = wide && cols < NARROW;
        if widen {
            if *self.dash.borrow() {
                return None;
            }
            self.session.resize(WIDE, rows);
            // claude redraws only once the size has been stable for a moment.
            sleep(Duration::from_millis(700)).await;
        }
        let done = timeout(ALONE_TIME, act).await;
        if widen {
            self.session.resize(cols, rows);
        }
        done.ok()
    }

    pub fn codex_ready(&self) -> bool {
        self.session.codex_composer(None)
    }

    /// True once opencode does not work on this session and its sub-agents any more.
    pub async fn abort(&self, session: &str) -> Result<bool, Error> {
        let server = self.server.as_ref();
        let server = server.ok_or("opencode runs without its server")?;
        self.interrupt(server, |heard| heard.working(session)).await
    }

    /// Answers a prompt by its id. Nothing is sent if it is gone.
    pub async fn answer(&self, id: &str, choice: &Value) -> Result<(), Refused> {
        let Some(server) = &self.server else {
            return self.asks.answer(id, choice);
        };
        let (path, body) = lock(&self.heard).take(id, choice)?;
        let sent = opencode_events::reply(server, &path, body).await;
        sent.map_err(|_| Refused::Gone)
    }

    /// Sends a new message to the program, as if it were typed. Nothing is sent while a prompt waits,
    /// so that the message cannot answer it by accident. A shell has no chat to write to.
    pub async fn message(&self, text: &str) -> Result<(), Error> {
        if self.tool == Tool::Codex && text.trim_start().starts_with('/') {
            return Err("Use the Codex terminal for slash commands.".into());
        }
        if self.tool == Tool::Shell {
            return Err("A shell has no chat to write to.".into());
        }
        if let Some(server) = &self.server {
            if !lock(&self.heard).asking.is_empty() {
                return Err("Nothing sent: answer what it asks first.".into());
            }
            let session = self
                .recorded()
                .ok_or("Nothing is recorded yet, so it cannot be sent.")?;
            return opencode_events::prompt(server, &session, text).await;
        }
        if self.asks.waiting() {
            return Err("Nothing sent: answer what it asks first.".into());
        }
        // As the reply box of the page (public/term.js): one paste, then Enter, so that a line break
        // inside does not send the first half.
        let paste = format!("\x1b[200~{text}\x1b[201~");
        let sent = self
            .alone(false, async {
                if self.tool == Tool::Codex && !self.codex_ready() {
                    return Err(
                        "Nothing sent. Open the Codex terminal and check for a draft or prompt."
                            .into(),
                    );
                }
                self.session.write(paste.into()).await;
                sleep(Duration::from_millis(100)).await;
                if self.tool == Tool::Codex && !self.session.codex_composer(Some(text)) {
                    return Err(
                        "Check the pasted message in the Codex terminal. Enter was not pressed."
                            .into(),
                    );
                }
                self.session.write(Bytes::from_static(b"\r")).await;
                Ok(())
            })
            .await;
        sent.unwrap_or_else(|| Err("It took too long to send.".into()))
    }

    pub fn recorded(&self) -> Option<String> {
        lock(&self.recorded).clone()
    }

    /// Claude Code changes the id on /clear and /resume, so what it says now wins.
    fn follow(&self, live: &Live) {
        let Some(pid) = self.session.child_pid else {
            return;
        };
        let found = live.iter().find(|(_, open)| open.pids.contains(&pid));
        if let Some((id, _)) = found.filter(|_| self.tool == Tool::Claude) {
            *lock(&self.recorded) = Some(id.clone());
        }
    }

    /// The row of a session that the logs do not have.
    fn row(&self, id: String, live: &Live) -> runs::Session {
        let (exited, active) = self.session.state();
        let open = live.get(&id).filter(|_| self.tool == Tool::Claude);
        let waiting = exited.is_none() && open.is_some_and(|o| o.status == "waiting");
        let title = match self.tool {
            Tool::Claude => "Claude session",
            Tool::Codex => "Codex session",
            Tool::Opencode => "opencode session",
            Tool::Shell => "Shell",
        };
        runs::Session {
            id,
            project: js::basename(&self.cwd).into(),
            cwd: Some(self.cwd.clone()),
            resume: self.recorded().and_then(|id| match self.tool {
                Tool::Codex | Tool::Opencode => {
                    runs::resume_command(self.tool.name(), &id, Some(&self.cwd))
                }
                _ => None,
            }),
            title: title.into(),
            parent: None,
            started: Some(js::iso(self.started)),
            ended: None,
            waiting,
            waiting_for: match open {
                Some(open) if waiting => runs::popup_text(open).into(),
                _ => String::new(),
            },
            plain_question: false,
            main_working: false,
            reading_report: false,
            agents: Vec::new(),
            main_usage: None,
            main_context: None,
            status: match exited {
                Some(_) => "idle",
                None if waiting => "waiting",
                // Its events tell when it works, see Terminals::show.
                None if self.server.is_some() && self.recorded().is_some() => "idle",
                None => "active",
            },
            hidden: false,
            last_activity: js::iso(active),
            source: (self.tool != Tool::Claude).then(|| self.tool.name()),
            opened: Some(self.opened),
            terminal: Some(self.shown(exited, true, live)),
        }
    }

    fn shown(&self, exited: Option<u32>, only: bool, live: &Live) -> runs::Terminal {
        let asks = match exited {
            Some(_) => Vec::new(),
            None if self.server.is_some() => lock(&self.heard).asks(),
            None => self.asks.show(live),
        };
        runs::Terminal {
            id: self.id.clone(),
            tool: self.tool.name(),
            exited: exited.map(|code| self.code(code)),
            only,
            dash: *self.dash.borrow(),
            shell: self.shell().map(|shell| shell.id.clone()),
            closed: false,
            asks,
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// Where a program was opened that a session runs in: also in a shell of the app. None if it is not certain.
fn opened(running: &[Arc<Terminal>], pid: u32) -> Option<&'static str> {
    for terminal in running {
        if terminal.session.has(pid)? {
            return Some(terminal.opened);
        }
    }
    Some("outside")
}

pub struct Terminals {
    list: Mutex<Vec<Arc<Terminal>>>,
    /// Held during a start, so that the limit holds.
    starting: tokio::sync::Mutex<()>,
    /// Only the Sessions page gets this. New on every start.
    token: String,
    origin: String,
    access: Arc<Access>,
    /// A place for each prompt that is held.
    pub holding: Semaphore,
    /// Whether a page has shown one of them since the start of the server.
    pub viewed: AtomicBool,
    /// See `Saved`. One for each port, as two servers must not open the same sessions.
    file: PathBuf,
}

impl Terminals {
    pub fn new(token: String, port: u16, access: Arc<Access>) -> Self {
        Self {
            list: Mutex::default(),
            starting: tokio::sync::Mutex::default(),
            token,
            origin: format!("http://127.0.0.1:{port}"),
            access,
            holding: Semaphore::new(MAX_HELD),
            viewed: AtomicBool::new(false),
            file: crate::auth::folder().join(format!("terminals-{port}.json")),
        }
    }

    /// What ran when the last server on this port ended. Empty if there is no file, or not a right one.
    pub fn saved(&self) -> Vec<Saved> {
        let text = fs::read(&self.file).unwrap_or_default();
        serde_json::from_slice(&text).unwrap_or_default()
    }

    /// Keeps the file up to date, as the server can be killed at any moment. Drop this before `close`.
    pub async fn keep_saved(&self) {
        let mut last = self.saved();
        let mut tick = interval(SAVE_EVERY);
        loop {
            tick.tick().await;
            let now = js::now();
            let runs = |t: &Arc<Terminal>| match t.session.state() {
                _ if t.closed.load(Ordering::Relaxed) => false,
                (Some(_), ended) => now - ended < ENDED_BEFORE_MS,
                _ => true,
            };
            let next = self.all().into_iter().filter(runs).map(|t| Saved {
                id: t.id.clone(),
                tool: t.tool,
                cwd: t.cwd.clone(),
                session: t.recorded(),
                shell: t.shell.as_ref().map(|shell| shell.id.clone()),
            });
            let next: Vec<_> = next.collect();
            // If it cannot be written, the next tick tries again.
            if next != last && layout::write(&self.file, &next).is_ok() {
                last = next;
            }
        }
    }

    fn all(&self) -> Vec<Arc<Terminal>> {
        let mut list = lock(&self.list);
        let now = js::now();
        list.retain(|t| match t.session.state() {
            (Some(_), ended) => now - ended < KEEP_ENDED_MS,
            _ => true,
        });
        list.clone()
    }

    pub fn running(&self, id: &str) -> Option<Arc<Terminal>> {
        self.all().into_iter().find(|t| t.id == id && t.running())
    }

    /// The folder in which a listed terminal was started, also if it has ended.
    pub fn folder(&self, id: &str) -> Option<String> {
        let found = self.all().into_iter().find(|t| t.id == id);
        found.map(|t| t.cwd.clone())
    }

    /// The ids of all that are listed, also of those that have ended.
    pub fn ids(&self) -> HashSet<String> {
        self.all().iter().map(|t| t.id.clone()).collect()
    }

    /// The terminal whose claude has this secret.
    pub fn by_secret(&self, secret: &str) -> Option<Arc<Terminal>> {
        let own = |t: &Arc<Terminal>| t.secret.as_ref().is_some_and(|own| same(own, secret));
        self.all().into_iter().find(|t| own(t) && t.running())
    }

    pub fn room(&self) -> Result<(), Error> {
        if self.all().iter().filter(|t| t.running()).count() < MAX_RUNNING {
            return Ok(());
        }
        Err(format!("{MAX_RUNNING} terminals are running. End one first.").into())
    }

    pub async fn start(&self, start: Start) -> Result<Arc<Terminal>, Error> {
        self.start_as(crate::new_token()?[..32].into(), start).await
    }

    /// With the id that it had before a restart, so that it keeps its pane.
    pub async fn start_as(&self, id: String, start: Start) -> Result<Arc<Terminal>, Error> {
        let _one = self.starting.lock().await;
        self.room()?;
        let origin = self.origin.clone();
        let terminal = tokio::task::spawn_blocking(move || {
            let Started {
                spec,
                server,
                secret,
            } = start.spec(&origin)?;
            let outside = start.env.is_some() && start.shell.is_none();
            let opened = if outside { "dash" } else { "app" };
            let terminal = Terminal {
                id,
                tool: start.tool,
                started: js::now(),
                session: Session::spawn(spec)?,
                cwd: start.cwd,
                opened,
                recorded: Mutex::new(start.recorded),
                heard: Mutex::default(),
                server: server.map(Arc::new),
                asks: Asks::default(),
                secret,
                keys: tokio::sync::Mutex::default(),
                clients: Arc::new(Semaphore::new(MAX_CLIENTS)),
                dash: watch::Sender::new(false),
                closed: AtomicBool::new(false),
                shell: start.shell,
            };
            Ok::<_, Error>(Arc::new(terminal))
        })
        .await??;
        lock(&self.list).push(terminal.clone());
        if terminal.server.is_some() {
            let follows = terminal.clone();
            tokio::spawn(async move {
                let terminal = follows;
                while let Some(server) = terminal.server.as_ref().filter(|_| terminal.running()) {
                    let on_session = |id: &str| *lock(&terminal.recorded) = Some(id.into());
                    let _ = opencode_events::follow(server, on_session, &terminal.heard).await;
                    // What was answered meanwhile is not told again.
                    *lock(&terminal.heard) = Heard::default();
                    sleep(Duration::from_secs(1)).await;
                }
            });
            let terminal = terminal.clone();
            tokio::spawn(async move {
                terminal.session.exited().await;
                terminal.end_server().await;
            });
        }
        Ok(terminal)
    }

    /// Marks the sessions that run here, and adds the ones that the logs do not have.
    pub fn show(&self, sessions: &mut Vec<runs::Session>, live: &Live) {
        let mut all = self.all();
        // Of two for one session, the running one, else the later one, is shown.
        all.sort_by_key(|t| (t.running(), t.started as i64));
        let running: Vec<_> = all.iter().filter(|t| t.running()).cloned().collect();
        // The agent has the pane of its shell while it runs, and the shell has it again after that.
        let behind: HashSet<_> = running
            .iter()
            .filter_map(|t| Some(&t.shell()?.id))
            .collect();
        all.retain(|t| !behind.contains(&t.id));
        let left = |t: &Terminal| !t.running() && t.shell().is_some();
        let mut rows: HashMap<String, Arc<Terminal>> = HashMap::new();
        let mut asking = HashMap::new();
        let mut busy = HashSet::new();
        for terminal in all {
            if terminal.running() {
                terminal.follow(live);
                #[cfg(target_os = "linux")]
                if terminal.tool == Tool::Codex
                    && let Some(pid) = terminal.session.child_pid
                    && let Some(home) = crate::codex::home()
                    && let Some(id) = codex_thread(pid, &home)
                    && sessions
                        .iter()
                        .any(|s| s.source == Some("codex") && s.id == id)
                {
                    *lock(&terminal.recorded) = Some(id);
                }
                let heard = lock(&terminal.heard);
                let asked = heard.asking.values();
                asking.extend(asked.map(|a| (a.top.clone(), a.about.clone())));
                busy.extend(heard.busy.iter().cloned());
                // opencode 2 runs sub-agents in the background. The session works as long as they do.
                let own = terminal.recorded();
                busy.extend(own.filter(|id| !heard.working(id).is_empty()));
            }
            let id = terminal.recorded();
            // Ended here, and opened again in another terminal.
            // The list is a few seconds old, so its own process can still be in it.
            let own = terminal.session.child_pid;
            let elsewhere = |id: &String| {
                let open = live.get(id);
                open.is_some_and(|o| o.pids.iter().any(|pid| Some(*pid) != own))
            };
            if !terminal.running() && id.as_ref().is_some_and(elsewhere) {
                continue;
            }
            let id = id.unwrap_or_else(|| format!("terminal-{}", terminal.id));
            rows.insert(id, terminal);
        }
        for (id, terminal) in &rows {
            if terminal.tool == Tool::Codex
                && terminal.running()
                && let Some(reason) = codex_wait(&terminal.screen())
            {
                asking.insert(id.clone(), reason.into());
            }
        }
        for s in sessions.iter_mut() {
            // opencode does not tell which of its sessions are open, so only Claude Code ones are known here.
            if let Some(open) = live.get(&s.id).filter(|_| s.source.is_none()) {
                s.opened = open.pids.iter().find_map(|pid| opened(&running, *pid));
            }
            if let Some(terminal) = rows.remove(&s.id) {
                s.opened = Some(terminal.opened);
                let (exited, at) = terminal.session.state();
                let mut shown = terminal.shown(exited, false, live);
                // The logs look as if it still works for a while. Later news is from another program.
                let closed = exited.is_some() && terminal.closed.load(Ordering::Relaxed);
                shown.closed = closed && s.last_activity <= js::iso(at);
                if shown.closed {
                    s.status = "idle";
                    s.waiting = false;
                    s.waiting_for.clear();
                    s.plain_question = false;
                    s.main_working = false;
                    s.reading_report = false;
                    for agent in s.agents.iter_mut().filter(|a| a.runs()) {
                        agent.status = "stopped";
                        agent.waiting_for = None;
                    }
                }
                s.terminal = Some(shown).filter(|_| !left(&terminal));
            }
        }
        rows.retain(|_, t| !left(t));
        sessions.extend(rows.into_iter().map(|(id, t)| t.row(id, live)));
        // opencode can write nothing for minutes, as during a long command, but its events tell that it works.
        for s in sessions.iter_mut().filter(|s| s.source == Some("opencode")) {
            s.main_working = busy.contains(&s.id) && !s.waiting;
            for agent in s.agents.iter_mut().filter(|a| busy.contains(&a.id)) {
                agent.status = "running";
            }
            if s.main_working {
                s.status = "active";
            }
        }
        // opencode records nothing of a permission prompt, so only the events tell of it.
        for s in sessions.iter_mut() {
            let Some(about) = asking.remove(&s.id) else {
                continue;
            };
            s.status = "waiting";
            s.waiting = true;
            s.main_working = false;
            s.waiting_for = about;
            s.plain_question = false;
        }
    }

    pub async fn close(&self) {
        let mut closing = JoinSet::new();
        for terminal in self.all() {
            closing.spawn(async move {
                terminal.session.close().await;
                terminal.end_server().await;
            });
        }
        closing.join_all().await;
    }
}

pub fn router(terminals: Arc<Terminals>) -> Router {
    Router::new()
        .route("/ws", get(page_socket))
        .route("/ws/dash", get(dash_socket))
        .with_state(terminals)
}

fn text<'a>(headers: &'a HeaderMap, name: &str) -> &'a str {
    let value = headers.get(name).and_then(|v| v.to_str().ok());
    value.unwrap_or("")
}

/// The token comes as a second WebSocket protocol, because an address can end up in a log or a history.
async fn page_socket(
    State(app): State<Arc<Terminals>>,
    Query(query): Query<HashMap<String, String>>,
    device: Option<Extension<Device>>,
    visit: Option<Extension<Visit>>,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Response {
    if text(&headers, header::ORIGIN.as_str()) != crate::web::own_origin(&headers) {
        return (StatusCode::FORBIDDEN, "bad origin").into_response();
    }
    let protocols = text(&headers, header::SEC_WEBSOCKET_PROTOCOL.as_str());
    if !protocols.split(',').any(|p| same(p.trim(), &app.token)) {
        return (StatusCode::UNAUTHORIZED, "bad token").into_response();
    }
    let wanted = query.get("terminal").map_or("", String::as_str);
    let Some(terminal) = app.all().into_iter().find(|t| t.id == wanted) else {
        return (StatusCode::NOT_FOUND, "no such terminal").into_response();
    };
    let Ok(place) = terminal.clients.clone().try_acquire_owned() else {
        return (StatusCode::SERVICE_UNAVAILABLE, "too many clients").into_response();
    };
    app.viewed.store(true, Ordering::Relaxed);
    upgrade
        .max_message_size(MAX_MESSAGE)
        .protocols(["terminal"])
        .on_upgrade(move |socket| async move {
            let _open = visit.map(|Extension(visit)| visit.terminal());
            let served = serve_client(terminal, socket, place, None, false);
            match device {
                None => served.await,
                Some(device) => tokio::select! {
                    () = served => {}
                    () = app.access.ended(&device) => {}
                },
            }
        })
}

/// The first message of `dash`.
#[derive(Deserialize)]
struct Request {
    tool: String,
    args: Vec<String>,
    cwd: String,
    env: Vec<(String, String)>,
    cols: u16,
    rows: u16,
    /// The processes in the console of `dash`. Empty from an older one.
    #[serde(default)]
    console: Vec<u32>,
}

/// web::guard has checked the code: it is signed with the login secret and works once. Unlike a page,
/// this client may give arguments and a folder: whoever can read the secret can start programs anyway.
async fn dash_socket(
    State(app): State<Arc<Terminals>>,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Response {
    let proof = app.access.dash_proof(text(&headers, crate::DASH_CODE));
    let upgraded = upgrade
        .max_message_size(MAX_MESSAGE)
        .on_upgrade(move |mut socket| async move {
            let Ok(Some(Ok(Message::Text(first)))) = timeout(REQUEST_TIME, socket.recv()).await
            else {
                return;
            };
            match start_for_dash(&app, &first).await {
                Ok((terminal, place)) => {
                    let size = terminal.session.size();
                    if let Some(shell) = &terminal.shell {
                        shell.session.tell_agent();
                    }
                    terminal.dash.send_replace(terminal.shell.is_none());
                    serve_client(terminal.clone(), socket, place, Some(size), true).await;
                    terminal.dash.send_replace(false);
                }
                Err(e) => {
                    let _ = send(&mut socket, Message::Text(format!("error {e}").into())).await;
                }
            }
        });
    ([(crate::DASH_PROOF, proof)], upgraded).into_response()
}

async fn start_for_dash(
    app: &Terminals,
    first: &str,
) -> Result<(Arc<Terminal>, OwnedSemaphorePermit), Error> {
    let request: Request = serde_json::from_str(first)?;
    let tool = Tool::parse(&request.tool).filter(|t| *t != Tool::Shell);
    let tool = tool.ok_or("only claude, codex and opencode can be started")?;
    let size = |n: u16, first: u16| if sane(n) { n } else { first };
    let recorded = match request.args.as_slice() {
        [action, id, ..]
            if tool == Tool::Codex && action == "resume" && crate::codex::valid_id(id) =>
        {
            Some(id.clone())
        }
        _ => None,
    };
    // By its console, not by a variable: a window that was opened from the shell would have that too.
    let shell = app.all().into_iter().find(|t| {
        let pid = t.session.child_pid;
        t.tool == Tool::Shell
            && t.running()
            && pid.is_some_and(|pid| request.console.contains(&pid))
    });
    let start = Start {
        tool,
        args: request.args,
        cwd: request.cwd,
        env: Some(request.env),
        size: (
            size(request.cols, FIRST_SIZE.0),
            size(request.rows, FIRST_SIZE.1),
        ),
        recorded,
        shell,
    };
    let terminal = app.start(start).await?;
    let place = terminal.clients.clone().try_acquire_owned()?;
    Ok((terminal, place))
}

/// False if the client is gone or takes nothing any more.
async fn send(socket: &mut WebSocket, message: Message) -> bool {
    matches!(timeout(SEND_TIME, socket.send(message)).await, Ok(Ok(())))
}

/// Server to client: first the replay, as pairs of text "replay COLS ROWS" and a binary message, then
/// text "live COLS ROWS" with the size now; later binary messages are live output, and text "size COLS ROWS"
/// comes before output for another size. Text "exit CODE" means the child ended. A page also gets text
/// "dash 1" while `dash` shows the session in a terminal, and "dash 0" when that ends, and "agent" when one was
/// started from this shell. `dash` gets text "closed" before "exit" if the user closed the session in the page,
/// but not in a shell of this server, which takes its pane back.
/// Client to server: binary is terminal input; text "resize COLS ROWS" is the size of the client.
/// `own` is that size, if it is already known.
///
/// The terminal has one size, so it takes that of the client that typed or changed size last. While
/// `dash` is there, that is always the size of `dash`. Not in a shell of this server: a page shows both.
async fn serve_client(
    terminal: Arc<Terminal>,
    mut socket: WebSocket,
    _place: OwnedSemaphorePermit,
    mut own: Option<(u16, u16)>,
    is_dash: bool,
) {
    let session = &terminal.session;
    let mut dash = terminal.dash.subscribe();
    let held = || !is_dash && *terminal.dash.borrow();
    let follows = is_dash && terminal.shell.is_some();
    own = own.filter(|_| !follows);
    let Attached {
        replay,
        mut truncated,
        size: (cols, rows),
        exited,
        mut events,
    } = session.attach();
    let line = |text: String| Message::Text(text.into());
    for (cols, rows, data) in replay {
        let size = line(format!("replay {cols} {rows}"));
        if !send(&mut socket, size).await || !send(&mut socket, Message::Binary(data)).await {
            return;
        }
    }
    if !is_dash && *dash.borrow_and_update() && !send(&mut socket, line("dash 1".into())).await {
        return;
    }
    if !send(&mut socket, line(format!("live {cols} {rows}"))).await {
        return;
    }
    if let Some(code) = exited
        && !send(&mut socket, line(format!("exit {}", terminal.code(code)))).await
    {
        return;
    }
    let mut ping = interval(PING_EVERY);
    ping.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut heard = true;
    loop {
        tokio::select! {
            event = events.recv() => {
                if is_dash
                    && matches!(event, Ok(Event::Exit(_)))
                    && !follows
                    && terminal.closed.load(Ordering::Relaxed)
                    && !send(&mut socket, line("closed".into())).await
                {
                    return;
                }
                let message = match event {
                    Ok(Event::Output(data)) => Message::Binary(data),
                    Ok(Event::Size(cols, rows)) => line(format!("size {cols} {rows}")),
                    Ok(Event::Exit(code)) => line(format!("exit {}", terminal.code(code))),
                    Ok(Event::Agent) => line("agent".into()),
                    // The client fell behind. Drop it; it reconnects and gets a replay.
                    Err(RecvError::Lagged(_) | RecvError::Closed) => return,
                };
                if !send(&mut socket, message).await {
                    return;
                }
            }
            Ok(()) = dash.changed(), if !is_dash => {
                let on = u8::from(*dash.borrow_and_update());
                if !send(&mut socket, line(format!("dash {on}"))).await {
                    return;
                }
            }
            _ = ping.tick() => {
                if !std::mem::take(&mut heard) || !send(&mut socket, Message::Ping(Default::default())).await {
                    return;
                }
            }
            message = socket.recv() => {
                heard = true;
                match message {
                    Some(Ok(Message::Binary(data))) => {
                        let _keys = terminal.keys.lock().await;
                        if let Some((cols, rows)) = own.filter(|own| !held() && *own != session.size() && typed(&data)) {
                            terminal.resize(cols, rows);
                        }
                        if timeout(SEND_TIME, terminal.typed(data)).await.is_err() {
                            return;
                        }
                    }
                    Some(Ok(Message::Text(text))) => {
                        if let Some((cols, rows)) = parse_resize(&text).filter(|_| !follows) {
                            let _keys = terminal.keys.lock().await;
                            own = Some((cols, rows));
                            if held() {
                                continue;
                            }
                            terminal.resize(cols, rows);
                            if std::mem::take(&mut truncated) {
                                let terminal = terminal.clone();
                                tokio::spawn(async move { terminal.session.redraw().await });
                            }
                        }
                    }
                    Some(Ok(Message::Close(_)) | Err(_)) | None => return,
                    Some(Ok(_)) => {}
                }
            }
        }
    }
}

/// False for what a terminal sends by itself: that it got or lost the focus, where the mouse is, and
/// answers to questions of the program. Otherwise a window that nobody uses would take the size back.
fn typed(data: &[u8]) -> bool {
    let Some(rest) = data.strip_prefix(b"\x1b") else {
        return true;
    };
    match rest {
        [b'[', b'I' | b'O' | b'<' | b'?' | b'>', ..] => false,
        [b'[', .., b'R' | b'n' | b'c' | b't'] => false,
        [b'P' | b']', _, ..] => false,
        _ => true,
    }
}

fn sane(n: u16) -> bool {
    (2..=1000).contains(&n)
}

fn parse_resize(text: &str) -> Option<(u16, u16)> {
    let (cols, rows) = text.strip_prefix("resize ")?.split_once(' ')?;
    let valid = |s: &str| s.parse::<u16>().ok().filter(|n| sane(*n));
    Some((valid(cols)?, valid(rows)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codex_wait_requires_a_live_prompt() {
        let wait = |text: &str| codex_wait(&text.lines().map(String::from).collect::<Vec<_>>());
        let approval = "  1. Yes, proceed (y)\n› 2. No, and tell Codex what to do differently (esc)\n  Press enter to confirm or esc to\n  cancel\n\n";
        assert_eq!(wait(approval), Some("Waiting for permission"));
        assert_eq!(wait(&format!("{approval}› Ask Codex\n? for shortcuts")), None);
        let menu = "› 1. Model\nPress enter to confirm or esc to cancel";
        assert_eq!(wait(&format!("{approval}{menu}")), None);
        let question = "Question 1/2 (2 unanswered)\nWhich one?\n› 1. First\ntab to add notes | enter to submit answer\n←/→ to navigate questions | esc to interrupt";
        assert_eq!(wait(question), Some("Waiting for your answer"));
        assert_eq!(wait(&format!("{question}\nWorking (esc to interrupt)")), None);
        let last = "Question 2/2 (1 unanswered)\n› Notes\nenter to submit all | esc to interrupt";
        assert_eq!(wait(last), Some("Waiting for your answer"));
        assert_eq!(wait("Can you confirm?\n› Ask Codex"), None);
        assert_eq!(wait(""), None);
    }

    #[test]
    fn tells_typing_from_what_a_terminal_sends_by_itself() {
        for keys in [
            "a",
            "\r",
            "\x1b",
            "\x1b[A",
            "\x1bOP",
            "\x1b[1;5C",
            "\x1b[200~x\x1b[201~",
            "\x1b[65;30;97;1;0;1_",
        ] {
            assert!(typed(keys.as_bytes()), "{keys:?}");
        }
        for own in [
            "\x1b[I",
            "\x1b[O",
            "\x1b[<35;1;1M",
            "\x1b[?1;2c",
            "\x1b[5;1R",
            "\x1b]11;rgb:0/0/0\x07",
            "\x1bP>|x\x1b\\",
        ] {
            assert!(!typed(own.as_bytes()), "{own:?}");
        }
    }

    #[test]
    fn codex_treats_the_prompt_as_data_and_resumes_by_id() {
        let tool = Tool::parse("codex").unwrap();
        for prompt in ["", "  "] {
            let start = Start::fresh(tool, prompt, "/".into()).unwrap();
            if cfg!(target_os = "linux") {
                assert_eq!(start.args, ["--no-daemon"]);
            } else {
                assert!(start.args.is_empty());
            }
        }
        for prompt in ["--help", "exec", "resume abc", "a\nb"] {
            let start = Start::fresh(tool, prompt, "/".into()).unwrap();
            assert_eq!(&start.args[start.args.len() - 2..], ["--", prompt]);
            assert_eq!(start.recorded, None);
        }
        let id = uuid().unwrap();
        let resumed = Start::resume(tool, &id, "/".into()).unwrap();
        assert_eq!(resumed.args, ["resume", id.as_str()]);
        assert_eq!(resumed.recorded, Some(id));
        assert!(Start::resume(tool, "--last", "/".into()).is_none());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn codex_thread_requires_one_writer_lock() {
        let pid = std::process::id();
        let home = std::env::temp_dir().join(uuid().unwrap());
        let locks = home.join("thread-writer-locks");
        std::fs::create_dir_all(&locks).unwrap();
        assert_eq!(codex_thread(pid, &home), None);
        let one = std::fs::File::create(locks.join("one.lock")).unwrap();
        assert_eq!(codex_thread(pid, &home).as_deref(), Some("one"));
        let two = std::fs::File::create(locks.join("two.lock")).unwrap();
        assert_eq!(codex_thread(pid, &home), None);
        drop((one, two));
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn makes_a_version_4_uuid() {
        let id = uuid().unwrap();
        assert_eq!((id.len(), &id[14..15]), (36, "4"));
        assert!("89ab".contains(&id[19..20]) && id != uuid().unwrap());
    }
}

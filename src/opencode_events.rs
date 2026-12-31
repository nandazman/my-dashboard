//! opencode 2 is a server and a terminal interface that connects to it. Each terminal here gets a server of its
//! own, with a password of its own, that ends with the terminal. Its events tell which session the terminal
//! shows, and what it asks: permissions and questions.

use std::{
    collections::{HashMap, HashSet},
    net::{SocketAddr, TcpListener},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::Mutex,
    thread::sleep,
    time::{Duration, Instant},
};

use axum::{
    body::Body,
    http::{Method, Request, header},
};
use http_body_util::BodyExt;
use hyper::body::Incoming;
use hyper_util::rt::TokioIo;
use rusqlite::{Connection, OpenFlags};
use serde_json::{Value, json};
use tokio::net::TcpStream;

use crate::{
    Error,
    asks::{Answer, Prompt, Refused},
    js, runs,
};

const MAX_LINE: usize = 8 * 1024 * 1024;
const USER: &str = "opencode";
/// It takes about a second.
const START_TIME: Duration = Duration::from_secs(30);

pub struct Server {
    port: u16,
    password: String,
    /// See `keep`.
    database: Option<PathBuf>,
    process: Option<Process>,
}

struct Process {
    child: Mutex<Child>,
    /// With what its sessions started.
    #[cfg(windows)]
    group: Option<crate::job::Group>,
}

impl Server {
    pub fn new(database: Option<PathBuf>) -> Result<Self, Error> {
        // Free now. If another program takes it first, opencode does not start.
        let port = TcpListener::bind(("127.0.0.1", 0))?.local_addr()?.port();
        let password = crate::new_token()?;
        Ok(Self {
            port,
            password,
            database,
            process: None,
        })
    }

    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    /// For the server and for the terminal interface.
    pub fn env(&self) -> Vec<(&'static str, String)> {
        vec![("OPENCODE_PASSWORD", self.password.clone())]
    }

    /// Starts the server and waits until it listens, because the terminal interface does not wait for it.
    /// `opencode` has its program, folder and environment.
    pub fn run(&mut self, mut opencode: Command) -> Result<(), Error> {
        let port = self.port.to_string();
        opencode
            .args(["serve", "--hostname", "127.0.0.1", "--port", &port])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const NO_WINDOW: u32 = 0x0800_0000;
            opencode.creation_flags(NO_WINDOW);
        }
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            opencode.process_group(0);
        }
        let child = opencode.spawn()?;
        #[cfg(windows)]
        let group = {
            use std::os::windows::io::AsRawHandle;
            crate::job::Group::of(child.as_raw_handle()).ok()
        };
        let process = self.process.insert(Process {
            child: Mutex::new(child),
            #[cfg(windows)]
            group,
        });
        let address = SocketAddr::from(([127, 0, 0, 1], self.port));
        let end = Instant::now() + START_TIME;
        while Instant::now() < end {
            let step = Duration::from_millis(100);
            if std::net::TcpStream::connect_timeout(&address, step).is_ok() {
                return Ok(());
            }
            let child = process.child.get_mut().unwrap_or_else(|e| e.into_inner());
            if let Some(status) = child.try_wait()? {
                return Err(format!("its server ended ({status}). Try: opencode serve").into());
            }
            sleep(step);
        }
        Err("its server does not answer. Try: opencode serve".into())
    }

    /// Ends the server with what its sessions started. See Terminal::end_server.
    pub fn end(&self) {
        let Some(process) = &self.process else {
            return;
        };
        #[cfg(windows)]
        if let Some(group) = &process.group {
            group.end();
        }
        let mut child = process.child.lock().unwrap_or_else(|e| e.into_inner());
        #[cfg(unix)]
        if let Ok(None) = child.try_wait() {
            // SAFETY: our unreaped child leads its own group. The lock prevents a concurrent wait.
            unsafe { libc::killpg(child.id() as libc::pid_t, libc::SIGKILL) };
        }
        let _ = child.kill();
        let _ = child.wait();
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.end();
    }
}

/// Whether these arguments start the terminal interface, on a server that the user did not choose.
/// The first one can also be a command, such as "run", or a folder.
pub fn serves(args: &[String]) -> bool {
    let other = |a: &String| {
        let name = a.split_once('=').map_or(a.as_str(), |(name, _)| name);
        matches!(
            name,
            "--server" | "--standalone" | "--help" | "-h" | "--version" | "-v"
        )
    };
    let first = args.first();
    !args.iter().any(other)
        && first.is_none_or(|a| a.starts_with('-') || a.contains(['/', '\\', '.']))
}

/// The database of an opencode with this environment. None if it keeps nothing.
pub fn database(env: &dyn Fn(&str) -> Option<String>) -> Option<PathBuf> {
    let set = |name: &str| env(name).filter(|value| !value.is_empty());
    let home = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    let data = set("XDG_DATA_HOME").map(PathBuf::from);
    let data = data.or_else(|| Some(PathBuf::from(set(home)?).join(".local/share")))?;
    let name = set("OPENCODE_DB").unwrap_or_else(|| "opencode.db".into());
    (name != ":memory:").then(|| data.join("opencode").join(name))
}

/// The session whose turn or background job this event shows to have started.
fn started(event: &Value) -> Option<&str> {
    let of = &event["data"];
    match event["type"].as_str()? {
        "session.execution.started" => of["sessionID"].as_str(),
        "experimental.job.updated" if of["info"]["status"] == "running" => {
            of["info"]["sessionID"].as_str()
        }
        _ => None,
    }
}

/// Keeps the work of a session in this server only. opencode marks a session in its database while it works,
/// and also its background jobs, such as sub-agents. The background server that a plain `opencode` starts
/// takes that for work that was cut off and does it again, also while it still runs here. opencode has no
/// setting against it. It only reads these marks at such a start, and removes them itself when the work ends.
/// ponytail: a message that waits for the end of a turn has a mark that its own server needs, so it stays.
fn keep(database: &Path, session: &str) -> rusqlite::Result<()> {
    // Never makes a new file.
    let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let db = Connection::open_with_flags(database, flags)?;
    db.busy_timeout(Duration::from_secs(5))?;
    db.execute(
        "UPDATE session_v2 SET time_suspended = NULL WHERE id = ?1 AND time_suspended IS NOT NULL",
        [session],
    )?;
    db.execute(
        "DELETE FROM job WHERE status = 'running' AND ?1 IN (session_id, child_session_id)",
        [session],
    )?;
    Ok(())
}

/// An unanswered prompt.
pub struct Asked {
    /// The session that asks, and the one that the user sees, which differ for a sub-agent.
    session: String,
    pub top: String,
    /// What the user is asked for, in a few words.
    pub about: String,
    /// Where the answer goes.
    path: String,
    /// The fields of a question: the key, and whether it takes several answers.
    fields: Vec<(String, bool)>,
    /// With an id of our own that works once. None if it was used, or if choices cannot answer the prompt.
    prompt: Option<(String, Prompt)>,
}

/// The unanswered prompts, by request.
pub type Asking = HashMap<String, Asked>;

/// What the events told.
#[derive(Default)]
pub struct Heard {
    pub asking: Asking,
    /// The sessions, also those of sub-agents, that work now.
    pub busy: HashSet<String>,
    top: Top,
}

impl Heard {
    fn status(&mut self, event: &Value) {
        let Some(session) = event["data"]["sessionID"].as_str() else {
            return;
        };
        let kind = event["type"].as_str().unwrap_or("");
        if kind == "session.execution.started" {
            self.busy.insert(session.into());
        } else if ENDS.contains(&kind) {
            self.busy.remove(session);
        }
    }

    /// Those that work, of a session and its sub-agents. The deepest come first, and the session last:
    /// a sub-agent that ends makes the session that started it work again.
    pub fn working(&self, session: &str) -> Vec<String> {
        let depth = |id: &String| {
            let mut at = id.as_str();
            // A bounded walk, in case two sessions name each other.
            for steps in 0..8 {
                if at == session {
                    return Some(steps);
                }
                at = self.top.parents.get(at)?;
            }
            None
        };
        let of = self.busy.iter().filter_map(|id| Some((depth(id)?, id)));
        let mut of: Vec<_> = of.collect();
        of.sort_by(|a, b| b.cmp(a));
        of.into_iter().map(|(_, id)| id.clone()).collect()
    }

    /// The prompts that can be answered, as the app gets them.
    pub fn asks(&self) -> Vec<Value> {
        let open = self.asking.values().filter_map(|a| a.prompt.as_ref());
        open.map(|(id, prompt)| prompt.show(id)).collect()
    }

    /// Where the answer to a prompt goes, and the answer. Works once.
    pub fn take(&mut self, id: &str, choice: &Value) -> Result<(String, Value), Refused> {
        let mut asked = self.asking.values_mut();
        let asked = asked.find(|a| a.prompt.as_ref().is_some_and(|(own, _)| own == id));
        let asked = asked.ok_or(Refused::Gone)?;
        let (_, prompt) = asked.prompt.as_ref().ok_or(Refused::Gone)?;
        // Never "always".
        let body = match prompt.answer(choice).ok_or(Refused::Choice)? {
            Answer::Once => json!({ "decision": "once" }),
            Answer::Deny => json!({ "decision": "reject" }),
            Answer::Picked(answers) => {
                let fields = asked.fields.iter().zip(answers);
                let given = fields.map(|((key, many), picked)| {
                    let value = if *many {
                        json!(picked)
                    } else {
                        json!(picked[0])
                    };
                    (key.clone(), value)
                });
                json!({ "answer": Value::Object(given.collect()) })
            }
        };
        asked.prompt = None;
        Ok((asked.path.clone(), body))
    }
}

/// The answer to one request. The connection ends with its body.
async fn ask(
    server: &Server,
    method: Method,
    path: &str,
    body: Option<Value>,
) -> Result<Incoming, Error> {
    let stream = TcpStream::connect(("127.0.0.1", server.port)).await?;
    let (mut sender, connection) =
        hyper::client::conn::http1::handshake(TokioIo::new(stream)).await?;
    let connection = tokio::spawn(connection);
    let login = base64(format!("{USER}:{}", server.password).as_bytes());
    let request = Request::builder()
        .method(method)
        .uri(path)
        .header(header::HOST, format!("127.0.0.1:{}", server.port))
        .header(header::AUTHORIZATION, format!("Basic {login}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(body.map_or_else(Body::empty, |b| b.to_string().into()))?;
    let response = sender.send_request(request).await?;
    if !response.status().is_success() {
        connection.abort();
        return Err(response.status().to_string().into());
    }
    Ok(response.into_body())
}

/// Ends the running turn of a session, not those of its sub-agents. The id must be one that opencode gave.
pub async fn abort(server: &Server, session: &str) -> Result<(), Error> {
    let path = format!("/api/session/{session}/interrupt");
    let body = ask(server, Method::POST, &path, None).await?;
    body.collect().await?;
    Ok(())
}

/// Sends what `Heard::take` gave. An error if opencode does not wait for it any more.
pub async fn reply(server: &Server, path: &str, body: Value) -> Result<(), Error> {
    let body = ask(server, Method::POST, path, Some(body)).await?;
    body.collect().await?;
    Ok(())
}

/// Sends a new prompt to a session that is working, to steer it. The id must be one that opencode gave.
pub async fn prompt(server: &Server, session: &str, text: &str) -> Result<(), Error> {
    let path = format!("/api/session/{session}/prompt");
    let body = json!({ "text": text, "delivery": "steer" });
    let body = ask(server, Method::POST, &path, Some(body)).await?;
    body.collect().await?;
    Ok(())
}

/// Calls `on_session` with the id of the session that is used and keeps `heard` up to date, until
/// the connection ends.
pub async fn follow(
    server: &Server,
    on_session: impl Fn(&str),
    heard: &Mutex<Heard>,
) -> Result<(), Error> {
    let mut body = ask(server, Method::GET, "/api/event", None).await?;
    let mut line = Vec::new();
    while let Some(frame) = body.frame().await {
        let Ok(data) = frame?.into_data() else {
            continue;
        };
        for part in data.split_inclusive(|b| *b == b'\n') {
            line.extend_from_slice(part);
            if line.len() > MAX_LINE {
                return Err("an event is too long".into());
            }
            if part.ends_with(b"\n") {
                if let Some(json) = line.strip_prefix(b"data:")
                    && let Ok(event) = serde_json::from_slice(json)
                {
                    if let Some((file, id)) = server.database.clone().zip(started(&event)) {
                        let id = id.to_string();
                        // If it fails, for example with other tables in a later version, opencode still works.
                        tokio::task::spawn_blocking(move || keep(&file, &id));
                    }
                    let mut heard = heard.lock().unwrap_or_else(|e| e.into_inner());
                    let Heard { asking, top, .. } = &mut *heard;
                    if let Some(id) = top.used(&event) {
                        on_session(&id);
                    }
                    top.prompts(&event, asking);
                    heard.status(&event);
                }
                line.clear();
            }
        }
    }
    Ok(())
}

/// The ways in which a turn ends.
const ENDS: [&str; 4] = [
    "session.execution.succeeded",
    "session.execution.failed",
    "session.execution.interrupted",
    "session.deleted",
];

/// Tells the sessions of sub-agents from the ones that the user sees.
#[derive(Default)]
struct Top {
    subs: HashSet<String>,
    parents: HashMap<String, String>,
}

impl Top {
    /// The session that this event shows to be the one in the terminal: created, or written to by the user.
    fn used(&mut self, event: &Value) -> Option<String> {
        let of = &event["data"];
        let id = of["sessionID"].as_str()?;
        match event["type"].as_str()? {
            "session.created" => {
                if let Some(parent) = of["parentID"].as_str() {
                    self.subs.insert(id.into());
                    self.parents.insert(id.into(), parent.into());
                }
            }
            // Its parentID is the session that it was copied from.
            "session.forked" | "session.shell.started" => {}
            // A sub-agent also gets its brief this way.
            "session.inbox.enqueued" if of["item"]["type"] == "user" => {}
            _ => return None,
        }
        (!self.subs.contains(id)).then(|| id.into())
    }

    fn prompts(&self, event: &Value, asking: &mut Asking) {
        let of = &event["data"];
        let kind = event["type"].as_str().unwrap_or("");
        match kind {
            "permission.asked" | "form.created" => {
                let permission = kind == "permission.asked";
                let of = if permission { of } else { &of["form"] };
                let (Some(request), Some(session)) = (of["id"].as_str(), of["sessionID"].as_str())
                else {
                    return;
                };
                let mut top = session;
                // A bounded walk, in case two sessions name each other.
                for _ in 0..8 {
                    top = self.parents.get(top).map_or(top, String::as_str);
                }
                let name = if permission { "permission" } else { "form" };
                let (about, prompt, fields) = if permission {
                    (runs::PERMISSION.into(), Some(may(of)), Vec::new())
                } else {
                    let first = of["fields"][0]["description"].as_str();
                    let about = first.or(of["title"].as_str()).unwrap_or("Question for you");
                    let (prompt, fields) = question(of).unzip();
                    let about = js::cut(&js::one_line(about), 120);
                    (about, prompt, fields.unwrap_or_default())
                };
                let asked = Asked {
                    session: session.into(),
                    top: top.into(),
                    about,
                    path: format!("/api/session/{session}/{name}/{request}/reply"),
                    fields,
                    prompt: crate::new_token().ok().zip(prompt),
                };
                asking.insert(request.into(), asked);
            }
            "permission.replied" => {
                asking.remove(of["requestID"].as_str().unwrap_or(""));
            }
            "form.replied" | "form.cancelled" => {
                asking.remove(of["id"].as_str().unwrap_or(""));
            }
            // A turn that was stopped leaves no reply.
            _ if ENDS.contains(&kind) => {
                let session = of["sessionID"].as_str();
                asking.retain(|_, a| Some(a.session.as_str()) != session);
            }
            _ => {}
        }
    }
}

/// The form of the question tool. None for another form, such as that of an MCP server, or if choices
/// cannot answer it.
fn question(form: &Value) -> Option<(Prompt, Vec<(String, bool)>)> {
    if form["metadata"]["kind"] != "question" {
        return None;
    }
    let mut questions = Vec::new();
    let mut fields = Vec::new();
    for field in form["fields"].as_array()? {
        let many = match field["type"].as_str()? {
            "string" => false,
            "multiselect" => true,
            _ => return None,
        };
        // The answer is made of values. In this tool they are the labels.
        let options = field["options"].as_array()?;
        if options.iter().any(|o| o["value"] != o["label"]) {
            return None;
        }
        questions.push(json!({ "question": field["description"], "header": field["title"], "options": options, "multiple": many }));
        fields.push((field["key"].as_str()?.into(), many));
    }
    Some((Prompt::questions(&json!(questions), "multiple")?, fields))
}

/// A permission prompt: what is asked for, with the full command or files.
fn may(of: &Value) -> Prompt {
    let (tool, patterns) = (&of["action"], &of["resources"]);
    let metadata = &of["metadata"];
    let main = ["command", "filepath", "url"];
    let main = main.iter().find_map(|name| metadata[*name].as_str());
    let listed = patterns.as_array().into_iter().flatten();
    let listed: Vec<&str> = listed.filter_map(Value::as_str).collect();
    let detail = main.map_or_else(|| listed.join("\n"), Into::into);
    let input = json!({ "patterns": patterns, "metadata": metadata });
    Prompt::permission(tool.as_str().unwrap_or(""), &detail, &input)
}

fn base64(bytes: &[u8]) -> String {
    const SIGNS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let at = |i: usize| u32::from(chunk.get(i).copied().unwrap_or(0));
        let bits = at(0) << 16 | at(1) << 8 | at(2);
        for i in 0..4 {
            let sign = SIGNS[(bits >> (18 - 6 * i) & 63) as usize];
            out.push(if i > chunk.len() { '=' } else { sign as char });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn encodes_the_login() {
        for (plain, coded) in [
            ("", ""),
            ("a", "YQ=="),
            ("ab", "YWI="),
            ("abc", "YWJj"),
            ("opencode:x~", "b3BlbmNvZGU6eH4="),
        ] {
            assert_eq!(base64(plain.as_bytes()), coded);
        }
    }

    #[test]
    fn adds_a_server_only_to_the_terminal_interface() {
        let serves =
            |args: &[&str]| serves(&args.iter().map(|a| a.to_string()).collect::<Vec<_>>());
        assert!(serves(&[]) && serves(&["--continue"]) && serves(&["."]) && serves(&[r"C:\x"]));
        assert!(serves(&["--session", "ses_1"]) && serves(&["--prompt=--server"]));
        assert!(!serves(&["run", "hi"]) && !serves(&["-c", "--server=http://x"]));
        assert!(!serves(&["--standalone"]) && !serves(&["--version"]) && !serves(&["-h"]));
    }

    #[test]
    fn finds_the_database_of_a_terminal() {
        let home = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
        let of = |vars: &[(&str, &str)]| {
            database(&|name| {
                let found = vars.iter().find(|(key, _)| *key == name);
                found.map(|(_, value)| value.to_string())
            })
        };
        let usual = PathBuf::from("h/.local/share/opencode/opencode.db");
        assert_eq!(of(&[(home, "h"), ("XDG_DATA_HOME", "")]).unwrap(), usual);
        let other = of(&[(home, "h"), ("XDG_DATA_HOME", "d"), ("OPENCODE_DB", "x.db")]);
        assert_eq!(other.unwrap(), PathBuf::from("d/opencode/x.db"));
        assert_eq!(of(&[(home, "h"), ("OPENCODE_DB", ":memory:")]), None);
        assert_eq!(of(&[]), None);
    }

    #[test]
    fn removes_only_the_marks_of_a_session_that_works_here() {
        let turn = json!({ "type": "session.execution.started", "data": { "sessionID": "a" } });
        assert_eq!(started(&turn), Some("a"));
        let job = |status: &str| json!({ "type": "experimental.job.updated", "data": { "info": { "sessionID": "a", "status": status } } });
        assert_eq!(started(&job("running")), Some("a"));
        assert_eq!(started(&job("completed")), None);

        let file = std::env::temp_dir().join(format!("keep-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&file);
        assert!(keep(&file, "a").is_err() && !file.exists());
        let db = Connection::open(&file).unwrap();
        db.execute_batch(
            "CREATE TABLE session_v2 (id TEXT, time_suspended INTEGER, doorbell INTEGER);
             CREATE TABLE job (session_id TEXT, child_session_id TEXT, status TEXT);
             INSERT INTO session_v2 VALUES ('a', 1, 1), ('b', 1, 0);
             INSERT INTO job VALUES ('a', 'sub', 'running'), ('a', NULL, 'completed'), ('b', 'c', 'running');",
        )
        .unwrap();
        let left = |sql: &str| {
            let mut found = db.prepare(sql).unwrap();
            let found = found.query_map([], |row| row.get(0)).unwrap();
            found.collect::<Result<Vec<String>, _>>().unwrap().join(" ")
        };
        let marks = "SELECT id || doorbell FROM session_v2 WHERE time_suspended IS NOT NULL";
        let jobs = "SELECT session_id || status FROM job";
        keep(&file, "sub").unwrap();
        assert_eq!(
            (left(marks), left(jobs)),
            ("a1 b0".into(), "acompleted brunning".into())
        );
        keep(&file, "a").unwrap();
        assert_eq!(
            (left(marks), left(jobs)),
            ("b0".into(), "acompleted brunning".into())
        );
        assert_eq!(left("SELECT id || doorbell FROM session_v2"), "a1 b0");
        drop(db);
        std::fs::remove_file(&file).unwrap();
    }

    #[test]
    fn follows_the_session_of_the_user_and_not_of_a_sub_agent() {
        let mut top = Top::default();
        let mut used = |event: Value| top.used(&event);
        let created = |id: &str, parent: Value| json!({ "type": "session.created", "data": { "sessionID": id, "parentID": parent } });
        let sent = |id: &str, kind: &str| json!({ "type": "session.inbox.enqueued", "data": { "sessionID": id, "item": { "type": kind } } });
        assert_eq!(used(created("a", Value::Null)).unwrap(), "a");
        assert_eq!(used(created("sub", json!("a"))), None);
        assert_eq!(used(sent("sub", "user")), None);
        assert_eq!(used(sent("b", "synthetic")), None);
        assert_eq!(used(sent("b", "user")).unwrap(), "b");
        let forked =
            json!({ "type": "session.forked", "data": { "sessionID": "c", "parentID": "b" } });
        assert_eq!(used(forked).unwrap(), "c");
        assert_eq!(used(json!({ "type": "server.connected" })), None);
        assert_eq!(used(json!(1)), None);
    }

    #[test]
    fn knows_which_sessions_work() {
        let mut heard = Heard::default();
        for (id, parent) in [("sub", "a"), ("deep", "sub"), ("other", "b")] {
            heard.top.parents.insert(id.into(), parent.into());
        }
        let hear = |heard: &mut Heard, kind: &str, id: &str| {
            let kind = format!("session.{kind}");
            heard.status(&json!({ "type": kind, "data": { "sessionID": id } }));
            heard.busy.len()
        };
        for (at, id) in ["a", "sub", "deep", "other"].into_iter().enumerate() {
            assert_eq!(hear(&mut heard, "execution.started", id), at + 1);
        }
        assert_eq!(hear(&mut heard, "step.started", "b"), 4);
        assert_eq!(heard.working("a"), ["deep", "sub", "a"]);
        assert_eq!(heard.working("sub"), ["deep", "sub"]);
        assert_eq!(hear(&mut heard, "execution.interrupted", "a"), 3);
        assert_eq!(heard.working("a"), ["deep", "sub"]);
        assert_eq!(hear(&mut heard, "execution.succeeded", "sub"), 2);
        assert_eq!(hear(&mut heard, "execution.failed", "deep"), 1);
        assert_eq!(hear(&mut heard, "deleted", "other"), 0);
        assert!(heard.working("a").is_empty());
    }

    #[test]
    fn keeps_the_unanswered_prompts() {
        let mut top = Top::default();
        top.used(
            &json!({ "type": "session.created", "data": { "sessionID": "sub", "parentID": "a" } }),
        );
        let mut asking = Asking::new();
        let mut hear = |kind: &str, data: Value| {
            top.prompts(&json!({ "type": kind, "data": data }), &mut asking);
            let mut waits: Vec<String> = asking.values().map(|a| a.top.clone()).collect();
            waits.sort();
            waits.join(",")
        };
        let asked = |id: &str, session: &str| json!({ "id": id, "sessionID": session });
        assert_eq!(hear("permission.asked", asked("p1", "sub")), "a");
        assert_eq!(
            hear("form.created", json!({ "form": asked("f1", "b") })),
            "a,b"
        );
        assert_eq!(
            hear("permission.replied", json!({ "requestID": "p1" })),
            "b"
        );
        let ended = "session.execution.interrupted";
        assert_eq!(hear(ended, json!({ "sessionID": "a" })), "b");
        assert_eq!(hear(ended, json!({ "sessionID": "b" })), "");
        hear("form.created", json!({ "form": asked("f2", "a") }));
        assert_eq!(hear("form.cancelled", asked("f2", "a")), "");
    }

    #[test]
    fn answers_a_prompt_once_and_never_for_always() {
        let (top, mut heard) = (Top::default(), Heard::default());
        let hear = |heard: &mut Heard, kind: &str, data: Value| {
            let event = json!({ "type": kind, "data": data });
            top.prompts(&event, &mut heard.asking);
        };
        let id = |heard: &Heard| heard.asks()[0]["id"].as_str().unwrap().to_string();
        let may = json!({ "id": "per_1", "sessionID": "ses_1", "action": "shell", "resources": ["rm x"], "save": ["rm *"] });
        hear(&mut heard, "permission.asked", may);
        let shown = heard.asks().remove(0);
        assert_eq!(
            (&shown["tool"], &shown["detail"]),
            (&json!("shell"), &json!("rm x"))
        );
        assert_eq!(heard.take(&id(&heard), &json!(2)), Err(Refused::Choice));
        assert_eq!(heard.take("per_1", &json!(0)), Err(Refused::Gone));
        let used = id(&heard);
        let sent = heard.take(&used, &json!(0)).unwrap();
        assert_eq!(
            sent,
            (
                "/api/session/ses_1/permission/per_1/reply".into(),
                json!({ "decision": "once" })
            )
        );
        assert_eq!(heard.take(&used, &json!(0)), Err(Refused::Gone));
        // It still waits until opencode says that it was answered.
        assert!(heard.asks().is_empty() && heard.asking.len() == 1);
        hear(
            &mut heard,
            "permission.replied",
            json!({ "sessionID": "ses_1", "requestID": "per_1" }),
        );
        assert!(heard.asking.is_empty());

        let edit = json!({ "id": "per_2", "sessionID": "ses_1", "action": "edit", "resources": ["a.txt", "b.txt"] });
        hear(&mut heard, "permission.asked", edit);
        assert_eq!(heard.asks()[0]["detail"], "a.txt\nb.txt");
        let used = id(&heard);
        let sent = heard.take(&used, &json!(1)).unwrap();
        assert_eq!(sent.1, json!({ "decision": "reject" }));
        heard.asking.clear();

        let option = |label: &str| json!({ "value": label, "label": label, "description": "" });
        let form = json!({ "id": "frm_1", "sessionID": "ses_1", "title": "Questions", "metadata": { "kind": "question" }, "fields": [
            { "key": "q0", "title": "1", "description": "One?", "type": "string", "options": [option("a"), option("b")], "custom": true },
            { "key": "q1", "title": "2", "description": "Many?", "type": "multiselect", "options": [option("c"), option("d")] },
        ] });
        hear(&mut heard, "form.created", json!({ "form": form }));
        assert_eq!(heard.asking["frm_1"].about, "One?");
        assert_eq!(heard.asks()[0]["questions"][0]["header"], "1");
        assert_eq!(heard.asks()[0]["questions"][1]["multiSelect"], true);
        let used = id(&heard);
        assert_eq!(
            heard.take(&used, &json!([[0, 1], [0]])),
            Err(Refused::Choice)
        );
        let sent = heard.take(&used, &json!([[1], [0, 1]])).unwrap();
        let path = "/api/session/ses_1/form/frm_1/reply";
        let answer = json!({ "answer": { "q0": "b", "q1": ["c", "d"] } });
        assert_eq!(sent, (path.into(), answer));
        heard.asking.clear();
        // Answered in the terminal.
        hear(&mut heard, "form.created", json!({ "form": form }));
        let gone = id(&heard);
        let replied = json!({ "sessionID": "ses_1", "id": "frm_1", "answer": {} });
        hear(&mut heard, "form.replied", replied);
        assert_eq!(heard.take(&gone, &json!([[1], [0]])), Err(Refused::Gone));
        // Another form waits, but only the terminal can answer it.
        let mut other = form;
        other["metadata"] = Value::Null;
        hear(&mut heard, "form.created", json!({ "form": other }));
        assert!(heard.asks().is_empty() && heard.asking.len() == 1);
    }

    #[test]
    fn answers_a_question_with_text_of_the_users_own() {
        let (top, mut heard) = (Top::default(), Heard::default());
        let hear = |heard: &mut Heard, kind: &str, data: Value| {
            let event = json!({ "type": kind, "data": data });
            top.prompts(&event, &mut heard.asking);
        };
        let id = |heard: &Heard| heard.asks()[0]["id"].as_str().unwrap().to_string();
        let option = |label: &str| json!({ "value": label, "label": label, "description": "" });
        let form = json!({ "id": "frm_1", "sessionID": "ses_1", "title": "Questions", "metadata": { "kind": "question" }, "fields": [
            { "key": "q0", "title": "1", "description": "One?", "type": "string", "options": [option("a"), option("b")], "custom": true },
            { "key": "q1", "title": "2", "description": "Many?", "type": "multiselect", "options": [option("c"), option("d")] },
        ] });
        let path = "/api/session/ses_1/form/frm_1/reply";
        // Text for the single-select, numbers for the multi-select.
        hear(&mut heard, "form.created", json!({ "form": form }));
        let sent = heard.take(&id(&heard), &json!(["mine", [0, 1]])).unwrap();
        assert_eq!(
            sent,
            (path.into(), json!({ "answer": { "q0": "mine", "q1": ["c", "d"] } }))
        );
        heard.asking.clear();
        // Text for both: the multi-select takes a one-element array.
        hear(&mut heard, "form.created", json!({ "form": form }));
        let sent = heard.take(&id(&heard), &json!(["mine", "own"])).unwrap();
        assert_eq!(
            sent,
            (path.into(), json!({ "answer": { "q0": "mine", "q1": ["own"] } }))
        );
        heard.asking.clear();
        // Empty text is refused.
        hear(&mut heard, "form.created", json!({ "form": form }));
        assert_eq!(
            heard.take(&id(&heard), &json!(["  ", [0]])),
            Err(Refused::Choice)
        );
    }

    #[tokio::test]
    async fn sends_a_new_prompt_as_steer() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = Server {
            port,
            password: "secret".into(),
            database: None,
            process: None,
        };
        let served = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut raw = Vec::new();
            let mut buf = [0u8; 4096];
            loop {
                let n = socket.read(&mut buf).await.unwrap();
                if n == 0 {
                    break;
                }
                raw.extend_from_slice(&buf[..n]);
                if let Some(at) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&raw[..at]).to_string();
                    let len: usize = head
                        .lines()
                        .find_map(|l| l.strip_prefix("content-length: "))
                        .and_then(|v| v.parse().ok())
                        .unwrap_or(0);
                    if raw.len() >= at + 4 + len {
                        break;
                    }
                }
            }
            socket
                .write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\n{}")
                .await
                .unwrap();
            String::from_utf8(raw).unwrap()
        });
        prompt(&server, "ses_1", "go on").await.unwrap();
        let raw = served.await.unwrap();
        assert!(
            raw.starts_with("POST /api/session/ses_1/prompt HTTP/1.1\r\n"),
            "{raw}"
        );
        let login = format!("authorization: Basic {}", base64(b"opencode:secret"));
        assert!(raw.contains(&login), "{raw}");
        let body = raw.split_once("\r\n\r\n").unwrap().1;
        assert_eq!(
            serde_json::from_str::<Value>(body).unwrap(),
            json!({ "text": "go on", "delivery": "steer" })
        );
    }
}

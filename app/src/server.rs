//! The dashboard server: a separate program that keeps running when the app quits.

use std::{
    fmt::Display,
    net::{SocketAddr, TcpStream},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread::sleep,
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use ureq::Agent;

use crate::watch::Session;

const DEFAULT_PORT: u16 = 4890;
const START_TIME: Duration = Duration::from_secs(10);
const MAX_LIST: u64 = 32 * 1024 * 1024;

/// What the user can do to a session from the sprite.
#[derive(Clone, Debug, PartialEq)]
pub enum Act {
    /// Interrupts the main chat of this session, or stops only this sub-agent of it.
    Stop(String, Option<String>),
    /// Ends what runs in this terminal.
    Close(String),
    /// Takes this session off the lists.
    Hide(String),
    /// Answers a prompt of the program in this terminal.
    Answer {
        terminal: String,
        ask: String,
        choice: Choice,
    },
    /// Sends a new message to the program in this terminal.
    Message {
        terminal: String,
        text: String,
    },
}

/// The numbers of the options, or a text of the user's own. Never a command.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(untagged)]
pub enum Choice {
    /// Of a permission.
    One(u8),
    /// For each question.
    Lists(Vec<Pick>),
}

/// One question's answer: the numbers of the options, or a text of the user's own.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(untagged)]
pub enum Pick {
    Numbers(Vec<u8>),
    Text(String),
}

type Result<T> = std::result::Result<T, String>;

fn failed(what: &str, why: impl Display) -> String {
    format!("{what}: {why}.")
}

/// Which server, and the program that starts it and makes its login links.
#[derive(Clone)]
pub struct Server {
    port: u16,
    program: PathBuf,
}

impl Server {
    pub fn from_env() -> Self {
        let port = std::env::var("AGENT_DASHBOARD_PORT").ok();
        let program = std::env::var_os("AGENT_DASHBOARD_SERVER").map(PathBuf::from);
        Self {
            port: port.and_then(|p| p.parse().ok()).unwrap_or(DEFAULT_PORT),
            program: program.unwrap_or_else(beside_app),
        }
    }

    pub fn origin(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    fn command(&self) -> Command {
        let mut command = Command::new(&self.program);
        command
            .env("PORT", self.port.to_string())
            .stdin(Stdio::null())
            .stderr(Stdio::null());
        command
    }

    /// A new link that logs one client in, once.
    pub fn login_link(&self) -> Result<String> {
        const WHAT: &str = "Could not make a login link";
        let mut command = self.command();
        command.arg("--link");
        hide(&mut command, 0);
        let output = command.output().map_err(|e| failed(WHAT, e))?;
        let link = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if !output.status.success() || !link.starts_with(&format!("{}/login?", self.origin())) {
            return Err(failed(WHAT, output.status));
        }
        Ok(link)
    }

    fn listens(&self) -> bool {
        let address = SocketAddr::from(([127, 0, 0, 1], self.port));
        TcpStream::connect_timeout(&address, Duration::from_secs(1)).is_ok()
    }

    fn spawn(&self) -> std::io::Result<Child> {
        // Quitting whatever started the app must not end the server, so it leaves the app's job if it may.
        const BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
        const NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        let start = |flags| {
            let mut command = self.command();
            command.stdout(Stdio::null());
            if let Some(home) = std::env::home_dir() {
                command.current_dir(home);
            }
            #[cfg(target_os = "linux")]
            {
                use std::os::unix::process::CommandExt;
                command.process_group(0);
            }
            hide(&mut command, flags);
            command.spawn()
        };
        start(NEW_PROCESS_GROUP | BREAKAWAY_FROM_JOB).or_else(|_| start(NEW_PROCESS_GROUP))
    }
}

/// Beside the app, or where the server's own build puts it.
fn beside_app() -> PathBuf {
    let name = format!("agent-dashboard-rs{}", std::env::consts::EXE_SUFFIX);
    let exe = std::env::current_exe().unwrap_or_default();
    let beside = exe.with_file_name(&name);
    if beside.exists() {
        return beside;
    }
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../target/release")
        .join(name)
}

/// No console window.
#[cfg(windows)]
fn hide(command: &mut Command, flags: u32) {
    use std::os::windows::process::CommandExt;
    const NO_WINDOW: u32 = 0x0800_0000;
    command.creation_flags(NO_WINDOW | flags);
}

#[cfg(not(windows))]
fn hide(_: &mut Command, _: u32) {}

/// The app's own login. The cookie is only in memory.
pub struct Client {
    server: Server,
    agent: Agent,
    child: Option<Child>,
    cookie: Option<String>,
}

impl Client {
    pub fn new(server: Server) -> Self {
        let config = Agent::config_builder()
            .http_status_as_error(false)
            .max_redirects(0)
            .max_redirects_will_error(false)
            .proxy(None)
            .timeout_global(Some(Duration::from_secs(60)))
            .build();
        Self {
            server,
            agent: config.into(),
            child: None,
            cookie: None,
        }
    }

    /// Starts the server if it is not running, and logs in if needed.
    pub fn connect(&mut self) -> Result<()> {
        if !self.server.listens() {
            self.cookie = None;
            self.start()?;
        }
        if self.cookie.is_none() {
            // The port can be open just before the server accepts links, so a link can be too early.
            let first = self.login();
            self.cookie = Some(first.or_else(|_| self.login())?);
        }
        Ok(())
    }

    fn start(&mut self) -> Result<()> {
        let program = self.server.program.display().to_string();
        if self.child.is_none() {
            let child = self.server.spawn();
            self.child = Some(child.map_err(|e| failed(&format!("Could not start {program}"), e))?);
        }
        let begun = Instant::now();
        while !self.server.listens() {
            let ended = self.child.as_mut().map(Child::try_wait);
            if let Some(Ok(Some(status))) = ended {
                self.child = None;
                return Err(format!("{program} stopped ({status})."));
            }
            if begun.elapsed() > START_TIME {
                let port = self.server.port;
                return Err(format!(
                    "{program} runs but does not listen on port {port}."
                ));
            }
            sleep(Duration::from_millis(100));
        }
        Ok(())
    }

    fn login(&self) -> Result<String> {
        let link = self.server.login_link()?;
        let answer = self.agent.get(&link).call();
        // The error could name the link, so it is not shown.
        let answer = answer.map_err(|_| "Could not log in to the server.".to_string())?;
        let cookie = answer.headers().get("set-cookie");
        cookie
            .and_then(|c| c.to_str().ok()?.split(';').next())
            .map(Into::into)
            .ok_or_else(|| {
                let port = self.server.port;
                format!("What listens on port {port} refused the login. Is it another program?")
            })
    }

    pub fn sessions(&mut self) -> Result<Vec<Session>> {
        #[derive(Deserialize)]
        struct Body {
            sessions: Vec<Session>,
        }
        const WHAT: &str = "Could not read the sessions";
        let url = format!("{}/api/runs", self.server.origin());
        let cookie = self.cookie.as_deref().unwrap_or_default();
        let answer = self.agent.get(&url).header("cookie", cookie).call();
        let mut answer = answer.map_err(|e| failed(WHAT, e))?;
        if answer.status() != 200 {
            self.cookie = None;
            return Err(failed(WHAT, answer.status()));
        }
        let body = answer.body_mut().with_config().limit(MAX_LIST).reader();
        let body: Body =
            serde_json::from_reader(std::io::BufReader::new(body)).map_err(|e| failed(WHAT, e))?;
        Ok(body.sessions)
    }

    /// What the server says of it. Makes a login of its own, and never starts a server: a new one runs no session.
    pub fn act(server: Server, act: &Act) -> Result<String> {
        if !server.listens() {
            return Err("The server does not run.".into());
        }
        let mut client = Self::new(server);
        client.cookie = Some(client.login()?);
        client.post(act)
    }

    fn post(&self, act: &Act) -> Result<String> {
        const WHAT: &str = "Could not reach the server";
        let origin = self.server.origin();
        let cookie = self.cookie.as_deref().unwrap_or_default();
        // The server takes a POST only with the token that it writes into its page.
        let page = self.agent.get(&origin).header("cookie", cookie).call();
        let mut page = page.map_err(|e| failed(WHAT, e))?;
        let html = page
            .body_mut()
            .read_to_string()
            .map_err(|e| failed(WHAT, e))?;
        let token = html
            .split_once("name=\"open-token\" content=\"")
            .and_then(|(_, rest)| Some(rest.split_once('"')?.0))
            .ok_or("The page of the server has no token.")?;
        let (path, body) = match act {
            Act::Stop(session, agent) => ("stop", json!({ "session": session, "agent": agent })),
            Act::Close(terminal) => ("close-session", json!({ "terminal": terminal })),
            Act::Hide(session) => ("hide", json!({ "sessions": [session], "hidden": true })),
            Act::Answer {
                terminal,
                ask,
                choice,
            } => (
                "answer",
                json!({ "terminal": terminal, "ask": ask, "choice": choice }),
            ),
            Act::Message { terminal, text } => {
                ("message", json!({ "terminal": terminal, "text": text }))
            }
        };
        let answer = self
            .agent
            .post(format!("{origin}/api/{path}"))
            .header("cookie", cookie)
            .header("origin", &origin)
            .header("x-open-token", token)
            .header("content-type", "application/json")
            .send(body.to_string());
        let mut answer = answer.map_err(|e| failed(WHAT, e))?;
        let said = answer.body_mut().read_to_string().unwrap_or_default();
        let said: Value = serde_json::from_str(&said).unwrap_or_default();
        match (said["message"].as_str(), answer.status().is_success()) {
            (Some(message), true) => Ok(message.into()),
            (Some(message), false) => Err(message.into()),
            (None, _) => Err(failed("The server answered", answer.status())),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        io::{Read, Write},
        net::TcpListener,
        thread,
    };

    use super::*;
    use crate::watch::{Kind, Watch};

    fn free_port() -> u16 {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        listener.local_addr().unwrap().port()
    }

    #[test]
    fn says_why_there_is_no_server() {
        let mut client = Client::new(Server {
            port: free_port(),
            program: "no-such-server".into(),
        });
        let why = client.connect().unwrap_err();
        assert!(why.starts_with("Could not start no-such-server: "), "{why}");
    }

    /// A server that answers one request after another and gives back what it was sent.
    fn fake(answers: Vec<(&'static str, String)>) -> (u16, thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let serve = move || {
            let answer = |(status, body): (&str, String)| {
                let (mut to, _) = listener.accept().unwrap();
                let (mut got, mut part) = (String::new(), [0; 4096]);
                let whole = |got: &str| {
                    let Some((head, body)) = got.split_once("\r\n\r\n") else {
                        return false;
                    };
                    let long = head
                        .lines()
                        .find_map(|l| l.strip_prefix("content-length: "));
                    body.len() >= long.map_or(0, |n| n.parse().unwrap())
                };
                while !whole(&got) {
                    let n = to.read(&mut part).unwrap();
                    assert!(n > 0, "cut off: {got}");
                    got.push_str(std::str::from_utf8(&part[..n]).unwrap());
                }
                let long = body.len();
                write!(
                    to,
                    "HTTP/1.1 {status}\r\ncontent-length: {long}\r\nconnection: close\r\n\r\n{body}"
                )
                .unwrap();
                got
            };
            answers.into_iter().map(answer).collect()
        };
        (port, thread::spawn(serve))
    }

    #[test]
    fn stops_and_closes_with_the_token_of_the_page() {
        let page = || {
            let html = "<meta name=\"open-token\" content=\"tok-1\">";
            ("200 OK", html.to_string())
        };
        let said = |text: &str| json!({ "message": text }).to_string();
        let post = |act: Act, answer| {
            let (port, served) = fake(vec![page(), answer]);
            let mut client = Client::new(Server {
                port,
                program: "no-such-server".into(),
            });
            client.cookie = Some("login=1".into());
            let result = client.post(&act);
            let sent = served.join().unwrap().pop().unwrap();
            let (head, body) = sent.split_once("\r\n\r\n").unwrap();
            for line in [
                &*format!("origin: http://127.0.0.1:{port}"),
                "x-open-token: tok-1",
                "cookie: login=1",
                "content-type: application/json",
            ] {
                assert!(head.lines().any(|l| l == line), "{line} in {head}");
            }
            let first = head.lines().next().unwrap().to_string();
            (first, serde_json::from_str(body).unwrap(), result)
        };
        assert_eq!(
            post(Act::Stop("s'1".into(), None), ("200 OK", said("Stopped."))),
            (
                "POST /api/stop HTTP/1.1".into(),
                json!({ "session": "s'1", "agent": null }),
                Ok("Stopped.".into())
            )
        );
        assert_eq!(
            post(
                Act::Stop("s1".into(), Some("a1".into())),
                ("409 Conflict", said("Nothing sent."))
            ),
            (
                "POST /api/stop HTTP/1.1".into(),
                json!({ "session": "s1", "agent": "a1" }),
                Err("Nothing sent.".into())
            )
        );
        assert_eq!(
            post(Act::Close("t1".into()), ("404 Not Found", said("Gone."))),
            (
                "POST /api/close-session HTTP/1.1".into(),
                json!({ "terminal": "t1" }),
                Err("Gone.".into())
            )
        );
        assert_eq!(
            post(Act::Hide("s1".into()), ("200 OK", said("Hidden."))),
            (
                "POST /api/hide HTTP/1.1".into(),
                json!({ "sessions": ["s1"], "hidden": true }),
                Ok("Hidden.".into())
            )
        );
        for (choice, sent) in [
            (Choice::One(0), json!(0)),
            (
                Choice::Lists(vec![Pick::Numbers(vec![1]), Pick::Numbers(vec![0, 2])]),
                json!([[1], [0, 2]]),
            ),
            (
                Choice::Lists(vec![Pick::Text("mine".into()), Pick::Numbers(vec![0, 2])]),
                json!(["mine", [0, 2]]),
            ),
        ] {
            let act = Act::Answer {
                terminal: "t1".into(),
                ask: "p1".into(),
                choice,
            };
            assert_eq!(
                post(act, ("409 Conflict", said("Nothing sent."))),
                (
                    "POST /api/answer HTTP/1.1".into(),
                    json!({ "terminal": "t1", "ask": "p1", "choice": sent }),
                    Err("Nothing sent.".into())
                )
            );
        }
        assert_eq!(
            post(
                Act::Message {
                    terminal: "t1".into(),
                    text: "go on".into()
                },
                ("200 OK", said("Sent."))
            ),
            (
                "POST /api/message HTTP/1.1".into(),
                json!({ "terminal": "t1", "text": "go on" }),
                Ok("Sent.".into())
            )
        );
        let odd = post(Act::Close("t1".into()), ("502 Bad Gateway", "x".into())).2;
        assert_eq!(odd, Err("The server answered: 502 Bad Gateway.".into()));
    }

    #[test]
    fn a_stop_never_starts_a_server() {
        let server = Server {
            port: free_port(),
            program: "no-such-server".into(),
        };
        let why = Client::act(server, &Act::Stop("a".into(), None)).unwrap_err();
        assert_eq!(why, "The server does not run.");
    }

    /// Kills what the test started, also when it fails.
    struct Stop(Client);

    impl Drop for Stop {
        fn drop(&mut self) {
            if let Some(child) = &mut self.0.child {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }

    /// Needs the built server: AGENT_DASHBOARD_SERVER=<path> cargo test -- --ignored
    #[test]
    #[ignore = "needs the built server"]
    fn starts_logs_in_and_starts_again() {
        let home = std::env::temp_dir().join(format!("dashboard-app-{}", std::process::id()));
        let logs = home.join(".claude/projects/demo");
        fs::create_dir_all(&logs).unwrap();
        // SAFETY: the other tests read no variable that is set here. The server must not see the real home folder.
        unsafe {
            std::env::set_var("USERPROFILE", &home);
            std::env::set_var("LOCALAPPDATA", &home);
            std::env::set_var("PATH", "");
        }
        let program = std::env::var_os("AGENT_DASHBOARD_SERVER").expect("the path of the server");
        let server = Server {
            port: free_port(),
            program: program.into(),
        };
        let line = |time: &str, kind: &str, message| json!({ "type": kind, "timestamp": time, "message": message, "origin": { "kind": "human" } });
        // In the future, so that the question never gets too old to count.
        let now = "2100-01-01T00:00:00.000Z";
        let typed = |title: &str| line(now, "user", json!({ "role": "user", "content": title }));
        let asked = || line(now, "api-request", json!(null));
        let write = |id: &str, lines: &[serde_json::Value]| {
            let lines: Vec<String> = lines.iter().map(ToString::to_string).collect();
            fs::write(logs.join(format!("{id}.jsonl")), lines.join("\n")).unwrap();
        };
        write("a", &[typed("First"), asked()]);
        write("b", &[typed("Second"), asked()]);

        let mut first = Stop(Client::new(server.clone()));
        first.0.connect().unwrap();
        let pid = first.0.child.as_ref().unwrap().id();
        let mut watch = Watch::default();
        let mut poll = |client: &mut Client| -> Vec<(Kind, String)> {
            let notices = watch.update(&client.sessions().unwrap());
            notices.into_iter().map(|n| (n.kind, n.session)).collect()
        };
        assert_eq!(poll(&mut first.0), []);

        // A second client finds the running server.
        let mut second = Stop(Client::new(server.clone()));
        second.0.connect().unwrap();
        assert!(second.0.child.is_none());

        // Past the login and every check of a POST, to a refusal that is about the session.
        let answer = Act::Answer {
            terminal: "t".into(),
            ask: "p".into(),
            choice: Choice::One(1),
        };
        for act in [Act::Stop("a".into(), None), Act::Close("t".into()), answer] {
            let why = Client::act(server.clone(), &act).unwrap_err();
            assert_eq!(why, "That session does not run in this app.");
        }

        // "b" is hidden from here on, and its question below is still told.
        let hid = Client::act(server.clone(), &Act::Hide("b".into())).unwrap();
        assert!(hid.starts_with("Hidden."), "{hid}");
        let listed = first.0.sessions().unwrap();
        let hidden = listed.iter().filter(|s| s.hidden).map(|s| &*s.id);
        assert_eq!(hidden.collect::<Vec<_>>(), ["b"]);

        let answer = |stop: &str, content| {
            let message = json!({ "role": "assistant", "model": "m", "stop_reason": stop, "content": content });
            line(now, "assistant", message)
        };
        let said = answer("end_turn", json!([{ "type": "text", "text": "Done." }]));
        write("a", &[typed("First"), asked(), said]);
        let popup = json!([{ "type": "tool_use", "id": "t", "name": "AskUserQuestion",
            "input": { "questions": [{ "question": "Tea?", "options": [] }] } }]);
        write("b", &[typed("Second"), asked(), answer("tool_use", popup)]);
        assert_eq!(poll(&mut second.0), [(Kind::Answer, "Second".into())]);
        assert_eq!(poll(&mut second.0), [(Kind::Finished, "First".into())]);
        assert_eq!(poll(&mut second.0), []);

        // The end of the client does not end the server; the end of the server brings a new one.
        let mut child = first.0.child.take().unwrap();
        drop(first);
        assert!(child.try_wait().unwrap().is_none());
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(second.0.sessions().is_err());
        second.0.connect().unwrap();
        assert_ne!(second.0.child.as_ref().unwrap().id(), pid);
        assert_eq!(poll(&mut second.0), []);
        drop(second);
        fs::remove_dir_all(&home).unwrap();
    }
}

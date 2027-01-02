//! Runs the real server binary with a shell in place of claude and talks to it over a WebSocket.
#![cfg(any(windows, target_os = "linux"))]

use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::TcpStream,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::atomic::{AtomicU32, Ordering},
    time::Duration,
};
#[cfg(windows)]
use std::{os::windows::process::CommandExt, time::Instant};

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream, connect_async,
    tungstenite::{Error, Message, client::IntoClientRequest},
};

type Socket = WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;

struct Server {
    process: Child,
    port: u16,
    token: String,
    cookie: String,
    /// The terminal that start() opened.
    terminal: String,
    home: PathBuf,
}

impl Drop for Server {
    fn drop(&mut self) {
        // Killing only the server can leave its cmd.exe or conhost.exe behind.
        #[cfg(windows)]
        let _ = Command::new("taskkill")
            .args(["/F", "/T", "/PID", &self.process.id().to_string()])
            .output();
        #[cfg(target_os = "linux")]
        let _ = self.process.kill();
        let _ = self.process.wait();
        let _ = fs::remove_dir_all(&self.home);
    }
}

/// The answer to a GET over a plain socket, as any program on this computer can send it.
fn get(port: u16, path: &str, cookie: &str) -> String {
    let mut socket = TcpStream::connect(("127.0.0.1", port)).unwrap();
    let request = format!(
        "GET {path} HTTP/1.1\r\nhost: 127.0.0.1:{port}\r\ncookie: {cookie}\r\nconnection: close\r\n\r\n"
    );
    socket.write_all(request.as_bytes()).unwrap();
    let mut answer = String::new();
    socket.read_to_string(&mut answer).unwrap();
    answer
}

impl Server {
    fn start() -> Self {
        let mut server = Self::start_as(Path::new(env!("CARGO_BIN_EXE_agent-dashboard-rs")), None);
        server.terminal = server.open().unwrap();
        server
    }

    fn start_as(program: &Path, folder: Option<&Path>) -> Self {
        Self::start_with(program, folder, &[])
    }

    fn start_with(program: &Path, folder: Option<&Path>, env: &[(&str, &str)]) -> Self {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let n = COUNT.fetch_add(1, Ordering::Relaxed);
        let home = std::env::temp_dir().join(format!("terminal-{}-{n}", std::process::id()));
        #[cfg(target_os = "linux")]
        fs::create_dir(&home).unwrap();
        let log = home.join(".claude/projects/proj/here.jsonl");
        fs::create_dir_all(log.parent().unwrap()).unwrap();
        let line = json!({ "type": "user", "cwd": home, "timestamp": "2026-01-01T00:00:00.000Z", "message": { "content": "go" } });
        fs::write(log, line.to_string()).unwrap();
        Self::start_in(home, program, folder, env, 0)
    }

    /// Kills it, as restart.ps1 does, and starts it again with the same files on the same port.
    fn restart(&mut self, env: &[(&str, &str)]) {
        self.process.kill().unwrap();
        self.process.wait().unwrap();
        let program = Path::new(env!("CARGO_BIN_EXE_agent-dashboard-rs"));
        let next = Self::start_in(self.home.clone(), program, None, env, self.port);
        let mut old = std::mem::replace(self, next);
        // The folder is in use again.
        old.home = PathBuf::new();
    }

    fn start_in(
        home: PathBuf,
        program: &Path,
        folder: Option<&Path>,
        env: &[(&str, &str)],
        port: u16,
    ) -> Self {
        let mut command = Command::new(program);
        #[cfg(windows)]
        {
            let system = PathBuf::from(std::env::var("SystemRoot").unwrap()).join("System32");
            let path =
                std::env::join_paths([&system, &system.join("WindowsPowerShell/v1.0")]).unwrap();
            command
                .env("LOCALAPPDATA", &home)
                .env("USERPROFILE", &home)
                .env("PATH", path)
                .env("OPEN_SESSION_CMD", r#"["cmd.exe","/D","/Q"]"#)
                // As the app starts it. In a new process group Ctrl+C is off.
                .creation_flags(0x200);
        }
        #[cfg(target_os = "linux")]
        command
            .env_clear()
            .env("HOME", &home)
            .env("PATH", &home)
            // Ignore the arguments meant for Claude.
            .env("OPEN_SESSION_CMD", r#"["/bin/sh","-c","exec /bin/sh -i"]"#);
        let mut process = command
            .current_dir(folder.unwrap_or(&home))
            .env("PORT", port.to_string())
            .env_remove("AGENT_DASHBOARD_REMOTE_HOST")
            .env_remove("AGENT_DASHBOARD_REMOTE_USER")
            .envs(env.iter().copied())
            .env("CODEX_THREAD_ID", "parent")
            .env("CLAUDECODE", "1")
            .env("CLAUDE_CODE_CHILD_SESSION", "1")
            .env("CLAUDE_CODE_USE_BEDROCK", "kept")
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let url = BufReader::new(process.stdout.take().unwrap())
            .lines()
            .map(Result::unwrap)
            .find(|line| line.contains("/login?"))
            .unwrap();
        let (address, _) = url.split_once("/login?").unwrap();
        let port = address.rsplit(':').next().unwrap().parse().unwrap();
        let login = get(port, &url[address.len()..], "");
        let (_, cookie) = login.split_once("set-cookie: ").unwrap();
        let cookie = cookie.split(';').next().unwrap().to_string();
        #[cfg(target_os = "linux")]
        assert!(get(port, &url[address.len()..], "").starts_with("HTTP/1.1 401 "));
        let page = get(port, "/", &cookie);
        let (_, token) = page.split_once("name=\"open-token\" content=\"").unwrap();
        Self {
            process,
            port,
            token: token[..64].into(),
            cookie,
            terminal: String::new(),
            home,
        }
    }

    /// Starts a terminal the way the page does. Err holds the status.
    fn open(&self) -> Result<String, u16> {
        self.open_tool("claude")
    }

    fn open_tool(&self, tool: &str) -> Result<String, u16> {
        let body = json!({ "tool": tool, "prompt": "x", "session": "here" });
        let (status, body) = self.post("/api/open-session", body);
        body["terminal"].as_str().map(Into::into).ok_or(status)
    }

    /// The status of closing the session in a terminal.
    fn close(&self, terminal: &str) -> u16 {
        self.post("/api/close-session", json!({ "terminal": terminal }))
            .0
    }

    fn post(&self, url: &str, body: Value) -> (u16, Value) {
        let (port, cookie, token) = (self.port, &self.cookie, &self.token);
        let body = body.to_string();
        let mut socket = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let head = format!(
            "POST {url} HTTP/1.1\r\nhost: 127.0.0.1:{port}\r\norigin: http://127.0.0.1:{port}\r\ncookie: {cookie}\r\nx-open-token: {token}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
            body.len()
        );
        socket.write_all((head + &body).as_bytes()).unwrap();
        let mut answer = String::new();
        socket.read_to_string(&mut answer).unwrap();
        let (_, body) = answer.split_once("\r\n\r\n").unwrap();
        let body = serde_json::from_str(body).unwrap();
        (answer[9..12].parse().unwrap(), body)
    }

    #[cfg(windows)]
    fn sessions(&self) -> Vec<Value> {
        let answer = get(self.port, "/api/runs", &self.cookie);
        let (_, body) = answer.split_once("\r\n\r\n").unwrap();
        let body: Value = serde_json::from_str(body).unwrap();
        body["sessions"].as_array().unwrap().clone()
    }

    async fn connect(&self, token: &str, origin: Option<&str>) -> Result<Socket, Error> {
        self.connect_as(&self.cookie, token, origin).await
    }

    async fn connect_as(
        &self,
        cookie: &str,
        token: &str,
        origin: Option<&str>,
    ) -> Result<Socket, Error> {
        let address = format!("ws://127.0.0.1:{}/ws?terminal={}", self.port, self.terminal);
        let mut request = address.into_client_request()?;
        let headers = request.headers_mut();
        headers.insert("cookie", cookie.parse().unwrap());
        let protocols = format!("terminal, {token}");
        headers.insert("sec-websocket-protocol", protocols.parse().unwrap());
        if let Some(origin) = origin {
            request
                .headers_mut()
                .insert("origin", origin.parse().unwrap());
        }
        connect_async(request).await.map(|(socket, _)| socket)
    }

    async fn attach(&self) -> Socket {
        self.connect(
            &self.token,
            Some(&format!("http://127.0.0.1:{}", self.port)),
        )
        .await
        .unwrap()
    }
}

async fn send_line(socket: &mut Socket, line: &str) {
    socket
        .send(Message::binary(format!("{line}\r").into_bytes()))
        .await
        .unwrap();
}

async fn read_until(socket: &mut Socket, wanted: &str) -> String {
    let mut seen = String::new();
    let result = tokio::time::timeout(Duration::from_secs(15), async {
        while !seen.contains(wanted) {
            if let Message::Binary(data) = socket.next().await.unwrap().unwrap() {
                seen += &String::from_utf8_lossy(&data);
            }
        }
    })
    .await;
    assert!(result.is_ok(), "no {wanted:?} in {seen:?}");
    seen
}

fn status(result: Result<Socket, Error>) -> u16 {
    match result {
        Err(Error::Http(response)) => response.status().as_u16(),
        Err(other) => panic!("unexpected error {other}"),
        Ok(_) => panic!("connection was accepted"),
    }
}

#[tokio::test]
async fn rejects_wrong_token_and_origin() {
    let server = Server::start();
    let good = format!("http://127.0.0.1:{}", server.port);
    let wrong_token = "0".repeat(64);

    assert_eq!(status(server.connect("", Some(&good)).await), 401);
    assert_eq!(status(server.connect(&wrong_token, Some(&good)).await), 401);
    assert_eq!(status(server.connect(&server.token, None).await), 403);
    assert_eq!(
        status(
            server
                .connect(&server.token, Some("http://evil.example"))
                .await
        ),
        403
    );
    assert_eq!(
        status(
            server
                .connect(&server.token, Some("http://127.0.0.1:1"))
                .await
        ),
        403
    );
    // Everything right, but not logged in.
    let forged = format!("agent-dashboard={wrong_token}");
    for cookie in ["", &forged] {
        let refused = server.connect_as(cookie, &server.token, Some(&good)).await;
        assert_eq!(status(refused), 401);
        let page = get(server.port, "/", cookie);
        assert!(page.starts_with("HTTP/1.1 401 ") && !page.contains(&server.token));
    }
    server.attach().await;

    // As dash does it, but without a right code. A login does not replace that.
    let login = &server.cookie;
    let code = format!("1.{}.{wrong_token}", "0".repeat(32));
    for (name, value) in [("cookie", login), ("x-dash-code", &code)] {
        let address = format!("ws://127.0.0.1:{}/ws/dash", server.port);
        let mut request = address.into_client_request().unwrap();
        request.headers_mut().insert(name, value.parse().unwrap());
        let refused = connect_async(request).await.map(|(socket, _)| socket);
        assert_eq!(status(refused), 401);
    }

    let mut other = Server::start();
    other.terminal = "0".repeat(32);
    let good = format!("http://127.0.0.1:{}", other.port);
    assert_eq!(status(other.connect(&other.token, Some(&good)).await), 404);
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn codex_terminal_does_not_inherit_the_parent_thread() {
    let mut server = Server::start_as(Path::new(env!("CARGO_BIN_EXE_agent-dashboard-rs")), None);
    server.terminal = server.open_tool("codex").unwrap();
    let mut socket = server.attach().await;
    send_line(&mut socket, r#"echo thread="${CODEX_THREAD_ID:-unset}""#).await;
    read_until(&mut socket, "thread=unset").await;
    let body = json!({ "terminal": server.terminal, "text": "hello" });
    assert_eq!(server.post("/api/message", body).0, 409);
    assert_eq!(server.close(&server.terminal), 200);
    read_text(&mut socket, "exit 0").await;
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn linux_terminal_accepts_input_resizes_and_closes() {
    let server = Server::start();
    let mut socket = server.attach().await;
    send_line(&mut socket, "pwd").await;
    read_until(&mut socket, server.home.to_str().unwrap()).await;
    resize(&mut socket, 101, 33).await;
    read_text(&mut socket, "size 101 33").await;
    send_line(&mut socket, "/usr/bin/stty size").await;
    read_until(&mut socket, "33 101").await;
    assert_eq!(server.close(&server.terminal), 200);
    read_text(&mut socket, "exit 0").await;
    assert_eq!(server.close(&server.terminal), 404);
}

#[tokio::test]
async fn a_shell_beside_a_terminal_closes_and_leaves_that_running() {
    let mut server = Server::start();
    let source = server.terminal.clone();
    let body = json!({ "tool": "shell", "terminal": source });
    let (status, body) = server.post("/api/open-session", body);
    assert_eq!(status, 200, "{body}");
    server.terminal = body["terminal"].as_str().unwrap().into();
    let mut shell = server.attach().await;
    send_line(&mut shell, if cfg!(windows) { "cd" } else { "pwd" }).await;
    let folder = server.home.file_name().unwrap().to_str().unwrap();
    read_until(&mut shell, folder).await;
    assert_eq!(server.close(&server.terminal), 200);
    read_text(&mut shell, "exit 0").await;
    assert_eq!(server.close(&server.terminal), 404);
    server.terminal = source;
    let mut socket = server.attach().await;
    send_line(&mut socket, "echo al''ive").await;
    read_until(&mut socket, if cfg!(windows) { "al''ive" } else { "alive" }).await;
}

#[tokio::test]
async fn a_layout_holds_only_terminals_that_are_here() {
    let server = Server::start();
    let (first, second) = (&server.terminal, server.open_tool("shell").unwrap());
    let split = |rev: u64, other: &str| {
        let pane = |id: &str, terminal: &str| json!({ "id": id, "terminal": terminal });
        let root =
            json!({ "dir": "column", "ratio": 0.3, "a": pane("1", first), "b": pane("2", other) });
        json!({ "rev": rev, "tabs": [{ "id": "t", "name": "here", "root": root }] })
    };
    let shown = || {
        let answer = get(server.port, "/api/runs", &server.cookie);
        let (_, body) = answer.split_once("\r\n\r\n").unwrap();
        serde_json::from_str::<Value>(body).unwrap()["layout"].take()
    };
    assert_eq!(server.post("/api/layout", split(0, first)).0, 400);
    let (status, body) = server.post("/api/layout", split(0, &second));
    assert_eq!((status, &body["layout"]), (200, &split(1, &second)));
    assert_eq!(shown(), split(1, &second));
    // The late window gets what counts now, and changes nothing.
    let (status, body) = server.post("/api/layout", split(0, first));
    assert_eq!((status, &body["layout"]), (409, &split(1, &second)));
    let (status, body) = server.post("/api/layout", split(1, "unknown"));
    let alone = json!({ "id": "1", "terminal": first });
    assert_eq!((status, &body["layout"]["tabs"][0]["root"]), (200, &alone));
    assert_eq!(shown()["rev"], 2);
}

/// The tabs of a server, without the names.
fn tabs(server: &Server) -> Vec<Value> {
    let answer = get(server.port, "/api/runs", &server.cookie);
    let (_, body) = answer.split_once("\r\n\r\n").unwrap();
    let mut body: Value = serde_json::from_str(body).unwrap();
    let tabs = body["layout"]["tabs"].as_array_mut().unwrap();
    tabs.iter_mut().map(|tab| tab["root"].take()).collect()
}

/// Waits until the file of the running terminals names exactly these, in this order.
async fn saved(server: &Server, wanted: &[&str]) -> String {
    let file = format!("terminals-{}.json", server.port);
    let folder = if cfg!(windows) { "" } else { ".local/state" };
    let file = server.home.join(folder).join("agent-dashboard").join(file);
    let mut text = String::new();
    for _ in 0..100 {
        text = fs::read_to_string(&file).unwrap_or_default();
        let list: Vec<Value> = serde_json::from_str(&text).unwrap_or_default();
        if list.iter().map(|t| &t["id"]).eq(wanted) {
            return text;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("not {wanted:?}: {text}");
}

#[tokio::test]
async fn the_panes_come_back_after_the_server_was_killed() {
    // Shows the arguments that claude would get, then is a shell.
    let echo = if cfg!(windows) {
        r#"["cmd.exe","/D","/Q","/K","echo","ran"]"#
    } else {
        r#"["/bin/sh","-c","echo ran \"$@\"; exec /bin/sh -i","sh"]"#
    };
    let env = [("OPEN_SESSION_CMD", echo)];
    let program = Path::new(env!("CARGO_BIN_EXE_agent-dashboard-rs"));
    let mut server = Server::start_with(program, None, &env);
    let log = |id: &str, cwd: &Path, minutes: u64| {
        let line = json!({ "type": "user", "cwd": cwd, "timestamp": "2026-01-01T00:00:00.000Z", "message": { "content": "go" } });
        let file = server
            .home
            .join(format!(".claude/projects/proj/{id}.jsonl"));
        fs::write(&file, line.to_string()).unwrap();
        let file = fs::File::options().write(true).open(file).unwrap();
        let at = std::time::SystemTime::now() - Duration::from_secs(minutes * 60);
        file.set_modified(at).unwrap();
    };
    let gone = server.home.join("gone");
    fs::create_dir(&gone).unwrap();
    log("ended", &server.home, 10);
    // Without `claude agents`, a log that just changed can be of a program elsewhere.
    log("working", &server.home, 0);
    log("deleted", &gone, 10);
    let open = |body: Value| {
        let (status, body) = server.post("/api/open-session", body);
        assert_eq!(status, 200, "{body}");
        body["terminal"].as_str().unwrap().to_string()
    };
    let shell = |of: &str| open(json!({ "tool": "shell", "session": of }));
    let resume = |of: &str| open(json!({ "resume": true, "session": of }));
    let first = shell("here");
    let claude = resume("ended");
    let busy = resume("working");
    let folderless = shell("deleted");
    let codex = open(json!({ "tool": "codex", "session": "here", "prompt": "my secret" }));
    let closed = shell("here");
    let exits = shell("here");

    let pane = |id: &str, terminal: Value| json!({ "id": id, "terminal": terminal });
    let split = |dir: &str, a: Value, b: Value| json!({ "dir": dir, "ratio": 0.3, "a": a, "b": b });
    let grouped = |busy: Value| {
        let right = split("column", pane("2", json!(claude)), pane("3", busy));
        split("row", pane("1", json!(first)), right)
    };
    let roots = [
        grouped(json!(busy)),
        pane("4", json!(folderless)),
        pane("5", json!(codex)),
        split("row", pane("6", json!(closed)), pane("7", json!(exits))),
    ];
    let named = roots.iter().enumerate();
    let named = named.map(|(n, root)| json!({ "id": format!("t{n}"), "name": "x", "root": root }));
    let layout = json!({ "rev": 0, "tabs": named.collect::<Vec<_>>() });
    assert_eq!(server.post("/api/layout", layout).0, 200);
    assert_eq!(tabs(&server), roots);

    assert_eq!(server.close(&closed), 200);
    server.terminal = exits;
    let mut socket = server.attach().await;
    send_line(&mut socket, "exit").await;
    read_text(&mut socket, "exit 0").await;
    let file = saved(&server, &[&first, &claude, &busy, &folderless, &codex]).await;
    // Nothing else is kept: the rest can hold secrets.
    let kept: Vec<Value> = serde_json::from_str(&file).unwrap();
    let one = |id: &str, tool: &str, cwd: &Path, session: Option<&str>| json!({ "id": id, "tool": tool, "cwd": cwd, "session": session });
    let home = fs::canonicalize(&server.home).unwrap();
    let home = Path::new(home.to_str().unwrap().trim_start_matches(r"\\?\"));
    assert_eq!(
        kept,
        [
            one(&first, "shell", home, None),
            one(&claude, "claude", home, Some("ended")),
            one(&busy, "claude", home, Some("working")),
            one(&folderless, "shell", &home.join("gone"), None),
            one(&codex, "codex", home, None),
        ]
    );

    // A killed server can leave a program for a moment, which holds the folder.
    server.process.kill().unwrap();
    while fs::remove_dir(&gone).is_err() {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    server.restart(&env);
    // What could not be opened again keeps its place, empty. What had ended has none.
    let empty = Value::Null;
    let back = [
        grouped(empty.clone()),
        pane("4", empty.clone()),
        pane("5", empty),
    ];
    assert_eq!(tabs(&server), back);

    server.terminal = claude.clone();
    let mut socket = server.attach().await;
    let ran = read_until(&mut socket, "--resume ended").await;
    assert!(ran.contains("ran"), "{ran}");
    server.terminal = first.clone();
    let mut socket = server.attach().await;
    let folder = server.home.file_name().unwrap().to_str().unwrap();
    send_line(&mut socket, if cfg!(windows) { "cd" } else { "pwd" }).await;
    read_until(&mut socket, folder).await;

    // And once more, from what the second server saved.
    saved(&server, &[&first, &claude]).await;
    server.restart(&env);
    server.terminal = first.clone();
    let runs = |path: &str| {
        let answer = get(server.port, path, &server.cookie);
        let (_, body) = answer.split_once("\r\n\r\n").unwrap();
        serde_json::from_str::<Value>(body).unwrap()
    };
    let ids = |body: &Value| {
        let ids = body["sessions"].as_array().unwrap().iter();
        let mut ids: Vec<_> = ids.map(|s| s["id"].as_str().unwrap().to_string()).collect();
        ids.sort();
        ids
    };
    // A page that opens gets the sessions of the panes, and does not wait for the others.
    let early = runs("/api/runs?first");
    assert_eq!(ids(&early), ["ended", &format!("terminal-{first}")]);
    assert_eq!(
        (&early["partial"], &early["viewed"]),
        (&json!(true), &json!(false))
    );
    let roots = early["layout"]["tabs"].as_array().unwrap().iter();
    assert!(roots.map(|tab| &tab["root"]).eq(&back));
    // The desktop app asks without that, and always gets all.
    let all = runs("/api/runs");
    assert!(ids(&all).contains(&"here".into()));
    assert!(all.get("partial").is_none() && all.get("viewed").is_none());
    assert_eq!(tabs(&server), back);
    server.attach().await;
    let late = runs("/api/runs?first");
    assert_eq!(ids(&late), ids(&all));
    assert_eq!(
        (&late["partial"], &late["viewed"]),
        (&json!(false), &json!(true))
    );
}

/// The steps of flows/run.mjs, from the summary that it writes in the folder of the dashboard.
#[tokio::test]
async fn the_steps_of_a_flow_run_are_sub_agents_of_its_parent() {
    let server = Server::start_as(Path::new(env!("CARGO_BIN_EXE_agent-dashboard-rs")), None);
    let logs = server.home.join(".claude/projects/proj");
    let line = json!({ "type": "user", "cwd": server.home, "timestamp": "2026-01-01T00:00:00.000Z", "message": { "content": "step" } });
    for id in ["kid", "orphan"] {
        fs::write(logs.join(format!("{id}.jsonl")), line.to_string()).unwrap();
    }
    let data = if cfg!(windows) { "" } else { ".local/state" };
    let runs = server.home.join(data).join("agent-dashboard/flows");
    let write = |run: &str, parent: &str, child: &str| {
        let calls = runs.join(run).join("calls");
        fs::create_dir_all(&calls).unwrap();
        fs::write(calls.join("01-plan.prompt.txt"), "the prompt").unwrap();
        fs::write(calls.join("01-plan.output.txt"), "the report").unwrap();
        let summary = json!({ "parentSessionId": parent, "finished": null, "calls": [
            { "call": "01-plan", "tool": "claude", "model": "haiku", "status": "running", "sessionId": child, "started": 1.0e12 },
            { "call": "../../x", "tool": "claude", "status": "ok" },
        ] });
        let file = runs.join(run).join("summary.json");
        fs::write(file, summary.to_string()).unwrap();
    };
    write("r1", "here", "kid");
    write("r2", "nobody", "orphan");
    let read = |path: &str| {
        let answer = get(server.port, path, &server.cookie);
        let (_, body) = answer.split_once("\r\n\r\n").unwrap();
        serde_json::from_str::<Value>(body).unwrap()
    };
    let body = read("/api/runs");
    let mut ids: Vec<_> = body["sessions"].as_array().unwrap().iter().collect();
    ids.sort_by_key(|s| s["id"].as_str());
    assert_eq!(
        ids.iter().map(|s| &s["id"]).collect::<Vec<_>>(),
        ["here", "orphan"]
    );
    let agents = ids[0]["agents"].as_array().unwrap();
    assert_eq!(agents.len(), 1);
    assert_eq!(
        (&agents[0]["id"], &agents[0]["description"]),
        (&json!("flow-r1-01-plan"), &json!("plan · claude · running"))
    );
    assert_eq!(
        (&ids[0]["status"], &agents[0]["status"]),
        (&json!("active"), &json!("running"))
    );
    let run = read("/api/run?session=here&id=flow-r1-01-plan");
    assert_eq!(
        (&run["prompt"], &run["report"]),
        (&json!("the prompt"), &json!("the report"))
    );
    let history = read("/api/history?session=here&agent=flow-r1-01-plan");
    assert!(history["steps"].is_array(), "{history}");
}

/// Silent clients keep their place only until the second ping.
#[cfg(windows)]
#[tokio::test]
async fn limits_terminal_clients_and_drops_silent_ones() {
    let server = Server::start();
    let good = format!("http://127.0.0.1:{}", server.port);
    let mut silent = Vec::new();
    for _ in 0..8 {
        silent.push(server.attach().await);
    }
    assert_eq!(
        status(server.connect(&server.token, Some(&good)).await),
        503
    );
    let mut heard = silent.pop().unwrap();
    let began = Instant::now();
    let answering = tokio::spawn(async move {
        while began.elapsed() < Duration::from_secs(40) {
            let wait = Duration::from_secs(1);
            // Reading also answers the pings.
            if let Ok(message) = tokio::time::timeout(wait, heard.next()).await {
                message.unwrap().unwrap();
            }
        }
        heard
    });
    tokio::time::sleep(Duration::from_secs(33)).await;
    let mut again = Vec::new();
    for _ in 0..7 {
        again.push(server.attach().await);
    }
    // The one that answered still has its place.
    assert_eq!(
        status(server.connect(&server.token, Some(&good)).await),
        503
    );
    let mut heard = answering.await.unwrap();
    send_line(&mut heard, "echo still-^here").await;
    read_until(&mut heard, "still-here").await;
}

/// portable-pty asks for a bare "conpty.dll", so a planted one in the current folder is the danger.
#[cfg(windows)]
#[tokio::test]
async fn starts_a_terminal_only_with_its_own_conpty() {
    let built = Path::new(env!("CARGO_BIN_EXE_agent-dashboard-rs"));
    let dir = std::env::temp_dir().join(format!("conpty-{}", std::process::id()));
    let (install, project) = (dir.join("install"), dir.join("project"));
    fs::create_dir_all(&install).unwrap();
    fs::create_dir_all(&project).unwrap();
    let program = install.join("dashboard.exe");
    fs::copy(built, &program).unwrap();
    // A real library, so that Windows would load it.
    let system = PathBuf::from(std::env::var("SystemRoot").unwrap()).join("System32");
    for name in ["conpty.dll", "OpenConsole.exe"] {
        fs::copy(built.with_file_name(name), install.join(name)).unwrap();
        fs::copy(system.join("version.dll"), project.join(name)).unwrap();
    }
    let loaded = |server: &Server| {
        let script = format!(
            "(Get-Process -Id {}).Modules | Where-Object ModuleName -eq 'conpty.dll' | ForEach-Object FileName",
            server.process.id()
        );
        let output = Command::new("powershell.exe")
            .args(["-NoProfile", "-Command", &script])
            .output()
            .unwrap();
        String::from_utf8(output.stdout).unwrap().trim().to_string()
    };
    {
        let mut server = Server::start_as(&program, Some(&project));
        server.terminal = server.open().unwrap();
        let mut socket = server.attach().await;
        send_line(&mut socket, "echo own-^conpty").await;
        read_until(&mut socket, "own-conpty").await;
        let own = fs::canonicalize(install.join("conpty.dll")).unwrap();
        assert_eq!(fs::canonicalize(loaded(&server)).unwrap(), own);
        assert!(fs::write(install.join("OpenConsole.exe"), "x").is_err());
    }
    for name in ["conpty.dll", "OpenConsole.exe"] {
        let file = install.join(name);
        let real = fs::read(&file).unwrap();
        let mut changed = real.clone();
        *changed.last_mut().unwrap() ^= 1;
        for bad in [Some(changed), None] {
            match &bad {
                Some(bytes) => fs::write(&file, bytes).unwrap(),
                None => fs::remove_file(&file).unwrap(),
            }
            let server = Server::start_as(&program, Some(&project));
            assert_eq!(server.open(), Err(500), "{name}");
            assert_eq!(loaded(&server), "", "{name}");
        }
        fs::write(&file, real).unwrap();
    }
    fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn token_differs_per_start() {
    assert_ne!(Server::start().token, Server::start().token);
}

#[cfg(windows)]
#[tokio::test]
async fn reattach_replays_output_and_keeps_the_same_process() {
    let server = Server::start();
    let mut first = server.attach().await;
    // The caret keeps the typed line different from the printed one.
    send_line(&mut first, "set PROBE=kept& echo before-^detach").await;
    read_until(&mut first, "before-detach").await;
    drop(first);

    let mut second = server.attach().await;
    read_until(&mut second, "before-detach").await;
    send_line(&mut second, "echo value-%PROBE%").await;
    read_until(&mut second, "value-kept").await;
}

#[cfg(windows)]
#[tokio::test]
async fn resize_reaches_the_child() {
    let server = Server::start();
    let mut socket = server.attach().await;
    for cols in [101, 63] {
        socket
            .send(Message::text(format!("resize {cols} 33")))
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(300)).await;
        send_line(&mut socket, "mode con").await;
        let seen = read_until(&mut socket, &format!(" {cols}")).await;
        assert!(seen.contains("33"), "{seen:?}");
    }
}

#[cfg(windows)]
#[tokio::test]
async fn child_does_not_see_variables_meant_for_others() {
    let server = Server::start();
    let mut socket = server.attach().await;
    send_line(
        &mut socket,
        "echo [%CLAUDECODE%][%CLAUDE_CODE_CHILD_SESSION%][%PORT%][%CLAUDE_CODE_USE_BEDROCK%]e^nd",
    )
    .await;
    // cmd leaves the name of an unset variable as it is.
    let seen = "[%CLAUDECODE%][%CLAUDE_CODE_CHILD_SESSION%][%PORT%][kept]end";
    read_until(&mut socket, seen).await;
}

/// The ConPTY of Windows 10 gives the Shift In character (0x0F) a cell of its own. claude sends one
/// before its first output after a pause, so the cursor was off by one and a typed space got lost.
#[cfg(windows)]
#[tokio::test]
async fn shift_in_takes_no_cell() {
    let server = Server::start();
    let mut socket = server.attach().await;
    send_line(
        &mut socket,
        r#"powershell -NoProfile -Command "[Console]::Write([char]15 + 'after' + '-si')""#,
    )
    .await;
    let seen = read_until(&mut socket, "after-si").await;
    assert!(!seen.contains('\u{263c}'), "{seen:?}");
}

/// Starts a program that is not attached to the terminal. Tells whether it runs.
#[cfg(windows)]
async fn start_apart(socket: &mut Socket) -> impl Fn() -> bool + use<> {
    send_line(
        socket,
        r#"powershell -NoProfile -Command "'pid' + '=' + (Start-Process ping '-n 30 127.0.0.1' -WindowStyle Hidden -PassThru).Id + ';'""#,
    )
    .await;
    let mut seen = read_until(socket, "pid=").await;
    if !seen.split("pid=").nth(1).unwrap().contains(';') {
        seen += &read_until(socket, ";").await;
    }
    let pid = seen
        .split("pid=")
        .nth(1)
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();
    let filter = format!("PID eq {pid}");
    let running = move || {
        let output = Command::new("tasklist")
            .args(["/NH", "/FI", &filter])
            .output()
            .unwrap();
        String::from_utf8_lossy(&output.stdout)
            .to_lowercase()
            .contains("ping.exe")
    };
    assert!(running());
    running
}

/// Closing the pseudo console ends only the processes attached to it, so start one that is not.
#[cfg(windows)]
#[tokio::test]
async fn force_killed_server_leaves_no_process() {
    let mut server = Server::start();
    let mut socket = server.attach().await;
    let running = start_apart(&mut socket).await;

    server.process.kill().unwrap();
    server.process.wait().unwrap();
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(!running());
}

async fn read_text(socket: &mut Socket, wanted: &str) {
    let found = tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            if let Message::Text(text) = socket.next().await.unwrap().unwrap()
                && text.as_str() == wanted
            {
                return;
            }
        }
    });
    assert!(found.await.is_ok(), "no {wanted:?}");
}

async fn resize(socket: &mut Socket, cols: u16, rows: u16) {
    let text = format!("resize {cols} {rows}");
    socket.send(Message::text(text)).await.unwrap();
}

#[cfg(windows)]
#[tokio::test]
async fn the_terminal_has_the_size_of_who_typed_last() {
    let server = Server::start();
    let mut desk = server.attach().await;
    send_line(&mut desk, "echo rea^dy").await;
    read_until(&mut desk, "ready").await;
    resize(&mut desk, 120, 40).await;
    read_text(&mut desk, "size 120 40").await;
    let mut phone = server.attach().await;
    read_text(&mut phone, "live 120 40").await;
    resize(&mut phone, 50, 30).await;
    read_text(&mut desk, "size 50 30").await;
    send_line(&mut desk, "rem").await;
    read_text(&mut phone, "size 120 40").await;
}

#[cfg(windows)]
#[tokio::test]
async fn ctrl_c_stops_a_command() {
    let server = Server::start();
    let mut socket = server.attach().await;
    send_line(&mut socket, "ping -n 60 127.0.0.1").await;
    read_until(&mut socket, "TTL=").await;
    socket.send(Message::binary(vec![3u8])).await.unwrap();
    send_line(&mut socket, "echo stop^ped").await;
    read_until(&mut socket, "stopped").await;
}

#[cfg(windows)]
#[tokio::test]
async fn owns_several_terminals_and_lists_them() {
    let mut server = Server::start();
    let first = server.terminal.clone();
    let mut one = server.attach().await;
    send_line(&mut one, "set WHO=first").await;
    server.terminal = server.open().unwrap();
    let mut two = server.attach().await;
    send_line(&mut two, "echo who-%WHO%").await;
    read_until(&mut two, "who-%WHO%").await;
    let shown = |server: &Server| -> Vec<Value> {
        let sessions = server.sessions().into_iter();
        sessions
            .filter(|s| s["terminal"]["tool"] == "claude")
            .collect()
    };
    assert_eq!(shown(&server).len(), 2);
    send_line(&mut two, "exit 7").await;
    read_text(&mut two, "exit 7").await;
    let rows = shown(&server);
    let ended = rows
        .iter()
        .find(|s| s["terminal"]["id"] == *server.terminal);
    let (ended, running) = (
        ended.unwrap(),
        rows.iter().find(|s| s["terminal"]["id"] == *first),
    );
    assert_eq!(
        (&ended["terminal"]["exited"], &ended["status"]),
        (&json!(7), &json!("idle"))
    );
    assert_eq!(running.unwrap()["terminal"]["exited"], Value::Null);

    // 1 runs, so 15 more may.
    for _ in 0..15 {
        server.open().unwrap();
    }
    assert_eq!(server.open(), Err(500));
}

/// dash runs in a terminal of the server, because a test has none of its own.
#[cfg(windows)]
#[tokio::test]
async fn dash_shares_a_session_that_outlives_it() {
    let mut server = Server::start();
    let mut outer = server.attach().await;
    let outer_id = server.terminal.clone();
    let inner = |server: &Server| {
        let sessions = server.sessions().into_iter();
        let mut ids = sessions.filter_map(|s| {
            let t = &s["terminal"];
            let ours = t["exited"].is_null() && t["id"].is_string() && t["id"] != *outer_id;
            ours.then(|| t["id"].as_str().unwrap().to_string())
        });
        ids.next()
    };
    let dash = env!("CARGO_BIN_EXE_dash");
    resize(&mut outer, 97, 31).await;
    send_line(
        &mut outer,
        &format!("set PORT={}& set PROBE=mine", server.port),
    )
    .await;
    send_line(&mut outer, &format!("\"{dash}\" claude some args")).await;
    // Its environment and size come along, and both sides can type.
    let mut id = None;
    for _ in 0..50 {
        id = inner(&server);
        if id.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    server.terminal = id.expect("dash started nothing");
    let mut page = server.attach().await;
    send_line(&mut outer, "echo out-%PROBE%-\u{e9}").await;
    read_until(&mut page, "out-mine-\u{e9}").await;
    send_line(&mut page, "echo pa^ge").await;
    read_until(&mut outer, "page").await;
    send_line(&mut outer, "mode con").await;
    let size = read_until(&mut page, " 97").await;
    assert!(size.contains("31"), "{size:?}");

    // The exit code comes back, and so does the outer terminal.
    send_line(&mut outer, "exit 5").await;
    read_text(&mut page, "exit 5").await;
    // The last thing dash writes, and the next prompt. What is typed before that is lost.
    let mut seen = read_until(&mut outer, "\u{1b}[?25h\u{1b}[0m").await;
    if !seen
        .split_off(seen.rfind("\u{1b}[?25h").unwrap())
        .contains('>')
    {
        read_until(&mut outer, ">").await;
    }
    send_line(&mut outer, "echo code-%ERRORLEVEL%").await;
    read_until(&mut outer, "code-5").await;

    // Killed, as when its tab is closed.
    send_line(&mut outer, &format!("\"{dash}\" claude")).await;
    let mut id = None;
    for _ in 0..50 {
        id = inner(&server);
        if id.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    server.terminal = id.unwrap();
    let mut page = server.attach().await;
    // The terminal of dash sets the size: a page does not change it.
    resize(&mut page, 55, 20).await;
    send_line(&mut page, "mode con").await;
    let size = read_until(&mut page, " 97").await;
    assert!(size.contains("31"), "{size:?}");
    send_line(&mut outer, "set KEPT=yes").await;
    let script = format!(
        "Get-CimInstance Win32_Process -Filter \"Name='dash.exe'\" | Where-Object {{ (Get-CimInstance Win32_Process -Filter \"ProcessId=$($_.ParentProcessId)\").ParentProcessId -eq {} }} | ForEach-Object {{ Stop-Process -Id $_.ProcessId -Force; 'stopped' }}",
        server.process.id()
    );
    let output = Command::new("powershell.exe")
        .args(["-NoProfile", "-Command", &script])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "stopped");
    // With the terminal gone, the page sets the size again.
    read_text(&mut page, "dash 0").await;
    resize(&mut page, 55, 20).await;
    read_text(&mut page, "size 55 20").await;
    send_line(&mut page, "echo kept-%KEPT%").await;
    read_until(&mut page, "kept-yes").await;
}

#[cfg(windows)]
#[tokio::test]
async fn closes_a_session_with_all_it_started() {
    let mut server = Server::start();
    let mut socket = server.attach().await;
    let running = start_apart(&mut socket).await;
    let shell = server.open_tool("shell").unwrap();
    let kept = server.open().unwrap();
    assert_eq!(server.close("x"), 404);
    // A shell closes in the same way, and only that shell.
    let session = std::mem::replace(&mut server.terminal, shell.clone());
    let mut own = server.attach().await;
    let started = start_apart(&mut own).await;
    assert_eq!(server.close(&shell), 200);
    assert!(!started() && running());
    read_text(&mut own, "exit 0").await;
    assert_eq!(server.close(&shell), 404);
    server.terminal = session;
    // Its log looks as if it and a sub-agent work.
    let rows = server.sessions();
    let id = rows
        .iter()
        .find(|s| s["terminal"]["id"] == *server.terminal);
    let id = id.unwrap()["id"].as_str().unwrap();
    let line = json!({ "type": "user", "cwd": server.home, "timestamp": "2026-01-01T00:00:00.000Z", "message": { "content": "go" } }).to_string();
    let logs = server.home.join(".claude/projects/proj");
    fs::create_dir_all(logs.join(id).join("subagents")).unwrap();
    fs::write(logs.join(id).join("subagents/agent-a.jsonl"), &line).unwrap();
    fs::write(logs.join(format!("{id}.jsonl")), &line).unwrap();
    let state = |server: &Server| {
        let rows = server.sessions();
        let s = rows.iter().find(|s| s["id"] == id).unwrap();
        json!([s["status"], s["agents"][0]["status"]])
    };
    assert_eq!(state(&server), json!(["active", "running"]));
    assert_eq!(server.close(&server.terminal), 200);
    assert!(!running());
    read_text(&mut socket, "exit 0").await;
    assert_eq!(server.close(&server.terminal), 404);
    assert_eq!(state(&server), json!(["idle", "stopped"]));
    let rows = server.sessions();
    let row = |id: &str| rows.iter().find(|s| s["terminal"]["id"] == id).unwrap();
    let closed = row(&server.terminal);
    assert_eq!(
        (&closed["status"], &closed["terminal"]["exited"]),
        (&json!("idle"), &json!(0))
    );
    assert_eq!(row(&shell)["terminal"]["exited"], 0);
    assert_eq!(row(&kept)["terminal"]["exited"], Value::Null);
    server.terminal = kept;
    let mut socket = server.attach().await;
    send_line(&mut socket, "echo al^ive").await;
    read_until(&mut socket, "alive").await;
}

/// The shell is cmd.exe in a terminal of the server.
#[cfg(windows)]
#[tokio::test]
async fn dash_ends_its_shell_only_when_the_session_is_closed_in_the_page() {
    let server = Server::start();
    let outer_id = server.terminal.clone();
    let mut outer = server.attach().await;
    let dash = env!("CARGO_BIN_EXE_dash");
    let wrapper = server.home.join("wrapper.cmd");
    fs::write(&wrapper, format!("@\"{dash}\" %*\r\n")).unwrap();
    send_line(&mut outer, &format!("set PORT={}", server.port)).await;
    // Alone, so that cmd.exe /c, which runs one command, is the parent. That is not where the user types.
    let once = format!("cmd /d /c \"{}\" claude", wrapper.display());
    for (command, ends) in [(once, false), (format!("\"{dash}\" claude"), true)] {
        send_line(&mut outer, &command).await;
        let mut inner = None;
        for _ in 0..50 {
            let sessions = server.sessions().into_iter();
            let mut ids = sessions.filter(|s| {
                let t = &s["terminal"];
                t["exited"].is_null() && t["id"].is_string() && t["id"] != *outer_id
            });
            inner = ids.next();
            if inner.is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let inner = inner.expect("dash started nothing");
        assert_eq!(inner["terminal"]["dash"], true);
        assert_eq!(server.close(inner["terminal"]["id"].as_str().unwrap()), 200);
        if ends {
            read_text(&mut outer, "exit 0").await;
        } else {
            read_until(&mut outer, "stays open").await;
            tokio::time::sleep(Duration::from_millis(500)).await;
            send_line(&mut outer, "echo code-%ERRORLEVEL%").await;
            read_until(&mut outer, "code-0").await;
        }
    }
}

/// As when `claude` is typed in a shell of the dashboard, and its function in the profile starts dash.
#[cfg(windows)]
#[tokio::test]
async fn an_agent_typed_in_a_shell_has_its_pane_until_it_ends() {
    let mut server = Server::start_as(Path::new(env!("CARGO_BIN_EXE_agent-dashboard-rs")), None);
    let id = "0199aaaa-bbbb-7ccc-8ddd-eeeeeeeeeeee";
    let (shell, other) = (
        server.open_tool("shell").unwrap(),
        server.open_tool("shell").unwrap(),
    );
    let pane = json!({ "id": "1", "terminal": shell });
    let layout = json!({ "rev": 0, "tabs": [{ "id": "t", "name": "x", "root": pane }] });
    assert_eq!(server.post("/api/layout", layout).0, 200);
    let start = format!(
        "set PORT={}& \"{}\" codex resume {id}",
        server.port,
        env!("CARGO_BIN_EXE_dash")
    );
    // The terminals in the list, without the other shell.
    let listed = |server: &Server| {
        let rows = server.sessions().into_iter();
        let terminals = rows.map(|mut s| s["terminal"].take());
        let mut terminals = terminals.filter(|t| t["id"].is_string() && t["id"] != *other);
        let first = terminals.next().unwrap();
        assert_eq!(terminals.next(), None);
        first
    };
    server.terminal = shell.clone();
    let mut outer = server.attach().await;
    for closed in [false, true] {
        assert_eq!(listed(&server)["id"], *shell);
        send_line(&mut outer, &start).await;
        read_text(&mut outer, "agent").await;
        // One entry for both, in the pane of the shell. The page sets the size.
        let agent = listed(&server);
        assert_eq!(
            [&agent["tool"], &agent["shell"], &agent["dash"]],
            [&json!("codex"), &json!(shell), &json!(false)]
        );
        assert_eq!(tabs(&server), [pane.clone()]);
        let agent = agent["id"].as_str().unwrap().to_string();
        server.terminal = agent.clone();
        let mut page = server.attach().await;
        let cols = if closed { 91 } else { 77 };
        resize(&mut page, cols, 20).await;
        read_text(&mut outer, &format!("size {cols} 20")).await;
        send_line(&mut page, "mode con").await;
        read_until(&mut page, &format!(" {cols}")).await;
        if closed {
            assert_eq!(server.close(&agent), 200);
        } else {
            send_line(&mut page, "exit").await;
        }
        read_text(&mut page, "exit 0").await;
        assert_eq!(listed(&server)["id"], *shell);
        // The shell still runs, also after the button in the page.
        read_until(&mut outer, "\u{1b}[?25h\u{1b}[0m").await;
        tokio::time::sleep(Duration::from_millis(500)).await;
        send_line(&mut outer, "echo ba^ck").await;
        read_until(&mut outer, "back").await;
    }

    send_line(&mut outer, &start).await;
    read_text(&mut outer, "agent").await;
    let agent = listed(&server)["id"].as_str().unwrap().to_string();
    saved(&server, &[&shell, &other, &agent]).await;
    server.restart(&[]);
    let again = listed(&server);
    assert_eq!(
        [&again["id"], &again["shell"]],
        [&json!(agent), &json!(shell)]
    );
    assert_eq!(tabs(&server), [pane]);
    assert_eq!(server.close(&agent), 200);
    assert_eq!(listed(&server)["id"], *shell);
}

#[cfg(windows)]
#[tokio::test]
async fn dash_runs_the_program_itself_without_a_server() {
    let server = Server::start();
    let bin = server.home.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let cmd = PathBuf::from(std::env::var("ComSpec").unwrap());
    fs::copy(cmd, bin.join("claude.exe")).unwrap();
    let run = Command::new(env!("CARGO_BIN_EXE_dash"))
        .args(["claude", "/D", "/C", "exit 9"])
        .env("PATH", &bin)
        .env("LOCALAPPDATA", &server.home)
        .output()
        .unwrap();
    assert_eq!(run.status.code(), Some(9));
    let run = Command::new(env!("CARGO_BIN_EXE_dash"))
        .arg("cmd")
        .output()
        .unwrap();
    assert_eq!(run.status.code(), Some(2));
}

const HOST: &str = "pc.tail1234.ts.net";
const USER: &str = "me@example.com";
const REMOTE: [(&str, &str); 2] = [
    ("AGENT_DASHBOARD_REMOTE_HOST", HOST),
    ("AGENT_DASHBOARD_REMOTE_USER", USER),
];

/// Runs the program again, as the user does on this computer.
fn on_pc(server: &Server, args: &[&str]) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_agent-dashboard-rs"))
        .args(args)
        .env("PORT", server.port.to_string())
        .env("LOCALAPPDATA", &server.home)
        .env("HOME", &server.home)
        .envs(REMOTE)
        .output()
        .unwrap();
    assert!(output.status.success(), "{args:?}: {output:?}");
    String::from_utf8(output.stdout).unwrap()
}

/// The path of a new link for a remote device.
fn remote_link(server: &Server) -> String {
    let link = on_pc(server, &["--remote-link"]);
    let path = link.trim().strip_prefix(&format!("https://{HOST}"));
    path.unwrap().to_string()
}

/// The headers that `tailscale serve` sends. It passes on the Host of the client.
fn served(host: &str, user: Option<&str>, cookie: &str) -> Vec<(&'static str, String)> {
    let mut headers = vec![
        ("host", host.to_string()),
        ("cookie", cookie.to_string()),
        ("x-forwarded-host", host.to_string()),
        ("x-forwarded-proto", "https".into()),
        ("x-forwarded-for", "100.64.0.2".into()),
    ];
    headers.extend(user.map(|user| ("tailscale-user-login", user.to_string())));
    headers
}

/// Sends the head of a request and, unless it is None, the body.
fn send_http(
    port: u16,
    request: &str,
    headers: &[(&str, String)],
    body: Option<&str>,
) -> TcpStream {
    let mut socket = TcpStream::connect(("127.0.0.1", port)).unwrap();
    let mut head = format!("{request} HTTP/1.1\r\nconnection: close\r\n");
    for (name, value) in headers {
        head += &format!("{name}: {value}\r\n");
    }
    socket.write_all((head + "\r\n").as_bytes()).unwrap();
    socket.write_all(body.unwrap_or("").as_bytes()).unwrap();
    socket
}

fn answer_of(mut socket: TcpStream) -> (u16, String) {
    let mut answer = String::new();
    socket.read_to_string(&mut answer).unwrap();
    (answer[9..12].parse().unwrap(), answer)
}

fn remote_get(server: &Server, path: &str, headers: &[(&str, String)]) -> (u16, String) {
    let request = format!("GET {path}");
    answer_of(send_http(server.port, &request, headers, Some("")))
}

/// Logs a device in and gives its cookie.
fn remote_login(server: &Server) -> String {
    let link = remote_link(server);
    let (status, answer) = remote_get(server, &link, &served(HOST, Some(USER), ""));
    assert_eq!(status, 302, "{answer}");
    let (_, cookie) = answer.split_once("set-cookie: ").unwrap();
    let (cookie, rules) = cookie.lines().next().unwrap().split_once("; ").unwrap();
    assert!(
        rules.starts_with("Secure; HttpOnly; SameSite=Strict; Path=/;"),
        "{rules}"
    );
    cookie.to_string()
}

/// The headers of a POST by the page, for a body of this length.
fn remote_post(
    server: &Server,
    cookie: &str,
    origin: &str,
    len: usize,
) -> Vec<(&'static str, String)> {
    let mut headers = served(HOST, Some(USER), cookie);
    headers.extend([
        ("origin", origin.to_string()),
        ("x-open-token", server.token.clone()),
        ("content-type", "application/json".into()),
        ("content-length", len.to_string()),
    ]);
    headers
}

async fn remote_socket(server: &Server, cookie: &str, origin: &str) -> Result<Socket, Error> {
    let address = format!(
        "ws://127.0.0.1:{}/ws?terminal={}",
        server.port, server.terminal
    );
    let mut request = address.into_client_request()?;
    let mut headers = served(HOST, Some(USER), cookie);
    headers.push(("origin", origin.into()));
    headers.push((
        "sec-websocket-protocol",
        format!("terminal, {}", server.token),
    ));
    for (name, value) in headers {
        request.headers_mut().insert(name, value.parse().unwrap());
    }
    connect_async(request).await.map(|(socket, _)| socket)
}

fn start_remote() -> Server {
    let program = Path::new(env!("CARGO_BIN_EXE_agent-dashboard-rs"));
    let mut server = Server::start_with(program, None, &REMOTE);
    server.terminal = server.open().unwrap();
    server
}

#[test]
fn refuses_remote_requests_of_others() {
    let server = start_remote();
    let (port, own) = (server.port, format!("127.0.0.1:{}", server.port));
    let device = remote_login(&server);
    let status = |path: &str, host: &str, user: Option<&str>, cookie: &str| {
        remote_get(&server, path, &served(host, user, cookie)).0
    };
    assert_eq!(status("/", HOST, Some(USER), &device), 200);

    // Also with a right login: a wrong name, a name of this computer, another user, and no user.
    for cookie in [&device, &server.cookie] {
        for host in ["other.tail1234.ts.net", "evil.example", &own, "localhost"] {
            assert_eq!(status("/", host, Some(USER), cookie), 403, "{host}");
        }
        for user in [None, Some(""), Some("you@example.com")] {
            assert_eq!(status("/", HOST, user, cookie), 403, "{user:?}");
            assert_eq!(status("/", &own, user, cookie), 403, "{user:?}");
        }
    }
    // Each header of a proxy alone makes a request remote.
    for name in ["x-forwarded-for", "forwarded", "tailscale-funnel-request"] {
        let headers = [
            ("host", own.clone()),
            ("cookie", server.cookie.clone()),
            (name, "x".into()),
        ];
        assert_eq!(remote_get(&server, "/", &headers).0, 403, "{name}");
    }
    // The name of the tailnet does not work without serve.
    let headers = [("host", HOST.to_string()), ("cookie", device.clone())];
    assert_eq!(remote_get(&server, "/", &headers).0, 403);

    // The logins do not work in place of each other.
    assert_eq!(status("/", HOST, Some(USER), &server.cookie), 401);
    assert_eq!(status("/api/runs", HOST, Some(USER), &server.cookie), 401);
    assert!(get(port, "/", &device).starts_with("HTTP/1.1 401 "));
    let forged = format!("{}{}", &device[..device.len() - 64], "0".repeat(64));
    assert_eq!(status("/", HOST, Some(USER), &forged), 401);

    // Nor do the links, which work once and only for the right user.
    let link = on_pc(&server, &["--link"]);
    let local = link.trim().strip_prefix(&format!("http://{own}")).unwrap();
    assert_eq!(status(local, HOST, Some(USER), ""), 401);
    let link = remote_link(&server);
    assert!(get(port, &link, "").starts_with("HTTP/1.1 401 "));
    assert_eq!(status(&link, HOST, Some("you@example.com"), ""), 403);
    assert_eq!(status(&link, HOST, Some(USER), ""), 302);
    assert_eq!(status(&link, HOST, Some(USER), ""), 401);

    // dash and the hook of claude are only for this computer. A 401 would mean that their own check was asked.
    for request in ["GET /ws/dash", "POST /hook/permission"] {
        let headers = served(HOST, Some(USER), &device);
        let refused = answer_of(send_http(port, request, &headers, Some("")));
        assert_eq!(refused.0, 403, "{request}");
    }
}

#[tokio::test]
async fn a_remote_device_works_until_it_is_revoked() {
    let server = start_remote();
    let (port, page) = (server.port, format!("https://{HOST}"));
    let (phone, tablet) = (remote_login(&server), remote_login(&server));
    let fetch =
        |path: &str, cookie: &str| remote_get(&server, path, &served(HOST, Some(USER), cookie));
    assert!(fetch("/", &phone).1.contains(&server.token));
    for path in ["/api/runs", "/api/skills"] {
        assert_eq!(fetch(path, &phone).0, 200, "{path}");
        let mut headers = served(HOST, Some(USER), &phone);
        headers.push(("origin", format!("http://{HOST}")));
        assert_eq!(remote_get(&server, path, &headers).0, 403, "{path}");
    }

    let body = json!({ "tool": "shell", "terminal": server.terminal }).to_string();
    let post = |origin: &str| {
        let headers = remote_post(&server, &phone, origin, body.len());
        // Refused before the body is read, so that is only sent if it is wanted.
        let sent = (origin == page).then_some(&*body);
        answer_of(send_http(port, "POST /api/open-session", &headers, sent)).0
    };
    let own = format!("http://127.0.0.1:{port}");
    for origin in [&own, &format!("http://{HOST}"), "https://evil.ts.net"] {
        assert_eq!(post(origin), 403, "{origin}");
        let refused = remote_socket(&server, &phone, origin).await;
        assert_eq!(status(refused), 403, "{origin}");
    }
    assert_eq!(post(&page), 200);
    // The page of this computer must not say that it is the remote one.
    let refused = server.connect(&server.token, Some(&page)).await;
    assert_eq!(status(refused), 403);

    let mut socket = remote_socket(&server, &phone, &page).await.unwrap();
    let mut kept = remote_socket(&server, &tablet, &page).await.unwrap();
    send_line(&mut socket, "echo hello").await;
    read_until(&mut socket, "hello").await;
    // Admitted before the device is revoked, but its body is not there yet.
    let headers = remote_post(&server, &phone, &page, body.len());
    let late = send_http(port, "POST /api/open-session", &headers, None);
    tokio::time::sleep(Duration::from_millis(300)).await;

    let id = |cookie: &str| cookie.split(['=', '.']).nth(1).unwrap().to_string();
    let listed = on_pc(&server, &["--remote-devices"]);
    assert!(
        listed.contains(&id(&phone)) && listed.contains(&id(&tablet)),
        "{listed}"
    );
    let terminals = || {
        get(port, "/api/runs", &server.cookie)
            .matches("\"terminal\":{")
            .count()
    };
    let before = terminals();
    on_pc(&server, &["--remote-revoke", &id(&phone)]);

    let cut = tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(Ok(_)) = socket.next().await {}
    });
    assert!(cut.await.is_ok(), "the terminal is still open");
    assert_eq!(answer_of(late).0, 401);
    assert_eq!(terminals(), before);
    assert_eq!(fetch("/", &phone).0, 401);
    assert_eq!(fetch("/api/runs", &phone).0, 401);
    assert_eq!(status(remote_socket(&server, &phone, &page).await), 401);
    let listed = on_pc(&server, &["--remote-devices"]);
    assert!(!listed.contains(&id(&phone)), "{listed}");

    // The others stay.
    send_line(&mut kept, "echo still").await;
    read_until(&mut kept, "still").await;
    assert_eq!(fetch("/", &tablet).0, 200);
    assert!(get(port, "/", &server.cookie).starts_with("HTTP/1.1 200 "));
}

#[test]
fn remote_access_is_off_unless_both_settings_are_right() {
    let program = Path::new(env!("CARGO_BIN_EXE_agent-dashboard-rs"));
    let [host, user] = REMOTE;
    for env in [
        vec![],
        vec![host],
        vec![user],
        vec![(host.0, "pc.example.com"), user],
        vec![(host.0, ".ts.net"), user],
    ] {
        let server = Server::start_with(program, None, &env);
        let link = remote_link(&server);
        let refused = remote_get(&server, &link, &served(HOST, Some(USER), ""));
        assert_eq!(refused.0, 403, "{env:?}");
        assert!(get(server.port, "/", &server.cookie).starts_with("HTTP/1.1 200 "));
    }
}

/// Stands in for `tailscale`: answers from files, and writes down each command that changes something.
struct FakeTailscale(PathBuf);

impl Drop for FakeTailscale {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

impl FakeTailscale {
    fn new(name: &str) -> (Self, String) {
        let folder = std::env::temp_dir().join(format!("tailscale-{name}-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        #[cfg(windows)]
        let (file, start, script) = (
            "fake.cmd",
            vec![r"C:\Windows\System32\cmd.exe", "/D", "/Q", "/C"],
            "@cd /d \"%~dp0\"\r\n\
            @if exist slow ping -n 60 127.0.0.1 >nul\r\n\
            @if \"%1\"==\"status\" (type status.json & exit /b 0)\r\n\
            @if \"%2\"==\"status\" (type serve.json & exit /b 0)\r\n\
            @echo %*>>calls\r\n\
            @if exist ask.txt (type ask.txt & ping -n 60 127.0.0.1 >nul)\r\n\
            @if exist denied (echo Access denied: serve config denied 1>&2 & exit /b 1)\r\n\
            @if \"%2\"==\"--bg\" (copy /y on.json serve.json >nul) else (copy /y off.json serve.json >nul)\r\n",
        );
        #[cfg(target_os = "linux")]
        let (file, start, script) = (
            "fake.sh",
            vec!["/bin/sh"],
            "PATH=/usr/bin:/bin; cd \"$(dirname \"$0\")\"\n\
            if [ -e slow ]; then exec sleep 60; fi\n\
            if [ \"$1\" = status ]; then exec cat status.json; fi\n\
            if [ \"$2\" = status ]; then exec cat serve.json; fi\n\
            echo \"$*\" >> calls\n\
            if [ -e ask.txt ]; then cat ask.txt; exec sleep 60; fi\n\
            if [ -e denied ]; then echo 'Access denied: serve config denied' >&2; exit 1; fi\n\
            if [ \"$2\" = --bg ]; then cp on.json serve.json; else cp off.json serve.json; fi\n",
        );
        let mut command: Vec<String> = start.into_iter().map(Into::into).collect();
        command.push(folder.join(file).to_str().unwrap().into());
        let fake = Self(folder);
        fake.write(file, script);
        fake.write("off.json", "{}");
        fake.write("serve.json", "{}");
        let status = json!({
            "BackendState": "Running",
            "Self": { "DNSName": format!("{HOST}."), "OS": "windows", "UserID": 7, "TailscaleIPs": ["100.64.0.1"] },
            "User": { "7": { "LoginName": USER } },
            "Peer": {
                "a": { "DNSName": "phone.tail1234.ts.net.", "OS": "iOS", "TailscaleIPs": ["100.64.0.2"] },
                "b": { "DNSName": "laptop.tail1234.ts.net.", "OS": "linux", "UserID": 7, "Online": true, "TailscaleIPs": ["100.64.0.3"] },
            },
        });
        fake.write("status.json", &status.to_string());
        (fake, json!(command).to_string())
    }

    fn write(&self, name: &str, text: &str) {
        fs::write(self.0.join(name), text).unwrap();
    }

    fn calls(&self) -> Vec<String> {
        let text = fs::read_to_string(self.0.join("calls")).unwrap_or_default();
        text.lines().map(|line| line.trim().to_string()).collect()
    }
}

fn serving(port: u16) -> String {
    let web = json!({ "Handlers": { "/": { "Proxy": format!("http://127.0.0.1:{port}") } } });
    json!({ "TCP": { "443": { "HTTPS": true } }, "Web": { format!("{HOST}:443"): web } })
        .to_string()
}

/// The server with a fake `tailscale`, and with the token of the Tailscale page in place of the other one.
fn start_tailscale(name: &str) -> (Server, FakeTailscale) {
    start_tailscale_with(name, &REMOTE)
}

fn start_tailscale_with(name: &str, env: &[(&str, &str)]) -> (Server, FakeTailscale) {
    let (fake, command) = FakeTailscale::new(name);
    let env = [env, &[("TAILSCALE_CMD", &*command)]].concat();
    let program = Path::new(env!("CARGO_BIN_EXE_agent-dashboard-rs"));
    let mut server = Server::start_with(program, None, &env);
    fake.write("on.json", &serving(server.port));
    server.terminal = server.open().unwrap();
    let page = get(server.port, "/tailscale", &server.cookie);
    let (_, token) = page.split_once("name=\"open-token\" content=\"").unwrap();
    server.token = token[..64].into();
    (server, fake)
}

fn body_of(answer: &str) -> Value {
    serde_json::from_str(answer.split_once("\r\n\r\n").unwrap().1).unwrap()
}

#[test]
fn turns_serve_on_and_off_but_leaves_other_uses_alone() {
    let (server, fake) = start_tailscale("serve");
    let serve = |on: bool| server.post("/api/tailscale/serve", json!({ "on": on }));
    let state = || body_of(&get(server.port, "/api/tailscale", &server.cookie));
    let on = format!("serve --bg {}", server.port);

    let first = state();
    assert_eq!(
        (&first["serve"]["on"], &first["host"]),
        (&json!(false), &json!(HOST)),
        "{first}"
    );
    assert_eq!(
        (&first["user"], &first["remote"]),
        (&json!(USER), &json!(false))
    );
    assert_eq!(serve(true).0, 200);
    assert_eq!(state()["serve"], json!({ "on": true, "blocked": null }));
    // Nothing to do.
    assert_eq!(serve(true).0, 200);
    assert_eq!(fake.calls(), [on.as_str()]);

    fake.write("denied", "");
    let (status, body) = serve(false);
    let command = if cfg!(windows) {
        "tailscale serve --https=443 off"
    } else {
        "sudo tailscale set --operator=$USER"
    };
    assert_eq!((status, &body["command"]), (403, &json!(command)), "{body}");
    fs::remove_file(fake.0.join("denied")).unwrap();
    assert_eq!(serve(false).0, 200);
    let off = "serve --https=443 off";
    assert_eq!(fake.calls(), [&on, off, off]);

    // Another program has port 443.
    fake.write("serve.json", &serving(1));
    for (on, wanted) in [(true, 409), (false, 200)] {
        assert_eq!(serve(on).0, wanted);
    }
    assert_eq!(
        server
            .post("/api/tailscale/serve", json!({ "on": "yes; x" }))
            .0,
        400
    );
    assert_eq!(fake.calls().len(), 3);
}

#[tokio::test]
async fn remote_access_turns_on_and_off_without_a_restart() {
    let (mut server, fake) = start_tailscale_with("access", &[]);
    let (port, page) = (server.port, format!("https://{HOST}"));
    let sessions = get(port, "/", &server.cookie);
    let (_, sessions) = sessions
        .split_once("name=\"open-token\" content=\"")
        .unwrap();
    let state = || body_of(&get(port, "/api/tailscale", &server.cookie));
    let set = |body: Value| server.post("/api/tailscale/serve", body);
    let saved = |server: &Server| {
        let folder = if cfg!(windows) {
            "agent-dashboard"
        } else {
            ".local/state/agent-dashboard"
        };
        server.home.join(folder).join("remote-access.json")
    };
    let visit = |cookie: &str| remote_get(&server, "/", &served(HOST, Some(USER), cookie)).0;
    assert_eq!(visit(""), 403);
    assert_eq!(server.post("/api/tailscale/link", json!({})).0, 409);

    // The tailnet does not have serve yet: the link comes at once, and nothing is let in.
    let link = "https://login.tailscale.com/f/serve?node=nAbc1CNTRL";
    fake.write(
        "ask.txt",
        &format!(
            "Serve is not enabled on your tailnet.\r\nTo enable, visit:\r\n\r\n         {link}\r\n"
        ),
    );
    let (status, answer) = set(json!({ "on": true }));
    assert_eq!((status, &answer["enable"]), (409, &json!(link)), "{answer}");
    assert!(visit("") == 403 && !saved(&server).exists());
    fs::remove_file(fake.0.join("ask.txt")).unwrap();

    // The name and the user come from Tailscale, whatever the request says.
    let (status, answer) =
        set(json!({ "on": true, "host": "x.ts.net", "user": "you@example.com" }));
    assert_eq!(status, 200, "{answer}");
    let now = state();
    assert_eq!(
        (
            &now["settingHost"],
            &now["settingRight"],
            &now["settingFromEnv"]
        ),
        (&json!(HOST), &json!(true), &json!(false)),
        "{now}"
    );
    assert_eq!(
        now["computers"],
        json!([{ "host": "laptop.tail1234.ts.net", "os": "linux", "online": true, "here": false }])
    );
    let new_device = || {
        let (_, answer) = server.post("/api/tailscale/link", json!({}));
        let path = answer["link"]
            .as_str()
            .unwrap()
            .strip_prefix(&page)
            .unwrap()
            .to_string();
        let (status, answer) = remote_get(&server, &path, &served(HOST, Some(USER), ""));
        assert_eq!(status, 302, "{answer}");
        let (_, cookie) = answer.split_once("set-cookie: ").unwrap();
        cookie.split(';').next().unwrap().to_string()
    };
    let phone = new_device();
    assert_eq!(visit(&phone), 200);
    assert_eq!(
        remote_get(&server, "/", &served(HOST, Some("you@example.com"), &phone)).0,
        403
    );

    // Off ends an open terminal, even when Tailscale refuses to turn serve off.
    let page_token = std::mem::replace(&mut server.token, sessions[..64].into());
    let mut socket = remote_socket(&server, &phone, &page).await.unwrap();
    server.token = page_token;
    fake.write("denied", "");
    assert_eq!(
        server
            .post("/api/tailscale/serve", json!({ "on": false }))
            .0,
        403
    );
    let cut = tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(Ok(_)) = socket.next().await {}
    });
    assert!(cut.await.is_ok(), "the terminal is still open");
    let visit = |server: &Server| remote_get(server, "/", &served(HOST, Some(USER), &phone)).0;
    assert!(visit(&server) == 403 && !saved(&server).exists());
    fs::remove_file(fake.0.join("denied")).unwrap();
    assert_eq!(
        server
            .post("/api/tailscale/serve", json!({ "on": false }))
            .0,
        200
    );

    // The device is still logged in when it is on again, also after a restart. A damaged file lets nobody in.
    assert_eq!(
        server.post("/api/tailscale/serve", json!({ "on": true })).0,
        200
    );
    server.restart(&[]);
    assert_eq!(visit(&server), 200);
    // The environment wins, and half of it is off.
    server.restart(&[
        ("AGENT_DASHBOARD_REMOTE_HOST", "other.tail1234.ts.net"),
        REMOTE[1],
    ]);
    assert_eq!(visit(&server), 403);
    server.restart(&[REMOTE[0]]);
    assert_eq!(visit(&server), 403);
    for broken in [
        "",
        "{",
        r#"{"host":"pc.tail1234.ts.net","user":""}"#,
        r#"{"host":"pc.example.com","user":"me@example.com"}"#,
    ] {
        fs::write(saved(&server), broken).unwrap();
        server.restart(&[]);
        assert_eq!(visit(&server), 403, "{broken}");
    }
}

#[test]
fn a_hung_or_missing_tailscale_does_not_hold_the_server_up() {
    let (server, fake) = start_tailscale("slow");
    fake.write("slow", "");
    let (port, cookie) = (server.port, server.cookie.clone());
    let asked = std::thread::spawn(move || get(port, "/api/tailscale", &cookie));
    std::thread::sleep(Duration::from_millis(300));
    assert!(get(port, "/tailscale", &server.cookie).starts_with("HTTP/1.1 200 "));
    assert!(!asked.is_finished());
    let answer = body_of(&asked.join().unwrap());
    let problem = answer["problem"].as_str().unwrap();
    assert!(problem.contains("did not answer in time"), "{problem}");

    let program = Path::new(env!("CARGO_BIN_EXE_agent-dashboard-rs"));
    // Named, so that the real one of this PC is not looked for where its installer puts it.
    let none = [("TAILSCALE_CMD", r#"["no-such-tailscale"]"#)];
    let missing = Server::start_with(program, None, &none);
    let answer = body_of(&get(missing.port, "/api/tailscale", &missing.cookie));
    let problem = answer["problem"].as_str().unwrap();
    assert!(problem.contains("not found"), "{problem}");
    assert_eq!(answer["installed"], false, "{answer}");
}

#[tokio::test]
async fn a_remote_device_sees_the_tailscale_page_but_cannot_change_serve_or_make_links() {
    let (mut server, fake) = start_tailscale("remote");
    let (port, page) = (server.port, format!("https://{HOST}"));
    let (phone, tablet) = (remote_login(&server), remote_login(&server));
    let id = |cookie: &str| cookie.split(['=', '.']).nth(1).unwrap().to_string();

    let (status, html) = remote_get(&server, "/tailscale", &served(HOST, Some(USER), &phone));
    assert!(
        status == 200 && html.contains(">remote</span>") && html.contains("(remote) · Tailscale")
    );
    let html = get(port, "/skills", &server.cookie);
    assert!(
        html.contains("class=\"host\"") && !html.contains("remote</span>"),
        "{html}"
    );

    // Everything else is right, so only the check for remote requests can refuse these.
    let post = |path: &str, body: &str, headers: Vec<(&'static str, String)>| {
        answer_of(send_http(
            port,
            &format!("POST /api/tailscale/{path}"),
            &headers,
            Some(body),
        ))
    };
    let body = r#"{"on":true}"#;
    for path in ["serve", "link"] {
        let (status, answer) = post(path, body, remote_post(&server, &phone, &page, body.len()));
        assert_eq!(status, 403, "{answer}");
        assert!(answer.contains("Do this on the host computer."), "{answer}");
        // A proxy that names this computer.
        for name in ["x-forwarded-for", "forwarded", "tailscale-funnel-request"] {
            let headers = vec![
                ("host", format!("127.0.0.1:{port}")),
                ("origin", format!("http://127.0.0.1:{port}")),
                ("cookie", server.cookie.clone()),
                ("x-open-token", server.token.clone()),
                ("content-type", "application/json".into()),
                ("content-length", body.len().to_string()),
                (name, "x".into()),
            ];
            assert_eq!(post(path, body, headers).0, 403, "{path} {name}");
        }
    }
    assert!(fake.calls().is_empty());

    // The same requests need the origin, the token and the login on this computer too.
    let local = |origin: &str, cookie: &str, token: &str| {
        vec![
            ("host", format!("127.0.0.1:{port}")),
            ("origin", origin.to_string()),
            ("cookie", cookie.to_string()),
            ("x-open-token", token.to_string()),
            ("content-type", "application/json".into()),
            ("content-length", body.len().to_string()),
        ]
    };
    let own = format!("http://127.0.0.1:{port}");
    let sessions = get(port, "/", &server.cookie);
    let (_, sessions) = sessions
        .split_once("name=\"open-token\" content=\"")
        .unwrap();
    for path in ["serve", "link", "revoke"] {
        let ask = |headers| post(path, body, headers).0;
        assert_eq!(
            ask(local("http://evil.example", &server.cookie, &server.token)),
            403
        );
        assert_eq!(ask(local(&own, &server.cookie, &sessions[..64])), 403);
        assert_eq!(ask(local(&own, "", &server.token)), 401);
        assert_eq!(
            get(port, &format!("/api/tailscale/{path}"), &server.cookie)[9..12],
            *"405"
        );
    }

    // As --remote-link: it logs a device in, once.
    let (status, answer) = server.post("/api/tailscale/link", json!({}));
    let link = answer["link"]
        .as_str()
        .unwrap()
        .strip_prefix(&page)
        .unwrap();
    assert_eq!(status, 200);
    let qr = answer["qr"].as_str().unwrap();
    assert!(qr.contains("<svg ") && qr.ends_with("</svg>"));
    for wanted in [302, 401] {
        assert_eq!(
            remote_get(&server, link, &served(HOST, Some(USER), "")).0,
            wanted
        );
    }

    // Two terminals on the phone, then none after it is revoked from the tablet.
    fake.write("serve.json", &serving(port));
    tokio::time::sleep(Duration::from_millis(3100)).await;
    let page_token = server.token.clone();
    server.token = sessions[..64].into();
    let mut one = remote_socket(&server, &phone, &page).await.unwrap();
    let _two = remote_socket(&server, &phone, &page).await.unwrap();
    server.token = page_token;
    let (_, answer) = remote_get(
        &server,
        "/api/tailscale",
        &served(HOST, Some(USER), &tablet),
    );
    let seen = body_of(&answer);
    let row = &seen["connected"][0];
    assert_eq!(
        (&row["name"], &row["os"]),
        (&json!("phone"), &json!("iOS")),
        "{seen}"
    );
    assert_eq!((&row["terminals"], &row["here"]), (&json!(2), &json!(true)));
    let devices = seen["devices"].as_array().unwrap();
    let here: Vec<_> = devices.iter().filter(|d| d["here"] == true).collect();
    assert_eq!(
        (devices.len(), here.len(), &here[0]["id"]),
        (3, 1, &json!(id(&tablet)))
    );

    let body = json!({ "device": id(&phone) }).to_string();
    let headers = remote_post(&server, &tablet, &page, body.len());
    assert_eq!(post("revoke", &body, headers).0, 200);
    let cut = tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(Ok(_)) = one.next().await {}
    });
    assert!(cut.await.is_ok(), "the terminal is still open");
    assert_eq!(
        remote_get(&server, "/", &served(HOST, Some(USER), &phone)).0,
        401
    );
    let seen = body_of(&get(port, "/api/tailscale", &server.cookie));
    assert_eq!(seen["connected"][0]["terminals"], 0, "{seen}");
    assert_eq!(
        server
            .post(
                "/api/tailscale/revoke",
                json!({ "device": "../login-secret" })
            )
            .0,
        409
    );
}

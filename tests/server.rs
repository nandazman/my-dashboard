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
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let n = COUNT.fetch_add(1, Ordering::Relaxed);
        let home = std::env::temp_dir().join(format!("terminal-{}-{n}", std::process::id()));
        #[cfg(target_os = "linux")]
        fs::create_dir(&home).unwrap();
        let log = home.join(".claude/projects/proj/here.jsonl");
        fs::create_dir_all(log.parent().unwrap()).unwrap();
        let line = json!({ "type": "user", "cwd": home, "timestamp": "2026-01-01T00:00:00.000Z", "message": { "content": "go" } });
        fs::write(log, line.to_string()).unwrap();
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
            .env("PORT", "0")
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

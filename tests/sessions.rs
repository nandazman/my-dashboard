//! Runs the real server binary on a home folder of its own and sends it plain HTTP requests.
#![cfg(windows)]

use std::{
    collections::HashMap,
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::TcpStream,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread::sleep,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use serde_json::{Value, json};

const BIN: &str = env!("CARGO_BIN_EXE_agent-dashboard-rs");

struct Home(PathBuf);

impl Home {
    fn new() -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let name = format!("dashboard-home-{}-{nanos}", std::process::id());
        let dir = std::env::temp_dir().join(name);
        fs::create_dir_all(&dir).unwrap();
        let real = fs::canonicalize(&dir).unwrap();
        Self(real.to_str().unwrap().trim_start_matches(r"\\?\").into())
    }

    fn put(&self, file: &str, content: impl AsRef<[u8]>) -> String {
        let file = self.0.join(file);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, content).unwrap();
        file.to_str().unwrap().into()
    }

    fn log(&self, file: &str, lines: &[Value]) {
        let text: Vec<String> = lines.iter().map(Value::to_string).collect();
        self.put(&format!(".claude/projects/proj/{file}"), text.join("\n"));
    }

    fn path(&self) -> &str {
        self.0.to_str().unwrap()
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        // A program that was just started in it may still hold it.
        for _ in 0..20 {
            if fs::remove_dir_all(&self.0).is_ok() {
                return;
            }
            sleep(Duration::from_millis(100));
        }
    }
}

struct Server {
    process: Child,
    host: String,
    /// The path of the launch link from the output.
    link: String,
    cookie: String,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

struct Reply {
    status: u16,
    headers: HashMap<String, String>,
    text: String,
}

impl Server {
    fn start(home: &Home, extra: &[(&str, &str)]) -> Self {
        // PATH is empty, so no terminal can open even if a guard fails.
        let mut process = Command::new(BIN)
            .current_dir(&home.0)
            .env_clear()
            .env("SystemRoot", std::env::var("SystemRoot").unwrap())
            .env("USERPROFILE", home.path())
            .env("TEMP", home.path())
            .env("TMP", home.path())
            .env("PATH", "")
            .env("PORT", "0")
            .envs(extra.iter().copied())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let lines = BufReader::new(process.stdout.take().unwrap()).lines();
        let link = lines
            .map(Result::unwrap)
            .find(|line| line.contains("/login?"))
            .unwrap();
        let (address, _) = link.split_once("/login?").unwrap();
        let host = address.strip_prefix("http://").unwrap().to_string();
        let link = link[address.len()..].to_string();
        let mut server = Self {
            process,
            host,
            link,
            cookie: String::new(),
        };
        let login = server.get(&server.link);
        assert_eq!((login.status, &*login.headers["location"]), (302, "/"));
        let cookie = &login.headers["set-cookie"];
        assert!(cookie.contains("; HttpOnly; SameSite=Strict; Path=/;"));
        server.cookie = cookie.split(';').next().unwrap().into();
        server
    }

    fn send(&self, method: &str, url: &str, headers: &[(&str, &str)], body: &str) -> Reply {
        let mut all = HashMap::from([
            ("host", self.host.as_str()),
            ("cookie", &self.cookie),
            ("connection", "close"),
        ]);
        all.extend(headers.iter().copied());
        let mut head = format!(
            "{method} {url} HTTP/1.1\r\ncontent-length: {}\r\n",
            body.len()
        );
        for (name, value) in all {
            head += &format!("{name}: {value}\r\n");
        }
        let mut socket = TcpStream::connect(&self.host).unwrap();
        socket.write_all(format!("{head}\r\n").as_bytes()).unwrap();
        // The server may answer and close before it has read a body it refuses.
        let _ = socket.write_all(body.as_bytes());
        let mut raw = Vec::new();
        let _ = socket.read_to_end(&mut raw);
        let raw = String::from_utf8_lossy(&raw);
        let (head, text) = raw.split_once("\r\n\r\n").unwrap();
        let mut lines = head.lines();
        let status = lines.next().unwrap().split(' ').nth(1).unwrap();
        let headers = lines.map(|l| l.split_once(": ").unwrap());
        Reply {
            status: status.parse().unwrap(),
            headers: headers.map(|(k, v)| (k.to_lowercase(), v.into())).collect(),
            text: text.into(),
        }
    }

    fn get(&self, url: &str) -> Reply {
        self.send("GET", url, &[], "")
    }

    fn json(&self, url: &str) -> Value {
        serde_json::from_str(&self.get(url).text).unwrap()
    }

    fn token(&self) -> String {
        let page = self.get("/").text;
        let (_, rest) = page.split_once("name=\"open-token\" content=\"").unwrap();
        let token = &rest[..64];
        assert!(token.bytes().all(|b| b.is_ascii_hexdigit()));
        token.into()
    }

    /// A POST that passes every check, except for what `headers` replaces.
    fn post(&self, token: &str, url: &str, headers: &[(&str, &str)], body: &str) -> Reply {
        let origin = format!("http://{}", self.host);
        let mut all = vec![
            ("content-type", "application/json"),
            ("origin", &origin),
            ("x-open-token", token),
        ];
        all.retain(|(name, _)| !headers.iter().any(|(other, _)| other == name));
        all.extend(headers);
        self.send("POST", url, &all, body)
    }

    fn port(&self) -> &str {
        self.host.rsplit(':').next().unwrap()
    }
}

fn now() -> String {
    // Any date will do: the time of the log file decides what is listed.
    "2026-01-01T00:00:00.000Z".into()
}

fn typed(cwd: &str) -> Value {
    json!({ "type": "user", "cwd": cwd, "timestamp": now(), "message": { "content": "go" } })
}

fn node() -> String {
    let found = Command::new("where.exe").arg("node").output().unwrap();
    let found = String::from_utf8(found.stdout).unwrap();
    found.lines().next().unwrap().into()
}

fn wait_for(file: &Path) -> Option<Value> {
    for _ in 0..100 {
        if let Ok(text) = fs::read(file)
            && let Ok(value) = serde_json::from_slice(&text)
        {
            return Some(value);
        }
        sleep(Duration::from_millis(50));
    }
    None
}

const ECHO: &str = "require('fs').writeFileSync(process.argv[2], JSON.stringify({ args: process.argv.slice(3), cwd: process.cwd(), nested: process.env.CLAUDECODE ?? null }))";

/// Put before the code that stands for opencode: with "serve" it only listens, as the server of opencode does.
const SERVE: &str = "const at = process.argv.indexOf('serve'); if (at > 0) { require('net').createServer().listen(+process.argv[process.argv.indexOf('--port') + 1], '127.0.0.1'); return; }";

#[test]
fn stops_nothing_without_the_checks_or_in_a_session_that_runs_elsewhere() {
    let home = Home::new();
    home.log("s1.jsonl", &[typed(home.path())]);
    let line = json!({ "type": "user", "timestamp": now(), "message": { "content": "go" } });
    home.log("s1/subagents/agent-a.jsonl", &[line]);
    let server = Server::start(&home, &[]);
    let token = server.token();
    assert_eq!(
        server.json("/api/runs")["sessions"][0]["agents"][0]["status"],
        "running"
    );
    let (url, body) = (
        "/api/stop",
        json!({ "session": "s1", "agent": "a" }).to_string(),
    );
    assert_eq!(server.send("GET", url, &[], "").status, 405);
    for (status, header) in [
        (401, ("cookie", "")),
        (403, ("x-open-token", "")),
        (403, ("origin", "http://evil.example")),
        (415, ("content-type", "text/plain")),
        // Every check passed, but no terminal of this server has the session.
        (404, ("accept", "*/*")),
    ] {
        let reply = server.post(&token, url, &[header], &body);
        assert_eq!(reply.status, status, "{header:?}");
    }
    assert_eq!(server.post(&token, url, &[], "null").status, 404);
}

#[test]
fn opens_a_session_only_for_its_own_page_and_known_sessions() {
    let home = Home::new();
    home.log("here.jsonl", &[typed(home.path())]);
    home.log("gone.jsonl", &[typed(&format!("{}\\deleted", home.path()))]);
    let server = Server::start(&home, &[]);
    let token = server.token();
    let page = server.get("/");
    assert_eq!(page.headers["cache-control"], "no-store");
    for url in [
        "/skills",
        "/nav.js",
        "/validate.mjs",
        "/draw.js",
        "/md.js",
        "/panes.js",
        "/term.js",
        "/vendor/xterm.js",
        "/vendor/xterm.css",
    ] {
        let other = server.get(url);
        assert_eq!(other.status, 200, "{url}");
        assert!(!other.text.contains(&token), "{url}");
    }
    for url in ["/runs", "/terminal", "/variants/overview", "/variants/map"] {
        let old = server.get(url);
        assert_eq!((old.status, &*old.headers["location"]), (302, "/"), "{url}");
    }
    for url in ["/index.html", "/server.js", "/public/index.html"] {
        assert_eq!(server.get(url).status, 404, "{url}");
    }
    let body = server.json("/api/runs");
    let cwds: HashMap<&str, &Value> = body["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| (s["id"].as_str().unwrap(), &s["cwd"]))
        .collect();
    assert_eq!(
        cwds,
        HashMap::from([("here", &json!(home.path())), ("gone", &Value::Null)])
    );

    let before = fs::read_dir(&home.0).unwrap().count();
    let hi = json!({ "prompt": "hi", "session": "here" }).to_string();
    let url = "/api/open-session";
    assert_eq!(server.send("GET", url, &[], "").status, 405);
    let localhost = format!("http://localhost:{}", server.port());
    for (status, header) in [
        (403, ("x-open-token", "0".repeat(64))),
        (403, ("x-open-token", String::new())),
        (403, ("origin", "http://evil.example".into())),
        (403, ("origin", "null".into())),
        (403, ("origin", localhost)),
        (403, ("host", "evil.example".into())),
        (415, ("content-type", "text/plain".into())),
    ] {
        let reply = server.post(&token, url, &[(header.0, &header.1)], &hi);
        assert_eq!(reply.status, status, "{header:?}");
    }
    let ask = |prompt: &str, session: &str| {
        json!({ "prompt": prompt, "session": session, "cwd": home.path() }).to_string()
    };
    for (status, body) in [
        (400, "{".into()),
        (400, "null".into()),
        (400, ask(" ", "here")),
        (400, ask("a\0b", "here")),
        (413, ask(&"x".repeat(12_001), "here")),
        (413, ask(&"x".repeat(70_000), "here")),
        (404, ask("hi", "nope")),
        (404, ask("hi", home.path())),
        (409, ask("hi", "gone")),
        (
            400,
            json!({ "prompt": "hi", "session": "here", "tool": "calc.exe" }).to_string(),
        ),
        // All guards passed: only the missing claude stops it.
        (500, hi),
    ] {
        let reply = server.post(&token, url, &[], &body);
        assert_eq!(reply.status, status, "{}", &body[..body.len().min(80)]);
    }
    assert_eq!(fs::read_dir(&home.0).unwrap().count(), before);
}

/// What another program on this computer can do: open a socket and write. Gives all it gets back.
fn socket(host: &str, text: &str) -> String {
    let mut socket = TcpStream::connect(host).unwrap();
    socket.write_all(text.as_bytes()).unwrap();
    let mut raw = Vec::new();
    let _ = socket.read_to_end(&mut raw);
    String::from_utf8_lossy(&raw).into()
}

#[test]
fn gives_nothing_to_a_client_that_is_not_logged_in() {
    let home = Home::new();
    home.log("here.jsonl", &[typed(home.path())]);
    let server = Server::start(&home, &[]);
    let (host, token) = (&server.host, server.token());
    let file = home.0.join("AppData/Local/agent-dashboard/login-secret");
    let secret = fs::read_to_string(&file).unwrap();
    let pass = server.cookie.split_once('=').unwrap().1;
    let acl = Command::new("icacls.exe").arg(&file).output().unwrap();
    let acl = String::from_utf8_lossy(&acl.stdout).to_lowercase();
    let user = std::env::var("USERNAME").unwrap().to_lowercase();
    assert_eq!(acl.matches(":(").count(), 1, "one user: {acl}");
    assert!(acl.contains(&format!("\\{user}:(i)(f)")), "{acl}");

    let zeros = "0".repeat(64);
    let cookies = [
        String::new(),
        format!("agent-dashboard={zeros}"),
        "agent-dashboard=".into(),
        format!("other={pass}"),
    ];
    for url in [
        "/",
        "/skills",
        "/workflows",
        "/terminal",
        "/term.js",
        "/vendor/xterm.js",
        "/nav.js",
        "/validate.mjs",
        "/draw.js",
        "/md.js",
        "/runs",
        "/login",
        "/nope",
        "/ws",
        "/ws/dash",
        "/api/runs",
        "/api/skills",
        "/api/skill?id=0",
        "/api/run?id=a",
        "/api/session?id=here",
        "/api/file?session=s&agent=a&file=0",
        "/api/open-session",
        "/api/pick-folder",
        &server.link,
    ] {
        for cookie in &cookies {
            let got = socket(
                host,
                &format!("GET {url} HTTP/1.1\r\nhost: {host}\r\ncookie: {cookie}\r\n\r\n"),
            );
            assert!(got.starts_with("HTTP/1.1 401 "), "{url} {got}");
            for hidden in [&secret, &token, pass, "set-cookie"] {
                assert!(!got.contains(hidden), "{url}");
            }
        }
    }
    let post = format!(
        "POST /api/open-session HTTP/1.1\r\nhost: {host}\r\norigin: http://{host}\r\nx-open-token: {token}\r\ncontent-type: application/json\r\ncontent-length: 2\r\n\r\n{{}}"
    );
    assert!(socket(host, &post).starts_with("HTTP/1.1 401 "));

    let command = Command::new(BIN)
        .arg("--link")
        .env("USERPROFILE", home.path())
        .env_remove("LOCALAPPDATA")
        .env("PORT", server.port())
        .output()
        .unwrap();
    let link = String::from_utf8(command.stdout).unwrap();
    let link = link.trim().strip_prefix(&format!("http://{host}")).unwrap();
    let visit = || server.send("GET", link, &[("cookie", "")], "");
    let first = visit();
    assert_eq!(first.status, 302);
    assert!(first.headers["set-cookie"].starts_with(&server.cookie));
    assert_eq!(visit().status, 401);
    assert_eq!(server.get(link).status, 302); // already logged in

    // A restart keeps the browser logged in.
    let restarted = Server::start(&home, &[]);
    assert_eq!(restarted.cookie, server.cookie);
}

#[test]
fn limits_methods_scripts_frames_and_slow_clients() {
    let home = Home::new();
    let server = Server::start(&home, &[]);
    let mut nonces = Vec::new();
    for url in ["/", "/", "/skills"] {
        let page = server.get(url);
        let policy = &page.headers["content-security-policy"];
        let (_, rest) = policy.split_once("script-src 'nonce-").unwrap();
        let nonce = rest.split('\'').next().unwrap().to_string();
        assert!(policy.contains("frame-src 'self'") && policy.contains("frame-ancestors 'none'"));
        assert_eq!(page.headers["cache-control"], "no-store");
        let scripts = page.text.matches("<script").count();
        let tag = format!("<script nonce=\"{nonce}\"");
        let allowed = page.text.matches(&tag).count();
        assert!(scripts > 2 && scripts == allowed, "{url}");
        nonces.push(nonce);
    }
    assert!(nonces[0] != nonces[1] && nonces[0].len() == 64);
    for url in [
        "/",
        "/skills",
        "/terminal",
        "/term.js",
        "/nav.js",
        "/validate.mjs",
        "/api/skills",
        "/api/runs",
        "/nope",
        "/api/open-session",
    ] {
        assert_eq!(
            server.get(url).headers["x-content-type-options"],
            "nosniff",
            "{url}"
        );
    }
    for url in ["/skills", "/api/skills", "/api/skill?id=0"] {
        assert_eq!(server.send("POST", url, &[], "").status, 405, "{url}");
    }

    // Headers that never end: the 64 places are free again after 10 seconds, and the others wait for one.
    let began = Instant::now();
    let slow: Vec<_> = (0..64)
        .map(|_| {
            let mut socket = TcpStream::connect(&server.host).unwrap();
            socket.write_all(b"GET / HTTP/1.1\r\n").unwrap();
            socket
        })
        .collect();
    sleep(Duration::from_millis(500));
    assert_eq!(server.get("/").status, 200);
    let waited = began.elapsed().as_secs();
    assert!((9..20).contains(&waited), "{waited}");
    drop(slow);
}

#[test]
fn other_sites_cannot_read_the_api() {
    let home = Home::new();
    home.log("here.jsonl", &[typed(home.path())]);
    let server = Server::start(&home, &[]);
    let own = format!("http://{}", server.host);
    let localhost = format!("localhost:{}", server.port());
    let moved = server.send("GET", "/skills", &[("host", &localhost)], "");
    let to = format!("{own}/skills");
    assert_eq!((moved.status, &moved.headers["location"]), (302, &to));
    let other_port = "http://127.0.0.1:1";
    for url in ["/api/runs", "/api/session?id=here", "/api/skills"] {
        let status = |headers: &[(&str, &str)]| server.send("GET", url, headers, "").status;
        assert_eq!(status(&[]), 200, "{url}");
        assert_eq!(status(&[("host", &localhost)]), 403, "{url}");
        assert_eq!(
            status(&[("origin", &own), ("sec-fetch-site", "same-origin")]),
            200
        );
        for bad in [
            ("host", "evil.example"),
            ("host", "127.0.0.1"),
            ("host", "127.0.0.1:1"),
            ("origin", "http://evil.example"),
            ("origin", other_port),
            ("origin", "null"),
            ("sec-fetch-site", "cross-site"),
            ("sec-fetch-site", "same-site"),
        ] {
            assert_eq!(status(&[bad]), 403, "{url} {bad:?}");
        }
        let reply = server.get(url);
        assert_eq!(reply.headers["cross-origin-resource-policy"], "same-origin");
        assert!(!reply.headers.contains_key("access-control-allow-origin"));
    }
    for url in ["/", "/skills", "/terminal", "/nav.js"] {
        assert_eq!(
            server
                .send("GET", url, &[("host", "evil.example")], "")
                .status,
            403
        );
    }
}

#[test]
fn shows_and_opens_only_files_that_a_listed_agent_wrote() {
    let home = Home::new();
    let at = |name: &str| format!("{}\\my, site\\{name}", home.path());
    let put = |name: &str, content: &[u8]| home.put(&format!("my, site\\{name}"), content);
    let vault = home.put(".ssh\\page.html", "secret text");
    fs::create_dir_all(at("folder.html")).unwrap();
    let link = Command::new("cmd.exe")
        .args([
            "/D",
            "/C",
            "mklink",
            "/J",
            &at("link"),
            Path::new(&vault).parent().unwrap().to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(link.status.success());

    // The path and its preview, in the order the agent wrote them.
    let secret = b"secret text";
    let mut wrote = vec![
        (put("page.html", b"<h1>hi</h1>"), Some("html")),
        (put("pic.PNG", b"png"), Some("image")),
        (put("art.svg", b"<svg/>"), Some("image")),
    ];
    for name in [
        "code.js",
        ".env",
        ".env.html",
        "server.key",
        "credentials.html",
        "api-token.html",
    ] {
        wrote.push((put(name, secret), None));
    }
    wrote.push((put("big.html", &vec![b'x'; 10 * 1024 * 1024 + 1]), None));
    wrote.extend([
        (vault, None),
        (at("link\\page.html"), None),
        (at("folder.html"), None),
        (at("deleted.html"), None),
        (at("page.html:hidden.html"), None),
        (at("gone\\page.html"), None),
        (r"\\server.invalid\share\page.html".into(), None),
        ("relative.html".into(), None),
        (put("a & calc, %PATH% #1.htm", b"x"), Some("html")),
        (put("--flag.html", b"x"), Some("html")),
    ]);
    let call = |id: &str, name: &str, input: Value| {
        json!({ "type": "assistant", "timestamp": now(), "message": { "stop_reason": "tool_use",
            "content": [{ "type": "tool_use", "id": id, "name": name, "input": input }] } })
    };
    let result = |id: &str, failed: bool| json!({ "type": "user", "timestamp": now(), "message": { "content": [{ "type": "tool_result", "tool_use_id": id, "is_error": failed }] } });
    let mut lines = vec![
        call("late", "Write", json!({ "file_path": at("pending.html") })), // no result yet
        call("bad", "Write", json!({ "file_path": at("failed.html") })),
        result("bad", true),
        call("read", "Read", json!({ "file_path": at("read.html") })),
        result("read", false),
    ];
    for (i, (file, _)) in wrote.iter().enumerate() {
        let id = format!("w{i}");
        lines.push(call(
            &id,
            if i % 2 == 0 { "Write" } else { "Edit" },
            json!({ "file_path": file }),
        ));
        lines.push(result(&id, false));
    }
    lines.push(call("again", "Edit", json!({ "file_path": wrote[0].0 })));
    lines.push(result("again", false));
    lines.push(call(
        "book",
        "NotebookEdit",
        json!({ "notebook_path": at("n.ipynb") }),
    ));
    lines.push(result("book", false));
    home.log("s1/subagents/agent-a.jsonl", &lines);
    // Another session, whose agent wrote nothing.
    home.log(
        "s2/subagents/agent-b.jsonl",
        &[call("x", "Bash", json!({}))],
    );

    let out = home.0.join("opened.json");
    // The program answers late, so that it must outlive the server.
    let echo = home.put("echo.js", format!("setTimeout(() => {{ {ECHO} }}, 1500)"));
    let command = json!([node(), echo, out]).to_string();
    let page = home.0.join("browser.json");
    let quick = home.put("quick.js", ECHO);
    let browser = json!([node(), quick, page]).to_string();
    let extra = [
        ("OPEN_FOLDER_CMD", &*command),
        ("OPEN_BROWSER_CMD", &*browser),
    ];
    let mut server = Server::start(&home, &extra);

    let runs = server.json("/api/runs");
    let s1 = runs["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == "s1")
        .unwrap();
    assert_eq!(s1["agents"][0]["files"], wrote.len() + 1);
    let run = server.json("/api/run?id=a&session=s1");
    let found: Vec<_> = run["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| {
            (
                f["path"].as_str().unwrap().to_string(),
                f["preview"].as_str(),
            )
        })
        .collect();
    let mut expected = wrote.clone();
    expected.push((at("n.ipynb"), None));
    assert_eq!(found, expected);
    assert_eq!(run["files"][0]["name"], "page.html");
    assert_eq!(
        server.json("/api/session?id=s1"),
        json!({ "request": "", "result": "", "question": null })
    );
    assert_eq!(server.get("/api/session?id=nope").status, 404);

    let get = |session: &str, agent: &str, file: &str| {
        server.get(&format!(
            "/api/file?session={session}&agent={agent}&file={file}"
        ))
    };
    for (i, content_type, text) in [
        ("0", "text/html; charset=utf-8", "<h1>hi</h1>"),
        ("1", "image/png", "png"),
        ("2", "image/svg+xml", "<svg/>"),
    ] {
        let shown = get("s1", "a", i);
        assert_eq!((shown.status, &*shown.text), (200, text));
        for (name, value) in [
            ("content-type", content_type),
            (
                "content-security-policy",
                "sandbox; default-src 'none'; style-src 'unsafe-inline'; img-src data:; frame-ancestors 'self'",
            ),
            ("x-content-type-options", "nosniff"),
            ("cross-origin-resource-policy", "same-origin"),
            ("cache-control", "no-store"),
        ] {
            assert_eq!(shown.headers[name], value);
        }
    }
    for (i, (file, preview)) in wrote.iter().enumerate() {
        if preview.is_none() {
            assert_eq!(get("s1", "a", &i.to_string()).status, 404, "{file}");
        }
    }
    for index in [
        "",
        "-1",
        "99",
        "00",
        "+0",
        "0.0",
        "1e0",
        "length",
        "../0",
        "C%3A%5Cx.html",
        "..%5Cpage.html",
    ] {
        assert_eq!(get("s1", "a", index).status, 404, "{index}");
    }
    assert_eq!(get("s2", "a", "0").status, 404);
    assert_eq!(get("s1", "b", "0").status, 404);
    assert_eq!(get("s1", "..%2Fproj%2Fs1", "0").status, 404);
    assert_eq!(server.get("/api/file").status, 404);
    let evil = [("host", "evil.example")];
    assert_eq!(
        server
            .send("GET", "/api/file?session=s1&agent=a&file=0", &evil, "")
            .status,
        403
    );

    let token = server.token();
    let ask = |file: Value| json!({ "session": "s1", "agent": "a", "file": file }).to_string();
    let localhost = format!("http://localhost:{}", server.port());
    let (folder, browser) = ("/api/open-folder", "/api/open-file");
    for url in [folder, browser] {
        assert_eq!(server.send("GET", url, &[], "").status, 405);
        for (status, name, value) in [
            (403, "x-open-token", "0".repeat(64)),
            (403, "x-open-token", String::new()),
            (403, "origin", "http://evil.example".into()),
            (403, "origin", "null".into()),
            (403, "origin", localhost.clone()),
            (403, "host", "evil.example".into()),
            (415, "content-type", "text/plain".into()),
        ] {
            let reply = server.post(&token, url, &[(name, &value)], &ask(json!(0)));
            assert_eq!(reply.status, status, "{url} {name} {value}");
        }
        for (status, body) in [
            (400, "{".into()),
            (413, json!({ "pad": "x".repeat(70_000) }).to_string()),
            (404, "null".into()),
            (
                404,
                json!({ "session": "s2", "agent": "a", "file": 0 }).to_string(),
            ),
            (
                404,
                json!({ "session": "s1", "agent": "b", "file": 0 }).to_string(),
            ),
            (
                404,
                json!({ "session": "s1", "agent": "a", "path": home.path() }).to_string(),
            ),
            (404, ask(json!(99))),
            (404, ask(json!(home.path()))),
        ] {
            let reply = server.post(&token, url, &[], &body);
            assert_eq!(
                reply.status,
                status,
                "{url} {}",
                &body[..body.len().min(200)]
            );
        }
    }
    for file in [
        &at("gone\\page.html"),
        r"\\server.invalid\share\page.html",
        "relative.html",
    ] {
        let index = wrote.iter().position(|(f, _)| f == file).unwrap();
        assert_eq!(
            server.post(&token, folder, &[], &ask(json!(index))).status,
            409,
            "{file}"
        );
    }
    for (i, (file, preview)) in wrote.iter().enumerate() {
        if *preview != Some("html") {
            assert_eq!(
                server.post(&token, browser, &[], &ask(json!(i))).status,
                409,
                "{file}"
            );
        }
    }
    sleep(Duration::from_millis(1800));
    assert!(!out.exists() && !page.exists());

    let mut opened = Vec::new();
    for (i, (file, preview)) in wrote.iter().enumerate() {
        if *preview == Some("html") {
            let reply = server.post(&token, browser, &[], &ask(json!(i)));
            assert_eq!(
                (reply.status, reply.text),
                (200, json!({ "message": file }).to_string())
            );
            opened.push(
                wait_for(&page).unwrap()["args"][0]
                    .as_str()
                    .unwrap()
                    .to_string(),
            );
            fs::remove_file(&page).unwrap();
        }
    }
    let start = format!("file:///{}/my,%20site/", home.path().replace('\\', "/"));
    let names = [
        "page.html",
        "a%20&%20calc,%20%25PATH%25%20%231.htm",
        "--flag.html",
    ];
    assert_eq!(opened, names.map(|name| format!("{start}{name}")));

    let site = at("");
    let site = site.trim_end_matches('\\');
    let opened = server.post(&token, folder, &[], &ask(json!(0)));
    assert_eq!(
        (opened.status, opened.text),
        (200, json!({ "message": site }).to_string())
    );
    server.process.kill().unwrap();
    let seen = wait_for(&out).expect("the opened program outlives the server");
    assert_eq!(seen["args"], json!([site]));
}

#[test]
fn lists_references_and_shows_a_named_file_only_from_two_folders() {
    let home = Home::new();
    let at = |name: &str| format!("{}\\{}", home.path(), name.replace('/', "\\"));
    for name in [
        "proj/page.html",
        "proj/pic.png",
        "proj/.env.html",
        "proj/src/a.js",
        "out/out.html",
        "out/wrote.html",
        "tmp/t.png",
    ] {
        home.put(name, name);
    }
    let link = Command::new("cmd.exe")
        .args(["/D", "/C", "mklink", "/J", &at("proj/link"), &at("out")])
        .output()
        .unwrap();
    assert!(link.status.success());
    let line = |kind: &str, time: u8, message: Value| json!({ "type": kind, "cwd": at("proj"), "timestamp": format!("2026-01-01T00:00:0{time}.000Z"), "message": message });
    let network = r"\\server.invalid\share\x.html".to_string();
    let named = [
        at("out/out.html"),
        at("tmp/t.png"),
        at("proj/link/out.html"),
        at("proj/gone.html"),
        at("proj/.env.html"),
        at("proj/src"),
        network.clone(),
    ];
    let first = "See page.html, nothing.html and http://localhost:3000/";
    let says = |time, text: String| {
        let content = json!([{ "type": "text", "text": text }]);
        line(
            "assistant",
            time,
            json!({ "stop_reason": "end_turn", "content": content }),
        )
    };
    home.log(
        "s1.jsonl",
        &[
            line("user", 1, json!({ "content": "go" })),
            says(2, format!("{first}\n{}", named.join("\n"))),
        ],
    );
    let call = |id: &str, name: &str, input: Value| {
        let content = json!([{ "type": "tool_use", "id": id, "name": name, "input": input }]);
        line(
            "assistant",
            3,
            json!({ "stop_reason": "tool_use", "content": content }),
        )
    };
    let done = |id: &str, text: &str| {
        let content = json!([{ "type": "tool_result", "tool_use_id": id, "content": text }]);
        line("user", 3, json!({ "content": content }))
    };
    home.log(
        "s1/subagents/agent-a.jsonl",
        &[
            call("w", "Write", json!({ "file_path": at("out/wrote.html") })),
            done("w", "File created successfully"),
            call("e", "Edit", json!({ "file_path": at("out/wrote.html") })),
            done("e", "The file has been updated"),
            call(
                "b",
                "Bash",
                json!({ "command": "browse screenshot pic.png" }),
            ),
            done("b", "ok"),
            says(4, "- Shot: `pic.png`\n- **Fixed** src/a.js:3".into()),
        ],
    );

    let page = home.0.join("browser.json");
    let echo = home.put("echo.js", ECHO);
    let browser = json!([node(), echo, page]).to_string();
    let extra = [
        ("TEMP", &*at("tmp")),
        ("TMP", &*at("tmp")),
        ("OPEN_FOLDER_CMD", r#"["no-such-program"]"#),
        ("OPEN_BROWSER_CMD", &*browser),
    ];
    let server = Server::start(&home, &extra);
    let list = "/api/refs?session=s1";
    let stranger = server.send("GET", list, &[("cookie", "")], "");
    assert_eq!(stranger.status, 401);
    assert_eq!(server.get("/api/refs?session=s2").status, 404);
    let items = server.json(list)["items"].as_array().unwrap().clone();

    let main = |text: &str| json!([[null, [], 0, text]]);
    let mut expected = vec![
        (
            at("proj/src/a.js"),
            json!([
                "file",
                "file",
                null,
                false,
                [["a", [], 0, "Fixed src/a.js:3"]]
            ]),
        ),
        (
            at("proj/pic.png"),
            json!([
                "image",
                "file",
                "image",
                false,
                [["a", ["captured"], 1, "Shot: pic.png"]]
            ]),
        ),
        (
            at("out/wrote.html"),
            json!([
                "page",
                "file",
                "html",
                false,
                [["a", ["created", "edited"], 2, ""]]
            ]),
        ),
        (
            at("proj/page.html"),
            json!(["page", "file", "html", false, main(first)]),
        ),
        (
            "http://localhost:3000".into(),
            json!(["url", null, null, null, main(first)]),
        ),
    ];
    for (file, kind, state, preview, temporary) in [
        (at("out/out.html"), "page", "file", None, false),
        (at("tmp/t.png"), "image", "file", Some("image"), true),
        (at("proj/link/out.html"), "page", "file", None, false),
        (at("proj/gone.html"), "page", "missing", None, false),
        (at("proj/.env.html"), "page", "file", None, false),
        (network.clone(), "page", "unchecked", None, false),
    ] {
        let line = main(&file);
        expected.push((file, json!([kind, state, preview, temporary, line])));
    }
    let mut found: Vec<(String, Value)> = Vec::new();
    for x in &items {
        let by = x["by"].as_array().unwrap().iter();
        let by: Vec<Value> = by
            .map(|b| json!([b["agent"], b["verbs"], b["times"], b["line"]]))
            .collect();
        let facts = json!([x["type"], x["state"], x["preview"], x["temporary"], by]);
        found.push((x["path"].as_str().unwrap().into(), facts));
    }
    expected.sort_by(|a, b| a.0.cmp(&b.0));
    found.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(found, expected);

    let token = server.token();
    let body = |place: usize, id: &Value| json!({ "session": "s1", "ref": place, "id": id });
    let post = |url: &str, place: usize| {
        let body = body(place, &items[place]["id"]).to_string();
        server.post(&token, url, &[], &body).status
    };
    let get =
        |place: &str, id: &str| server.get(&format!("/api/file?session=s1&ref={place}&id={id}"));
    for (i, x) in items.iter().enumerate() {
        let shown = get(&i.to_string(), x["id"].as_str().unwrap());
        let preview = &x["preview"];
        assert_eq!(
            shown.status,
            if preview.is_null() { 404 } else { 200 },
            "{x}"
        );
        if !preview.is_null() {
            let policy = &shown.headers["content-security-policy"];
            assert!(policy.starts_with("sandbox; default-src 'none'"));
        }
        if preview != "html" {
            let refused = if x["type"] == "url" { 404 } else { 409 };
            assert_eq!(post("/api/open-file", i), refused, "{x}");
        }
    }
    let place_of = |path: &str| items.iter().position(|x| x["path"] == path).unwrap();
    let place = place_of(&at("proj/page.html"));
    let id = items[place]["id"].as_str().unwrap();
    for (at, id) in [
        (place.to_string(), "x"),
        ((place + 1).to_string(), id),
        ("99".into(), id),
        (format!("0{place}"), id),
        (String::new(), id),
        ("C%3A%5Cx.html".into(), id),
    ] {
        assert_eq!(get(&at, id).status, 404, "{at} {id}");
    }
    assert_eq!(post("/api/open-folder", place_of(&network)), 409);
    let open = body(place, &items[place]["id"]).to_string();
    let stale = server.post(&token, "/api/open-file", &[("x-open-token", "")], &open);
    assert_eq!(stale.status, 403);
    assert!(!page.exists());
    assert_eq!(post("/api/open-file", place), 200);
    let url = format!("file:///{}", at("proj/page.html").replace('\\', "/"));
    assert_eq!(wait_for(&page).unwrap()["args"], json!([url]));
}

#[test]
fn shows_named_images_beside_written_files_and_the_times_of_files() {
    let home = Home::new();
    let at = |name: &str| format!("{}\\{}", home.path(), name.replace('/', "\\"));
    for name in [
        "proj/in-project.png",
        "tmp/in-temp.png",
        "out/wrote.txt",
        "out/beside.png",
        "out/sub/below.png",
        "out/named.html",
        "other/elsewhere.png",
        "profile.txt",
        "beside-profile.png",
        "shell/typed.txt",
        "shell/beside.png",
        "untrue/beside.png",
        // The profile folder is a repository too, which must not count.
        ".git/HEAD",
        "repo/.git/HEAD",
        "repo/src/wrote.rs",
        "repo/shots/from-script.png",
        "repo/shots/page.html",
    ] {
        home.put(name, name);
    }
    let link = ["/D", "/C", "mklink", "/J", &at("repo/link"), &at("other")];
    let link = Command::new("cmd.exe").args(link).output().unwrap();
    assert!(link.status.success());
    let line = |kind: &str, message: Value| json!({ "type": kind, "cwd": at("proj"), "timestamp": now(), "message": message });
    let write = |id: &str, file: &str| {
        let input = json!({ "file_path": at(file) });
        let call = json!([{ "type": "tool_use", "id": id, "name": "Write", "input": input }]);
        let done = json!([{ "type": "tool_result", "tool_use_id": id, "content": "ok" }]);
        let ask = json!({ "stop_reason": "tool_use", "content": call });
        [
            line("assistant", ask),
            line("user", json!({ "content": done })),
        ]
    };
    let shown = [
        "proj/in-project.png",
        "tmp/in-temp.png",
        "out/beside.png",
        "out/sub/below.png",
        // The profile folder is broad: only what is in the folder itself.
        "beside-profile.png",
        "shell/beside.png",
        "repo/shots/from-script.png",
    ];
    let hidden = [
        "repo/shots/page.html",
        "repo/link/elsewhere.png",
        "out/named.html",
        "other/elsewhere.png",
        "gone.png",
        // The command names a file that is not there.
        "untrue/beside.png",
    ];
    let names: Vec<String> = shown.iter().chain(&hidden).map(|n| at(n)).collect();
    let says = json!([{ "type": "text", "text": names.join("\n") }]);
    let mut lines = vec![line("user", json!({ "content": "go" }))];
    lines.extend(write("a", "out/wrote.txt"));
    lines.extend(write("b", "profile.txt"));
    lines.extend(write("d", "repo/src/wrote.rs"));
    let command = "cat > ../shell/typed.txt <<E\nx\nE\ncat > ../untrue/no.txt <<E\nE";
    let mut shell = write("c", "x");
    shell[0]["message"]["content"][0]["name"] = "Bash".into();
    shell[0]["message"]["content"][0]["input"] = json!({ "command": command });
    lines.extend(shell);
    lines.push(line(
        "assistant",
        json!({ "stop_reason": "end_turn", "content": says }),
    ));
    home.log("s1.jsonl", &lines);
    let temp = at("tmp");
    let server = Server::start(&home, &[("TEMP", &temp), ("TMP", &temp)]);
    let list = || {
        let answer = server.json("/api/refs?session=s1");
        answer["items"].as_array().unwrap().clone()
    };
    let items = list();
    for (name, preview) in shown
        .iter()
        .map(|n| (n, json!("image")))
        .chain(hidden.iter().map(|n| (n, Value::Null)))
    {
        let place = items.iter().position(|x| x["path"] == at(name)).unwrap();
        let x = &items[place];
        assert_eq!(x["preview"], preview, "{name}");
        let id = x["id"].as_str().unwrap();
        let file = server.get(&format!("/api/file?session=s1&ref={place}&id={id}"));
        let status = if preview.is_null() { 404 } else { 200 };
        assert_eq!(file.status, status, "{name}");
        let there = *name != "gone.png";
        assert_eq!(x["created"].is_string(), there, "{name}");
        assert_eq!(x["updated"].is_string(), there, "{name}");
    }

    let changed = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let file = fs::File::options().write(true).open(at("out/beside.png"));
    file.unwrap().set_modified(changed).unwrap();
    let items = list();
    let x = items.iter().find(|x| x["path"] == at("out/beside.png"));
    assert_eq!(x.unwrap()["updated"], "2023-11-14T22:13:20.000Z");
}

#[test]
fn closes_nothing_without_the_checks_or_in_a_session_that_runs_elsewhere() {
    let home = Home::new();
    home.log("s1.jsonl", &[typed(home.path())]);
    let server = Server::start(&home, &[]);
    let token = server.token();
    let (url, body) = (
        "/api/close-session",
        json!({ "session": "s1", "terminal": "s1" }).to_string(),
    );
    assert_eq!(server.send("GET", url, &[], "").status, 405);
    for (status, header) in [
        (401, ("cookie", "")),
        (403, ("x-open-token", "")),
        (403, ("origin", "http://evil.example")),
        (415, ("content-type", "text/plain")),
        (404, ("accept", "*/*")),
    ] {
        let reply = server.post(&token, url, &[header], &body);
        assert_eq!(reply.status, status, "{header:?}");
    }
    assert_eq!(server.post(&token, url, &[], "null").status, 404);
}

#[test]
fn hides_sessions_for_every_client_and_after_a_restart() {
    let home = Home::new();
    home.log("s1.jsonl", &[typed(home.path())]);
    home.log("s2.jsonl", &[typed(home.path())]);
    let hidden = |server: &Server| -> Vec<String> {
        let sessions = server.json("/api/runs")["sessions"].take();
        let sessions = sessions.as_array().unwrap().iter();
        let hidden = sessions.filter(|s| s["hidden"] == true);
        hidden.map(|s| s["id"].as_str().unwrap().into()).collect()
    };
    let url = "/api/hide";
    let body = |ids: Value, on: Value| json!({ "sessions": ids, "hidden": on }).to_string();
    {
        let server = Server::start(&home, &[]);
        let token = server.token();
        let hide = body(json!(["s1", "gone"]), json!(true));
        assert_eq!(server.send("GET", url, &[], "").status, 405);
        for (status, header) in [
            (401, ("cookie", "")),
            (403, ("x-open-token", "")),
            (403, ("origin", "http://evil.example")),
            (415, ("content-type", "text/plain")),
        ] {
            let reply = server.post(&token, url, &[header], &hide);
            assert_eq!(reply.status, status, "{header:?}");
        }
        for bad in [
            "null".into(),
            body(json!("s1"), json!(true)),
            body(json!([1]), json!(true)),
            body(json!(["s1"]), json!(null)),
        ] {
            assert_eq!(server.post(&token, url, &[], &bad).status, 400, "{bad}");
        }
        assert!(hidden(&server).is_empty());
        assert_eq!(server.post(&token, url, &[], &hide).status, 200);
        assert_eq!(hidden(&server), ["s1"]);
    }
    let server = Server::start(&home, &[]);
    assert_eq!(hidden(&server), ["s1"]);
    let show = body(json!(["s1"]), json!(false));
    assert_eq!(server.post(&server.token(), url, &[], &show).status, 200);
    assert!(hidden(&server).is_empty());
    // The log of a hidden session is not touched.
    assert!(home.0.join(".claude/projects/proj/s1.jsonl").exists());
}

#[test]
fn keeps_the_layout_of_the_panes_behind_the_guards() {
    let home = Home::new();
    home.log("s1.jsonl", &[typed(home.path())]);
    let url = "/api/layout";
    let layout = |rev: u64| json!({ "rev": rev, "tabs": [] }).to_string();
    {
        let server = Server::start(&home, &[]);
        let token = server.token();
        assert_eq!(server.send("GET", url, &[], "").status, 405);
        for (status, header) in [
            (401, ("cookie", "")),
            (403, ("x-open-token", "")),
            (403, ("origin", "http://evil.example")),
            (415, ("content-type", "text/plain")),
        ] {
            let reply = server.post(&token, url, &[header], &layout(0));
            assert_eq!(reply.status, status, "{header:?}");
        }
        for bad in [
            "null",
            "{}",
            r#"{"rev":-1,"tabs":[]}"#,
            r#"{"rev":0,"tabs":[{"id":"t","name":"","root":{"id":"p"}}]}"#,
            r#"{"rev":0,"tabs":[{"id":"t","name":"t","root":{"id":"C:\\x"}}]}"#,
        ] {
            assert_eq!(server.post(&token, url, &[], bad).status, 400, "{bad}");
        }
        let long = format!("{}{}", layout(0), " ".repeat(65 * 1024));
        assert_eq!(server.post(&token, url, &[], &long).status, 413);
        assert_eq!(server.json("/api/runs")["layout"]["rev"], 0);
        assert_eq!(server.post(&token, url, &[], &layout(0)).status, 200);
        // A window that has not read this change yet.
        assert_eq!(server.post(&token, url, &[], &layout(0)).status, 409);
    }
    let server = Server::start(&home, &[]);
    assert_eq!(server.json("/api/runs")["layout"]["rev"], 1);
}

#[test]
fn passes_the_prompt_to_the_command_as_one_argument() {
    let home = Home::new();
    home.log("here.jsonl", &[typed(home.path())]);
    let echo = home.put("echo.js", format!("{SERVE} {ECHO}"));
    let out = home.0.join("out.json");
    let command = json!([node(), echo, out]).to_string();
    let server = Server::start(
        &home,
        &[("OPEN_SESSION_CMD", &command), ("CLAUDECODE", "1")],
    );
    let token = server.token();
    let start = |tool: &str, prompt: &str| {
        let _ = fs::remove_file(&out);
        let body = json!({ "tool": tool, "prompt": prompt, "session": "here" }).to_string();
        let reply = server.post(&token, "/api/open-session", &[], &body);
        assert_eq!(reply.status, 200, "{}", reply.text);
        wait_for(&out).unwrap()
    };
    let nasty = "a \"quoted\" 'x' ; calc & echo %PATH% | $(y) `z` \\\" end\\\n--print\n\ttab é 漢";
    let ran = start("claude", nasty);
    assert_eq!(
        (&ran["cwd"], &ran["nested"]),
        (&json!(home.path()), &Value::Null)
    );
    let args = ran["args"].as_array().unwrap();
    // The hook for prompts, see asks.rs.
    assert_eq!(args[0], "--settings");
    let args = &args[2..];
    assert_eq!(
        (&args[0], args[1].as_str().unwrap().len()),
        (&json!("--session-id"), 36)
    );
    assert_eq!(args[2..], [json!("--"), json!(nasty)]);
    for (prompt, sent) in [
        (
            "--dangerously-skip-permissions do it",
            " --dangerously-skip-permissions do it",
        ),
        ("update", " update"),
        ("/review", "/review"),
    ] {
        assert_eq!(start("claude", prompt)["args"][5], sent);
    }
    let args = &start("opencode", nasty)["args"];
    let url = args[1].as_str().unwrap();
    assert!(args[0] == "--server" && url.starts_with("http://127.0.0.1:"));
    assert_eq!(args[2], format!("--prompt={nasty}"));
    assert_eq!(start("shell", "")["args"], json!([]));
}

#[test]
fn terminal_here_starts_a_shell_in_the_folder_that_the_server_knows() {
    let home = Home::new();
    for name in ["one", "two"] {
        fs::create_dir_all(home.0.join(name)).unwrap();
    }
    let (one, two) = (home.0.join("one"), home.0.join("two"));
    let (one, two) = (one.to_str().unwrap(), two.to_str().unwrap());
    home.log("s1.jsonl", &[typed(one)]);
    home.log("s2.jsonl", &[typed(two)]);
    let (echo, out) = (home.put("echo.js", ECHO), home.0.join("out.json"));
    let command = json!([node(), echo, out]).to_string();
    let server = Server::start(&home, &[("OPEN_SESSION_CMD", &command)]);
    let (token, url) = (server.token(), "/api/open-session");
    let start = |body: Value| {
        let _ = fs::remove_file(&out);
        let reply = server.post(&token, url, &[], &body.to_string());
        assert_eq!(reply.status, 200, "{}", reply.text);
        let terminal = serde_json::from_str::<Value>(&reply.text).unwrap()["terminal"].take();
        (terminal, wait_for(&out).unwrap())
    };
    let (source, _) = start(json!({ "prompt": "hi", "session": "s1" }));
    // The other paths and the command line in the request change nothing.
    let (shell, ran) = start(json!({
        "tool": "shell", "terminal": source, "session": "s2", "folder": two, "cwd": two,
        "args": ["x"], "command": "calc.exe", "prompt": "x",
    }));
    assert_eq!((&ran["cwd"], &ran["args"]), (&json!(one), &json!([])));
    // Also beside a shell, which has no recorded session.
    let (_, ran) = start(json!({ "tool": "shell", "terminal": shell }));
    assert_eq!(ran["cwd"], one);
    let (_, ran) = start(json!({ "tool": "shell", "session": "s2", "cwd": one }));
    assert_eq!((&ran["cwd"], &ran["args"]), (&json!(two), &json!([])));

    let _ = fs::remove_file(&out);
    let good = json!({ "tool": "shell", "terminal": source }).to_string();
    assert_eq!(server.send("GET", url, &[], "").status, 405);
    for (status, header) in [
        (401, ("cookie", "")),
        (403, ("x-open-token", "")),
        (403, ("origin", "http://evil.example")),
        (415, ("content-type", "text/plain")),
    ] {
        let reply = server.post(&token, url, &[header], &good);
        assert_eq!(reply.status, status, "{header:?}");
    }
    for bad in [
        json!({ "tool": "shell", "terminal": "nope", "session": "s1" }),
        json!({ "tool": "shell", "terminal": one }),
        json!({ "tool": "shell", "terminal": "" }),
        json!({ "tool": "shell", "session": "nope" }),
        json!({ "tool": "shell", "session": one }),
        json!({ "tool": "shell", "cwd": one }),
        // Only a shell starts beside a terminal.
        json!({ "tool": "claude", "prompt": "hi", "terminal": source }),
    ] {
        let reply = server.post(&token, url, &[], &bad.to_string());
        assert_eq!(reply.status, 404, "{bad}");
    }
    sleep(Duration::from_millis(500));
    assert!(!out.exists(), "nothing started");
}

#[test]
fn starts_in_a_new_folder_only_after_it_was_picked() {
    let home = Home::new();
    // No session is known, so the list of the page is empty.
    let new = home.0.join("new, é & 漢");
    fs::create_dir_all(&new).unwrap();
    let new = new.to_str().unwrap();
    // Stands for the folder window: prints what is in answer.txt, but not while the file "open" exists.
    let window = "const fs = require('fs'), dir = process.argv[2]; fs.writeFileSync(dir + '/asked', ''); (function wait() { if (fs.existsSync(dir + '/open')) return setTimeout(wait, 50); const [code, text] = JSON.parse(fs.readFileSync(dir + '/answer.txt')); if (code > 1) console.error(text); else process.stdout.write(text); process.exitCode = code; })()";
    let window = json!([node(), home.put("window.js", window), home.path()]).to_string();
    let (echo, out) = (home.put("echo.js", ECHO), home.0.join("out.json"));
    let command = json!([node(), echo, out]).to_string();
    let server = Server::start(
        &home,
        &[("PICK_FOLDER_CMD", &window), ("OPEN_SESSION_CMD", &command)],
    );
    let token = server.token();
    let (url, asked) = ("/api/pick-folder", home.0.join("asked"));

    assert_eq!(server.send("GET", url, &[], "").status, 405);
    for (status, header) in [
        (401, ("cookie", "")),
        (403, ("x-open-token", "")),
        (403, ("origin", "http://evil.example")),
        (403, ("host", "evil.example")),
        (415, ("content-type", "text/plain")),
    ] {
        let reply = server.post(&token, url, &[header], "{}");
        assert_eq!(reply.status, status, "{header:?}");
    }
    assert!(!asked.exists(), "no window without the checks");

    let pick = |code: u8, text: &str| {
        home.put("answer.txt", json!([code, text]).to_string());
        // A path in the request changes nothing.
        let body = json!({ "folder": home.path() }).to_string();
        let reply = server.post(&token, url, &[], &body);
        (
            reply.status,
            serde_json::from_str::<Value>(&reply.text).unwrap(),
        )
    };
    let start = |dir: &str| {
        let body = json!({ "prompt": "hi", "folder": dir }).to_string();
        server.post(&token, "/api/open-session", &[], &body).status
    };
    assert_eq!(start(new), 404, "not picked yet");
    assert_eq!(pick(0, ""), (200, json!({ "folder": null })));
    assert_eq!(pick(1, ""), (200, json!({ "folder": null })));
    let (status, failed) = pick(2, "it broke");
    assert_eq!(status, 500);
    assert!(failed["message"].as_str().unwrap().contains("it broke"));
    let file = home.put("file.txt", "x");
    let parent = home.0.parent().unwrap().to_str().unwrap();
    for refused in [
        home.path(), // the user profile of this server
        parent,
        "C:\\",
        &file,
        r"\\server.invalid\share",
        "relative",
    ] {
        let (status, body) = pick(0, refused);
        assert_eq!(status, 409, "{refused} {body}");
        assert_eq!(start(refused), 404, "{refused}");
    }
    assert_eq!(start(new), 404, "still not picked");
    assert!(!out.exists());

    // One window at a time, and the other requests go on.
    home.put("open", "");
    fs::remove_file(&asked).unwrap();
    std::thread::scope(|scope| {
        let first = scope.spawn(|| pick(0, new));
        for _ in 0..100 {
            if asked.exists() {
                break;
            }
            sleep(Duration::from_millis(50));
        }
        assert!(asked.exists());
        assert_eq!(server.post(&token, url, &[], "{}").status, 409);
        assert_eq!(server.get("/api/runs").status, 200);
        fs::remove_file(home.0.join("open")).unwrap();
        assert_eq!(first.join().unwrap(), (200, json!({ "folder": new })));
    });

    assert_eq!(start(&format!("{new}\\..")), 404, "only what was picked");
    assert_eq!(start(new), 200);
    assert_eq!(wait_for(&out).unwrap()["cwd"], new);

    let soon = home.0.join("soon");
    fs::create_dir_all(&soon).unwrap();
    let soon = soon.to_str().unwrap();
    assert_eq!(pick(0, soon).0, 200);
    fs::remove_dir(soon).unwrap();
    assert_eq!(start(soon), 409, "gone by now");
}

#[test]
fn resumes_a_session_by_its_id_alone() {
    let home = Home::new();
    home.log("here.jsonl", &[typed(home.path())]);
    let code = format!("{SERVE} {ECHO}; setInterval(() => {{}}, 1000)");
    let (echo, out) = (home.put("echo.js", code), home.0.join("out.json"));
    let command = json!([node(), echo, out]).to_string();
    let server = Server::start(&home, &[("OPEN_SESSION_CMD", &command)]);
    let token = server.token();
    let resume = |session: &str| {
        // Nothing but the id counts.
        let body = json!({ "resume": true, "session": session, "tool": "shell", "cwd": "C:\\", "prompt": "x" });
        server.post(&token, "/api/open-session", &[], &body.to_string())
    };
    assert_eq!(resume("nobody").status, 404);
    let reply = resume("here");
    assert_eq!(reply.status, 200, "{}", reply.text);
    let ran = wait_for(&out).unwrap();
    assert_eq!(ran["cwd"], json!(home.path()));
    // After --settings, the hook for prompts.
    assert_eq!(
        ran["args"].as_array().unwrap()[2..],
        [json!("--resume"), json!("here")]
    );
    let again = resume("here");
    assert_eq!(again.status, 409, "{}", again.text);
}

/// The prompts of a terminal that the app can answer.
fn asks(server: &Server, terminal: &str) -> Vec<Value> {
    let body = server.json("/api/runs");
    let mut sessions = body["sessions"].as_array().unwrap().iter();
    let row = sessions
        .find(|s| s["terminal"]["id"] == terminal)
        .unwrap()
        .clone();
    let asks = row["terminal"]["asks"].as_array();
    asks.cloned().unwrap_or_default()
}

/// Asks until there are so many.
fn wait_asks(server: &Server, terminal: &str, count: usize) -> Vec<Value> {
    for _ in 0..100 {
        let asks = asks(server, terminal);
        if asks.len() == count {
            return asks;
        }
        sleep(Duration::from_millis(50));
    }
    panic!("never {count} prompts");
}

#[test]
fn a_held_prompt_is_answered_once_and_only_by_the_page() {
    let home = Home::new();
    home.log("here.jsonl", &[typed(home.path())]);
    // Stands for claude: tells what it was given, and stays.
    let code = "require('fs').writeFileSync(process.argv[2], JSON.stringify({ args: process.argv.slice(3), secret: process.env.AGENT_DASHBOARD_ASK ?? null })); setInterval(() => {}, 1000)";
    let code = format!("{SERVE} {code}");
    let (script, out) = (home.put("claude.js", code), home.0.join("out.json"));
    let command = json!([node(), script, out]).to_string();
    let server = Server::start(&home, &[("OPEN_SESSION_CMD", &command)]);
    let token = server.token();
    let open = |tool: &str| {
        let _ = fs::remove_file(&out);
        let body = json!({ "tool": tool, "prompt": "hi", "session": "here" }).to_string();
        let reply = server.post(&token, "/api/open-session", &[], &body);
        let reply: Value = serde_json::from_str(&reply.text).unwrap();
        let terminal = reply["terminal"].as_str().unwrap().to_string();
        (terminal, wait_for(&out).unwrap())
    };
    for tool in ["shell", "opencode"] {
        let ran = open(tool).1;
        assert!(ran["secret"].is_null() && !ran["args"].to_string().contains("--settings"));
    }
    let (terminal, ran) = open("claude");
    let other = open("claude").1;
    let secret = ran["secret"].as_str().unwrap();
    assert!(secret.len() == 64 && other["secret"] != secret);
    let settings: Value = serde_json::from_str(ran["args"][1].as_str().unwrap()).unwrap();
    let hook = &settings["hooks"]["PermissionRequest"][0]["hooks"][0];
    let url = format!("http://{}/hook/permission", server.host);
    assert_eq!((&hook["type"], &hook["url"]), (&json!("http"), &json!(url)));
    assert!(!settings.to_string().contains(secret));

    let shell =
        json!({ "session_id": "x", "tool_name": "Bash", "tool_input": { "command": "echo 1" } })
            .to_string();
    let ask = |headers: &[(&str, &str)], body: &str| {
        let mut all = vec![("cookie", ""), ("content-type", "application/json")];
        all.extend(headers);
        server.send("POST", "/hook/permission", &all, body)
    };
    let mine = ("x-ask-secret", secret);
    // A page can hold a login, but not the secret, and it always sends an origin.
    let zeros = "0".repeat(64);
    assert_eq!(ask(&[], &shell).status, 401);
    assert_eq!(ask(&[("x-ask-secret", "")], &shell).status, 401);
    assert_eq!(ask(&[("x-ask-secret", &zeros)], &shell).status, 401);
    let page = format!("http://{}", server.host);
    assert_eq!(ask(&[mine, ("origin", &page)], &shell).status, 401);
    // Not held: broken, too large, or of a sub-agent.
    let large = json!({ "tool_name": "Write", "tool_input": { "content": "x".repeat(300_000) } });
    let sub = json!({ "tool_name": "Bash", "tool_input": { "command": "x" }, "agent_id": "a" });
    for body in ["{".to_string(), large.to_string(), sub.to_string()] {
        let reply = ask(&[mine], &body);
        assert_eq!((reply.status, &*reply.text), (200, ""));
    }

    let url = "/api/answer";
    let answer = |id: &Value, choice: Value| {
        let body = json!({ "terminal": terminal, "ask": id, "choice": choice }).to_string();
        server.post(&token, url, &[], &body).status
    };
    std::thread::scope(|threads| {
        let held = threads.spawn(|| ask(&[mine], &shell));
        let shown = wait_asks(&server, &terminal, 1).remove(0);
        assert_eq!(
            (&shown["kind"], &shown["detail"]),
            (&json!("permission"), &json!("echo 1"))
        );
        let id = &shown["id"];
        let body = json!({ "terminal": terminal, "ask": id, "choice": 0 }).to_string();
        assert_eq!(server.send("GET", url, &[], "").status, 405);
        // What claude and the programs that it starts can send: the secret, without the login.
        for (status, headers) in [
            (401, vec![mine, ("cookie", "")]),
            (401, vec![mine, ("cookie", ""), ("x-open-token", secret)]),
            (403, vec![mine, ("x-open-token", secret)]),
            (403, vec![mine, ("x-open-token", "")]),
            (403, vec![("origin", "http://evil.example")]),
            (415, vec![("content-type", "text/plain")]),
        ] {
            let reply = server.post(&token, url, &headers, &body);
            assert_eq!(reply.status, status, "{headers:?}");
        }
        assert_eq!(
            server
                .send("GET", "/api/runs", &[mine, ("cookie", "")], "")
                .status,
            401
        );
        assert_eq!(answer(&json!("nope"), json!(0)), 409);
        assert_eq!(answer(id, json!(2)), 400);
        assert_eq!(answer(id, json!("Allow once")), 400);
        let nowhere = json!({ "terminal": "nope", "ask": id, "choice": 0 }).to_string();
        assert_eq!(server.post(&token, url, &[], &nowhere).status, 404);
        // Nothing of that has answered it.
        assert_eq!(asks(&server, &terminal).len(), 1);
        assert_eq!(answer(id, json!(0)), 200);
        let reply: Value = serde_json::from_str(&held.join().unwrap().text).unwrap();
        let decision = &reply["hookSpecificOutput"]["decision"];
        assert_eq!(decision, &json!({ "behavior": "allow" }));
        assert_eq!(answer(id, json!(0)), 409);
        assert!(asks(&server, &terminal).is_empty());
    });

    // claude closes its request, as when "No" is chosen in the terminal.
    let mut socket = TcpStream::connect(&server.host).unwrap();
    let head = format!(
        "POST /hook/permission HTTP/1.1\r\nhost: {}\r\nx-ask-secret: {secret}\r\ncontent-length: {}\r\n\r\n{shell}",
        server.host,
        shell.len()
    );
    socket.write_all(head.as_bytes()).unwrap();
    let id = wait_asks(&server, &terminal, 1).remove(0)["id"].clone();
    drop(socket);
    wait_asks(&server, &terminal, 0);
    assert_eq!(answer(&id, json!(0)), 409);
}

#[test]
fn a_message_is_typed_only_with_the_checks_and_not_over_a_prompt() {
    let home = Home::new();
    home.log("here.jsonl", &[typed(home.path())]);
    // Stands for claude: tells its secret, and keeps what is typed to it.
    let code = "require('fs').writeFileSync(process.argv[2], JSON.stringify({ secret: process.env.AGENT_DASHBOARD_ASK ?? null })); let buf = ''; process.stdin.on('data', (d) => { buf += d.toString('latin1'); require('fs').writeFileSync(process.argv[3], buf); }); setInterval(() => {}, 1000)";
    let code = format!("{SERVE} {code}");
    let (script, out, input) = (
        home.put("claude.js", code),
        home.0.join("out.json"),
        home.0.join("in.txt"),
    );
    let command = json!([node(), script, out, input]).to_string();
    let server = Server::start(&home, &[("OPEN_SESSION_CMD", &command)]);
    let token = server.token();
    let open = |tool: &str| {
        let body = json!({ "tool": tool, "prompt": "hi", "session": "here" }).to_string();
        let reply = server.post(&token, "/api/open-session", &[], &body);
        let reply: Value = serde_json::from_str(&reply.text).unwrap();
        reply["terminal"].as_str().unwrap().to_string()
    };
    let terminal = open("claude");
    let secret = wait_for(&out).unwrap()["secret"]
        .as_str()
        .unwrap()
        .to_string();
    let shell = open("shell");
    let url = "/api/message";
    let msg = |t: &str, text: &str| json!({ "terminal": t, "text": text }).to_string();
    let zeros = "0".repeat(64);
    assert_eq!(server.send("GET", url, &[], "").status, 405);
    assert_eq!(
        server.post(&token, url, &[("cookie", "")], &msg(&terminal, "hi")).status,
        401
    );
    assert_eq!(
        server.post(&token, url, &[("x-open-token", &zeros)], &msg(&terminal, "hi")).status,
        403
    );
    assert_eq!(
        server.post(&token, url, &[("origin", "http://evil.example")], &msg(&terminal, "hi")).status,
        403
    );
    assert_eq!(server.post(&token, url, &[], &msg(&shell, "hi")).status, 409);
    assert_eq!(server.post(&token, url, &[], &msg(&terminal, "   ")).status, 400);
    assert_eq!(server.post(&token, url, &[], &msg(&terminal, "a\u{1b}b")).status, 400);
    assert_eq!(server.post(&token, url, &[], &msg(&terminal, &"x".repeat(13_000))).status, 413);
    assert_eq!(server.post(&token, url, &[], &msg("nope", "hi")).status, 404);

    let hook =
        json!({ "session_id": "x", "tool_name": "Bash", "tool_input": { "command": "echo 1" } })
            .to_string();
    let mine = ("x-ask-secret", secret.as_str());
    std::thread::scope(|threads| {
        let held = threads.spawn(|| {
            server.send("POST", "/hook/permission", &[mine, ("content-type", "application/json")], &hook)
        });
        let id = wait_asks(&server, &terminal, 1).remove(0)["id"]
            .as_str()
            .unwrap()
            .to_string();
        // A prompt waits, so nothing is typed over it.
        assert_eq!(server.post(&token, url, &[], &msg(&terminal, "hello")).status, 409);
        assert!(fs::read_to_string(&input).unwrap_or_default().is_empty());
        let body = json!({ "terminal": terminal, "ask": id, "choice": 0 }).to_string();
        assert_eq!(server.post(&token, "/api/answer", &[], &body).status, 200);
        held.join().unwrap();
        // Now it goes, as one paste.
        assert_eq!(server.post(&token, url, &[], &msg(&terminal, "hello world")).status, 200);
    });
    let mut text = String::new();
    for _ in 0..100 {
        text = fs::read_to_string(&input).unwrap_or_default();
        if text.contains("hello world") {
            break;
        }
        sleep(Duration::from_millis(50));
    }
    assert!(text.contains("hello world"), "{text:?}");
}

#[test]
fn a_free_text_answer_reaches_the_hook() {
    let home = Home::new();
    home.log("here.jsonl", &[typed(home.path())]);
    let code = "require('fs').writeFileSync(process.argv[2], JSON.stringify({ secret: process.env.AGENT_DASHBOARD_ASK ?? null })); setInterval(() => {}, 1000)";
    let code = format!("{SERVE} {code}");
    let (script, out) = (home.put("claude.js", code), home.0.join("out.json"));
    let command = json!([node(), script, out]).to_string();
    let server = Server::start(&home, &[("OPEN_SESSION_CMD", &command)]);
    let token = server.token();
    let body = json!({ "tool": "claude", "prompt": "hi", "session": "here" }).to_string();
    let reply: Value =
        serde_json::from_str(&server.post(&token, "/api/open-session", &[], &body).text).unwrap();
    let terminal = reply["terminal"].as_str().unwrap().to_string();
    let secret = wait_for(&out).unwrap()["secret"]
        .as_str()
        .unwrap()
        .to_string();
    let hook = json!({ "session_id": "x", "tool_name": "AskUserQuestion", "tool_input": { "questions": [
        { "question": "Colour?", "header": "C", "multiSelect": false, "options": [{ "label": "Red", "description": "" }] } ] } }).to_string();
    let mine = ("x-ask-secret", secret.as_str());
    std::thread::scope(|threads| {
        let held = threads.spawn(|| {
            server.send("POST", "/hook/permission", &[mine, ("content-type", "application/json")], &hook)
        });
        let id = wait_asks(&server, &terminal, 1).remove(0)["id"]
            .as_str()
            .unwrap()
            .to_string();
        let answer = |choice: Value| {
            let body = json!({ "terminal": terminal, "ask": id, "choice": choice }).to_string();
            server.post(&token, "/api/answer", &[], &body).status
        };
        assert_eq!(answer(json!(["   "])), 400);
        assert_eq!(answer(json!(["Green"])), 200);
        let reply: Value = serde_json::from_str(&held.join().unwrap().text).unwrap();
        assert_eq!(
            reply["hookSpecificOutput"]["decision"]["updatedInput"]["answers"],
            json!({ "Colour?": "Green" })
        );
    });
}

#[test]
fn never_runs_a_program_planted_in_the_session_folder() {
    let home = Home::new();
    let folder = |name: &str| {
        let dir = home.0.join(name);
        fs::create_dir_all(&dir).unwrap();
        // node, which refuses the arguments, so that only where it is found counts
        fs::copy(node(), dir.join("claude.exe")).unwrap();
        dir
    };
    let (project, bin) = (folder("project"), folder("bin"));
    home.log("here.jsonl", &[typed(project.to_str().unwrap())]);
    let body = json!({ "prompt": "run me", "session": "here" }).to_string();
    let start = |path: &str| {
        let server = Server::start(&home, &[("PATH", path)]);
        let reply = server.post(&server.token(), "/api/open-session", &[], &body);
        (reply.status, reply.text)
    };
    let relative = r";.;project;..\project;";
    for path in ["", relative] {
        let (status, text) = start(path);
        assert_eq!(status, 500, "{path}");
        assert!(text.contains("claude was not found on the PATH"), "{text}");
    }
    let (status, text) = start(&format!("{relative};{}", bin.display()));
    assert_eq!(status, 200, "{text}");
}

#[test]
fn serves_opencode_sessions_beside_claude_code_ones() {
    let home = Home::new();
    home.log("c1.jsonl", &[typed(home.path())]);
    // The time columns are filled by SQLite, so the rows are always recent.
    let db = home.0.join("oc.db");
    let ms = "CAST(unixepoch('subsec') * 1000 AS integer) - 60000";
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute_batch(&format!(
            r#"CREATE TABLE session (id text, parent_id text, title text, directory text, time_created integer, time_updated integer, time_archived integer);
            CREATE TABLE message (id text, session_id text, time_created integer, data text);
            CREATE TABLE part (id text, message_id text, session_id text, data text, time_updated integer);
            INSERT INTO session VALUES ('ses_a', NULL, 'hello', 'C:\', {ms}, {ms}, NULL);
            INSERT INTO message VALUES ('m1', 'ses_a', 1, '{{"role":"user"}}'), ('m2', 'ses_a', 2, '{{"role":"assistant","finish":"stop","time":{{"completed":5}}}}');
            INSERT INTO part VALUES ('p1', 'm1', 'ses_a', '{{"type":"text","text":"hello"}}', {ms}), ('p2', 'm2', 'ses_a', '{{"type":"text","text":"hi"}}', {ms});"#
        ))
        .unwrap();
    let ids = |server: &Server| -> Vec<Value> {
        let body = server.json("/api/runs");
        body["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["id"].clone())
            .collect()
    };
    let server = Server::start(&home, &[("OPENCODE_DB_PATH", db.to_str().unwrap())]);
    assert_eq!(ids(&server), ["c1", "ses_a"]);
    let gone = server.post(&server.token(), "/api/take-over", &[], "{}");
    assert_eq!(gone.status, 404);
    assert_eq!(
        server.json("/api/session?id=ses_a"),
        json!({ "request": "hello", "result": "hi", "question": null })
    );
    // Its folder is known too; only the missing program stops it.
    let body = json!({ "tool": "opencode", "prompt": "hi", "session": "ses_a" }).to_string();
    let reply = server.post(&server.token(), "/api/open-session", &[], &body);
    assert_eq!(reply.status, 500, "{}", reply.text);

    let without = Server::start(&home, &[]);
    assert_eq!(ids(&without), ["c1"]);
}

#[test]
fn shows_the_files_and_sub_agents_of_opencode_by_the_same_rules() {
    let home = Home::new();
    home.log("c1.jsonl", &[typed(home.path())]);
    let put = |file: &str, content: &str| home.put(file, content).replace('/', "\\");
    let wrote = put("else/wrote.html", "<p>w</p>");
    let beside = put("else/beside.png", "png");
    let page = put("else/named.html", "<p>n</p>");
    let away = put("away/named.png", "png");
    let secret = put("work/.env.png", "png");
    let own = put("work/own.png", "png");
    fs::create_dir_all(home.0.join("tmp")).unwrap();
    let work = home.0.join("work").to_str().unwrap().to_string();
    let db = home.0.join("oc.db");
    let sql = rusqlite::Connection::open(&db).unwrap();
    let ms = "CAST(unixepoch('subsec') * 1000 AS integer) - 60000";
    sql.execute_batch(&format!(
        r#"CREATE TABLE session (id text, parent_id text, title text, directory text, time_created integer, time_updated integer, time_archived integer);
        CREATE TABLE message (id text, session_id text, time_created integer, data text);
        CREATE TABLE part (id text, message_id text, session_id text, data text, time_updated integer);
        INSERT INTO session VALUES ('ses_a', NULL, 'hello', '{work}', {ms}, {ms}, NULL), ('ses_kid', 'ses_a', 'kid', '{work}', {ms}, {ms}, NULL);
        INSERT INTO message VALUES ('m1', 'ses_a', 1, '{{"role":"user"}}'), ('m2', 'ses_kid', 2, '{{"role":"user"}}'), ('m3', 'ses_kid', 3, '{{"role":"assistant","finish":"stop","time":{{"completed":5}}}}');"#
    ))
    .unwrap();
    let report = [&beside, &page, &away, &secret, &own].map(|f| format!("- {f}"));
    let report = report.join("\n");
    let write = json!({ "type": "tool", "tool": "write", "state": { "status": "completed",
        "input": { "filePath": wrote }, "metadata": { "exists": false }, "time": { "start": 1, "end": 2 } } });
    let text = |text: &str| json!({ "type": "text", "text": text });
    for (id, message, session, part) in [
        ("p1", "m1", "ses_a", text("hello")),
        ("p2", "m2", "ses_kid", text("the brief")),
        ("p3", "m3", "ses_kid", write),
        ("p4", "m3", "ses_kid", text(&report)),
    ] {
        let sent = "INSERT INTO part VALUES (?, ?, ?, ?, 1)";
        sql.execute(sent, [id, message, session, &part.to_string()])
            .unwrap();
    }
    drop(sql);

    let temp = home.0.join("tmp").to_str().unwrap().to_string();
    let server = Server::start(
        &home,
        &[
            ("OPENCODE_DB_PATH", db.to_str().unwrap()),
            ("TEMP", &temp),
            ("TMP", &temp),
        ],
    );
    let run = server.json("/api/run?id=ses_kid&session=ses_a");
    assert_eq!(
        run,
        json!({ "id": "ses_kid", "prompt": "the brief", "report": report, "files": [] })
    );
    for asked in [
        "id=ses_kid&session=c1",
        "id=ses_a&session=ses_a",
        "id=ses_kid",
    ] {
        assert_eq!(server.get(&format!("/api/run?{asked}")).status, 404);
    }

    let body = server.json("/api/refs?session=ses_a");
    assert_eq!(body["agents"][0]["id"], "ses_kid");
    let items = body["items"].as_array().unwrap();
    assert_eq!(items.len(), 6, "{items:?}");
    for (i, item) in items.iter().enumerate() {
        assert_eq!(item["by"][0]["agent"], "ses_kid");
        let shown = [&wrote, &beside, &own].iter().any(|f| item["path"] == ***f);
        assert_eq!(!item["preview"].is_null(), shown, "{item}");
        let id = item["id"].as_str().unwrap();
        let file = |id: &str| server.get(&format!("/api/file?session=ses_a&ref={i}&id={id}"));
        assert_eq!(file(id).status, if shown { 200 } else { 404 }, "{item}");
        assert_eq!(file("0000000000000000").status, 404);
    }
    // A server that was restarted makes the list again.
    let fresh = Server::start(
        &home,
        &[
            ("OPENCODE_DB_PATH", db.to_str().unwrap()),
            ("TEMP", &temp),
            ("TMP", &temp),
        ],
    );
    let at = items.iter().position(|i| i["path"] == *own).unwrap();
    let id = items[at]["id"].as_str().unwrap();
    let reply = fresh.get(&format!("/api/file?session=ses_a&ref={at}&id={id}"));
    assert_eq!((reply.status, &*reply.text), (200, "png"));
}

/// The Workflows page, with the real runner. No agent CLI is on the PATH, so a run starts and its first step fails.
#[test]
fn a_workflow_is_checked_saved_run_and_deleted_only_with_the_right_checks() {
    let home = Home::new();
    let work = home.0.join("work & more");
    fs::create_dir_all(&work).unwrap();
    let cwd = work.to_str().unwrap();
    home.log("s1.jsonl", &[typed(cwd)]);
    let path = Path::new(&node()).parent().unwrap().to_path_buf();
    let server = Server::start(&home, &[("PATH", path.to_str().unwrap())]);
    let page = server.get("/workflows");
    let (_, rest) = page
        .text
        .split_once("name=\"open-token\" content=\"")
        .unwrap();
    let token = &rest[..64];
    let data = home.0.join("AppData/Local/agent-dashboard");
    let file = |name: &str| data.join("workflows").join(name);
    let names = || {
        let all = server.json("/api/workflows")["flows"].clone();
        let all = all.as_array().unwrap().iter();
        all.map(|f| f["name"].as_str().unwrap().to_string())
            .collect::<Vec<_>>()
    };
    assert_eq!(names(), ["feature"]);

    let flow = |prompt: &str| {
        json!({ "steps": [{ "id": "a", "tool": "claude", "prompt": prompt }] }).to_string()
    };
    let good = json!({ "name": "mine", "text": flow("{input}"), "places": [[0, 0], [5, -5.5]] });
    let run = json!({ "name": "feature", "task": "x", "session": "s1" });
    for (url, body) in [
        ("/api/workflow-save", &good),
        ("/api/workflow-delete", &json!({ "name": "feature" })),
        ("/api/workflow-run", &run),
        ("/api/workflow-stop", &json!({ "run": "r" })),
    ] {
        assert_eq!(server.send("GET", url, &[], "").status, 405);
        for (status, header) in [
            (401, ("cookie", "")),
            (403, ("x-open-token", "")),
            (403, ("origin", "http://evil.example")),
            (403, ("origin", "")),
            (403, ("host", "evil.example")),
            (415, ("content-type", "text/plain")),
        ] {
            let reply = server.post(token, url, &[header], &body.to_string());
            assert_eq!(reply.status, status, "{url} {header:?}");
        }
    }
    for url in ["/api/workflows", "/api/workflow-runs", "/api/workflow-call"] {
        for (status, header) in [
            (401, ("cookie", "")),
            (403, ("origin", "http://evil.example")),
            (403, ("sec-fetch-site", "cross-site")),
        ] {
            assert_eq!(
                server.send("GET", url, &[header], "").status,
                status,
                "{url}"
            );
        }
    }
    assert_eq!(names(), ["feature"]);
    assert!(!data.join("flows").exists(), "nothing ran");

    let post = |url: &str, body: Value| {
        let reply = server.post(token, url, &[], &body.to_string());
        let body: Value = serde_json::from_str(&reply.text).unwrap();
        (reply.status, body)
    };
    let save = |change: Value| {
        let mut body = good.clone();
        for (key, value) in change.as_object().unwrap() {
            body[key] = value.clone();
        }
        post("/api/workflow-save", body)
    };
    for name in [
        "../mine",
        r"..\mine",
        "a/b",
        "C:mine",
        "mine.json",
        "",
        ".",
        "nul",
        "-x",
        "a\u{0}",
    ] {
        assert_eq!(save(json!({ "name": name })).0, 400, "{name:?}");
        let was = json!({ "was": name, "changed": 1 });
        assert_eq!(save(was).0, 400, "was {name:?}");
        let (status, _) = post("/api/workflow-delete", json!({ "name": name }));
        assert_eq!(status, 400, "{name:?}");
        let body = json!({ "name": name, "task": "x", "session": "s1" });
        assert_eq!(post("/api/workflow-run", body).0, 404, "{name:?}");
    }
    // The runner says what is wrong, and nothing is left of it.
    for (text, why) in [
        (flow("{nope}"), "unknown reference {nope}"),
        (flow(""), "prompt required"),
        (r#"{"steps":[]}"#.into(), "non-empty"),
        ("not JSON".into(), "JSON"),
    ] {
        let (status, body) = save(json!({ "text": text }));
        assert_eq!(status, 400);
        assert!(body["message"].as_str().unwrap().contains(why), "{body}");
    }
    assert_eq!(save(json!({ "places": [["x", 1]] })).0, 400);
    assert_eq!(fs::read_dir(data.join("workflows")).unwrap().count(), 1);

    let (status, body) = save(json!({}));
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        fs::read_to_string(file("mine.json")).unwrap(),
        flow("{input}")
    );
    let known = server.json("/api/workflows")["flows"][1].clone();
    assert_eq!(
        (&known["name"], &known["places"]),
        (&json!("mine"), &json!([[0.0, 0.0], [5.0, -5.5]]))
    );
    assert_eq!(known["changed"], body["changed"]);
    // Another flow has the name, or the file is not the one that the page read.
    assert_eq!(save(json!({})).0, 409);
    assert_eq!(save(json!({ "name": "MINE" })).0, 409);
    assert_eq!(save(json!({ "was": "mine", "changed": 1 })).0, 409);
    let renamed = json!({ "name": "other", "was": "mine", "changed": known["changed"] });
    assert_eq!(save(renamed).0, 200);
    assert_eq!(names(), ["feature", "other"]);
    assert!(!file("mine.places.json").exists());

    for (bad, status) in [
        (json!({ "name": "gone", "task": "x", "session": "s1" }), 404),
        (
            json!({ "name": "other", "task": " ", "session": "s1" }),
            400,
        ),
        (
            json!({ "name": "other", "task": "x", "session": "no" }),
            404,
        ),
        (json!({ "name": "other", "task": "x", "folder": cwd }), 404),
        (json!({ "name": "other", "task": "x" }), 404),
    ] {
        assert_eq!(post("/api/workflow-run", bad.clone()).0, status, "{bad}");
    }
    assert!(!data.join("flows").exists(), "nothing ran");
    let task = "--cwd \"& calc\n%PATH%";
    let body = json!({ "name": "other", "task": task, "session": "s1" });
    let (status, body) = post("/api/workflow-run", body);
    assert_eq!(status, 200, "{body}");
    let id = body["run"].as_str().unwrap();
    let mut shown = Value::Null;
    for _ in 0..100 {
        shown = server.json("/api/workflow-runs")["runs"][0].clone();
        if shown["status"] != "running" {
            break;
        }
        sleep(Duration::from_millis(50));
    }
    assert_eq!(
        (&shown["id"], &shown["status"], &shown["name"]),
        (&json!(id), &json!("failed"), &json!("other"))
    );
    assert_eq!(
        (&shown["task"], &shown["cwd"], &shown["fromSession"]),
        (&json!(task), &json!(cwd), &json!(false))
    );
    assert_eq!(shown["calls"][0]["call"], "01-a");
    let call = server.json(&format!("/api/workflow-call?run={id}&call=01-a"));
    assert_eq!(call["prompt"], task);
    for query in [
        "run=..&call=01-a",
        "run=../flows&call=01-a",
        &format!("run={id}&call=../01-a"),
        &format!("run={id}"),
    ] {
        let reply = server.get(&format!("/api/workflow-call?{query}"));
        assert_eq!(reply.status, 404, "{query}");
    }

    assert_eq!(
        post("/api/workflow-delete", json!({ "name": "other" })).0,
        200
    );
    assert_eq!(names(), ["feature"]);
    assert!(!file("other.places.json").exists());
}

/// The runner ends its own agents (flows/run.test.mjs). The server only asks it, with a file in the folder of the run.
#[test]
fn a_run_is_stopped_through_its_folder_and_only_while_it_runs() {
    let home = Home::new();
    let server = Server::start(&home, &[]);
    let token = server.token();
    let data = home.0.join("AppData/Local/agent-dashboard");
    let runs = data.join("flows");
    let write = |id: &str, change: Value| {
        // The pid is that of the server: it must not matter.
        let mut summary = json!({ "pid": server.process.id(), "finished": null, "error": null, "calls": [
            { "call": "01-a", "tool": "claude", "status": "running" },
        ] });
        for (key, value) in change.as_object().unwrap() {
            summary[key] = value.clone();
        }
        fs::create_dir_all(runs.join(id)).unwrap();
        fs::write(runs.join(id).join("summary.json"), summary.to_string()).unwrap();
    };
    let stop = |run: &str| {
        let body = json!({ "run": run }).to_string();
        let reply = server.post(&token, "/api/workflow-stop", &[], &body);
        let body: Value = serde_json::from_str(&reply.text).unwrap();
        (reply.status, body["message"].as_str().unwrap().to_string())
    };
    write("live", json!({}));
    write("ended", json!({ "finished": 1 }));
    write("dead", json!({}));
    let old = std::time::SystemTime::now() - Duration::from_secs(120);
    let file = fs::File::options()
        .write(true)
        .open(runs.join("dead/summary.json"));
    file.unwrap().set_modified(old).unwrap();
    // A run outside of the folder of the runs.
    fs::create_dir_all(data.join("outside")).unwrap();
    fs::copy(
        runs.join("live/summary.json"),
        data.join("outside/summary.json"),
    )
    .unwrap();
    for bad in [
        "",
        ".",
        "..",
        "../outside",
        r"..\outside",
        "live/../../outside",
        "live/",
        "gone",
        data.join("outside").to_str().unwrap(),
    ] {
        assert_eq!(stop(bad).0, 404, "{bad:?}");
    }
    assert_eq!(stop("ended").0, 409);
    let (status, why) = stop("dead");
    assert!(status == 409 && why.contains("no sign of life"), "{why}");
    for id in ["live", "ended", "dead"] {
        assert!(!runs.join(id).join("stop").exists(), "{id}");
    }
    assert!(!data.join("outside/stop").exists());

    std::thread::scope(|scope| {
        // Stands for the runner.
        scope.spawn(|| {
            for _ in 0..200 {
                if runs.join("live/stop").exists() {
                    let calls =
                        json!([{ "call": "01-a", "tool": "claude", "status": "stopped" }]);
                    let end = json!({ "finished": 1, "stopped": true, "error": "Stopped.", "calls": calls });
                    return write("live", end);
                }
                sleep(Duration::from_millis(50));
            }
        });
        assert_eq!(stop("live").0, 200);
    });
    let all = server.json("/api/workflow-runs")["runs"].clone();
    let live = all.as_array().unwrap().iter().find(|r| r["id"] == "live");
    let live = live.unwrap();
    assert_eq!(
        (&live["status"], &live["calls"][0]["status"]),
        (&json!("stopped"), &json!("stopped"))
    );
}

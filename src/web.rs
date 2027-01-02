//! The Sessions and Skills pages, the API of the Sessions page, and the guard in front of every address.

use std::{
    collections::HashSet,
    io::Write,
    path::PathBuf,
    sync::{Arc, LazyLock, Mutex, MutexGuard, atomic::Ordering},
    time::Duration,
};

use axum::{
    Json, Router,
    body::{Body, to_bytes},
    extract::{Query, Request, State},
    http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
    routing::{any, get, post},
};
use serde::Serialize;
use serde_json::{Value, json};

use crate::{
    asks::{self, Refused},
    auth::{self, Access, Device, same},
    codex, codex_refs, files,
    flows::{self, NotStopped},
    hidden::Hidden,
    history::Ask,
    js,
    layout::{Layout, Layouts, Unsaved},
    live::LiveReader,
    opencode::Opencode,
    pick,
    refs::{self, List},
    runs::{Histories, Live, Scan, Scanner, Session},
    stop,
    tailscale::{Seen, Visit},
    terminals::{Saved, Start, Terminal, Terminals, Tool},
    workflows::{self, Wrong},
};

const MAX_BODY: usize = 64 * 1024;
/// Of a hook. More than what is held, because a refused body shows as an error in the terminal.
const MAX_HOOK: usize = 16 * 1024 * 1024;
const BODY_TIME: Duration = Duration::from_secs(30);
const MAX_LISTS: usize = 20;
const MAX_PROMPT: usize = 12_000; // a Windows command line holds 32,767 characters, and quotes are escaped

pub struct Sessions {
    /// Only the Sessions and Workflows pages get this, so only those can open a session, a folder or a file, or
    /// start a workflow. New on every start.
    token: String,
    /// The folder of Claude Code.
    claude: PathBuf,
    /// The runs of flows/run.mjs, see flows.rs.
    flows: PathBuf,
    terminals: Arc<Terminals>,
    live: LiveReader,
    scanner: Mutex<Scanner>,
    /// What `reopen` read, for a page that cannot wait for all logs. None once they are read.
    early: Mutex<Option<(Vec<Session>, Arc<Live>)>>,
    opencode: Mutex<Opencode>,
    /// The References list last sent for each session, so that a place in it means what the page shows.
    lists: Mutex<Vec<(String, Arc<List>)>>,
    histories: Mutex<Histories>,
    hidden: Mutex<Hidden>,
    layouts: Mutex<Layouts>,
    /// Held while the folder dialog is open, so that there is only one.
    dialog: tokio::sync::Mutex<()>,
    /// The folders that the user picked in the dialog: the only paths that a request may name.
    picked: Mutex<HashSet<String>>,
}

type App = Arc<Sessions>;
type Pairs = Query<Vec<(String, String)>>;
pub type Reply = (StatusCode, String);

pub fn router(token: String, terminals: Arc<Terminals>) -> (Arc<Sessions>, Router) {
    if let Err(e) = workflows::prepare() {
        let _ = writeln!(std::io::stderr(), "No first workflow: {e}.");
    }
    let home = std::env::home_dir().unwrap_or_default();
    // OPENCODE_DB_PATH replaces the database in tests.
    let db = std::env::var_os("OPENCODE_DB_PATH")
        .filter(|p| !p.is_empty())
        .map_or_else(
            || home.join(".local/share/opencode/opencode.db"),
            PathBuf::from,
        );
    let app = Arc::new(Sessions {
        token,
        claude: home.join(".claude"),
        flows: auth::folder().join("flows"),
        terminals,
        live: LiveReader::claude(),
        scanner: Mutex::default(),
        early: Mutex::default(),
        opencode: Mutex::new(Opencode::new(db)),
        lists: Mutex::default(),
        histories: Mutex::default(),
        hidden: Mutex::new(Hidden::load(auth::folder().join("hidden-sessions.json"))),
        layouts: Mutex::new(Layouts::load(auth::folder().join("layout.json"))),
        dialog: tokio::sync::Mutex::default(),
        picked: Mutex::default(),
    });
    let asset = |content_type: &'static str, body: &'static str| {
        get(move || async move { ([(header::CONTENT_TYPE, content_type)], body) })
    };
    const SCRIPT: &str = "text/javascript; charset=utf-8";
    // Addresses of the removed pages.
    let moved = || any(|| async { (StatusCode::FOUND, [(header::LOCATION, "/")]) });
    let router = Router::new()
        .route("/", get(sessions_page))
        .route(
            "/skills",
            get(|headers: HeaderMap| async move {
                page(include_str!("../public/skills.html"), "", &headers)
            }),
        )
        .route("/workflows", get(workflows_page))
        .route("/nav.js", asset(SCRIPT, include_str!("../public/nav.js")))
        // The runner has the same file.
        .route(
            "/validate.mjs",
            asset(SCRIPT, include_str!("../flows/validate.mjs")),
        )
        .route(
            "/history.js",
            asset(SCRIPT, include_str!("../public/history.js")),
        )
        .route("/refs.js", asset(SCRIPT, include_str!("../public/refs.js")))
        .route("/draw.js", asset(SCRIPT, include_str!("../public/draw.js")))
        .route("/md.js", asset(SCRIPT, include_str!("../public/md.js")))
        .route(
            "/panes.js",
            asset(SCRIPT, include_str!("../public/panes.js")),
        )
        .route("/term.js", asset(SCRIPT, include_str!("../public/term.js")))
        .route(
            "/vendor/xterm.js",
            asset(SCRIPT, include_str!("../static/vendor/xterm.js")),
        )
        .route(
            "/vendor/addon-fit.js",
            asset(SCRIPT, include_str!("../static/vendor/addon-fit.js")),
        )
        .route(
            "/vendor/xterm.css",
            asset(
                "text/css; charset=utf-8",
                include_str!("../static/vendor/xterm.css"),
            ),
        )
        .route("/runs", moved())
        // The page of the first version, with one terminal.
        .route("/terminal", moved())
        .route("/variants/{*rest}", moved())
        .route("/api/runs", get(runs))
        .route("/api/run", get(run))
        .route("/api/session", get(session))
        .route("/api/refs", get(references))
        .route("/api/history", get(history))
        .route("/api/file", get(file))
        .route("/api/workflows", get(list_workflows))
        .route("/api/workflow-runs", get(workflow_runs))
        .route("/api/workflow-call", get(workflow_call))
        .route("/api/workflow-save", any(post_workflow_save))
        .route("/api/workflow-delete", any(post_workflow_delete))
        .route("/api/workflow-run", any(post_workflow_run))
        .route("/api/workflow-stop", any(post_workflow_stop))
        .route("/api/open-session", any(post_session))
        .route("/api/pick-folder", any(post_pick))
        .route("/api/stop", any(post_stop))
        .route("/api/close-session", any(post_close))
        .route("/api/answer", any(post_answer))
        .route("/api/message", any(post_message))
        .route("/api/hide", any(post_hide))
        .route("/api/layout", any(post_layout))
        .route(asks::HOOK_PATH, post(hold_prompt))
        .route("/api/open-folder", any(post_folder))
        .route("/api/open-file", any(post_file))
        .with_state(app.clone());
    (app, router)
}

pub struct Gate {
    pub port: u16,
    pub access: Arc<Access>,
    pub seen: Arc<Seen>,
}

/// Whether `tailscale serve` or another proxy passed this request on. serve always sets X-Forwarded-Host,
/// and removes the Tailscale-User-* headers that the client sent.
pub fn proxied(headers: &HeaderMap) -> bool {
    headers.keys().map(HeaderName::as_str).any(|name| {
        name == "forwarded" || name.starts_with("x-forwarded-") || name.starts_with("tailscale-")
    })
}

/// What a page of this server sends as Origin. The guard has checked the Host: a .ts.net name is only there in
/// a remote request, and those come over HTTPS.
pub fn own_origin(headers: &HeaderMap) -> String {
    let host = headers.get(header::HOST).and_then(|v| v.to_str().ok());
    let host = host.unwrap_or("");
    let scheme = if host.ends_with(".ts.net") {
        "https"
    } else {
        "http"
    };
    format!("{scheme}://{host}")
}

/// In front of every address.
pub async fn guard(State(gate): State<Arc<Gate>>, mut request: Request, next: Next) -> Response {
    let api = request.uri().path().starts_with("/api/");
    let mut response = match admit(&gate, &request, api) {
        Ok(None) => next.run(request).await,
        Ok(Some(device)) => {
            let visit = Visit::note(&gate.seen, request.headers(), &device);
            let extensions = request.extensions_mut();
            if let Some(visit) = visit {
                extensions.insert(visit);
            }
            extensions.insert(device.clone());
            extensions.insert(skills::HostChecked);
            tokio::select! {
                response = next.run(request) => response,
                // Its body can still be on the way.
                () = gate.access.ended(&device) => not_logged_in(api, true),
            }
        }
        Err(mut refused) => {
            // A client that never reads its answers cannot keep a connection.
            let close = HeaderValue::from_static("close");
            refused.headers_mut().insert(header::CONNECTION, close);
            *refused
        }
    };
    let headers = response.headers_mut();
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    if api {
        headers.insert(
            "cross-origin-resource-policy",
            HeaderValue::from_static("same-origin"),
        );
    }
    response
}

/// Ok holds the device of a remote request. Err holds the answer to a request that goes no further.
fn admit(gate: &Gate, request: &Request, api: bool) -> Result<Option<Device>, Box<Response>> {
    let refuse = |response: Response| Err(Box::new(response));
    // An unreadable value is not the same as a missing one, so it becomes "".
    let text = |name| {
        let value = request.headers().get(name);
        value.map(|v| v.to_str().unwrap_or(""))
    };
    let path = request.uri().path();
    let read = matches!(*request.method(), Method::GET | Method::HEAD);
    let remote = gate.access.remote();
    let remote = remote.filter(|_| proxied(request.headers()));
    if let Some(remote) = &remote {
        // serve passes on the Host that the client sent, so another device can also name 127.0.0.1 here.
        let right = text("host") == Some(&remote.host)
            && text("tailscale-user-login") == Some(&remote.user)
            && path != "/ws/dash"
            && path != asks::HOOK_PATH;
        if !right {
            return refuse(StatusCode::FORBIDDEN.into_response());
        }
    }
    // The Host check stops a web page from reaching this through DNS rebinding.
    let port = gate.port;
    let own = format!("127.0.0.1:{port}");
    if remote.is_none() && text("host") != Some(&own) {
        // Another program can answer for "localhost" on [::1], so only 127.0.0.1 is used.
        if text("host") == Some(&format!("localhost:{port}")) && read && !api {
            let to = [(header::LOCATION, format!("http://{own}{path}"))];
            return refuse((StatusCode::FOUND, to).into_response());
        }
        return refuse(StatusCode::FORBIDDEN.into_response());
    }

    if path == "/ws/dash" {
        // Not for a browser, which always sends an Origin with this kind of request.
        let known = text("origin").is_none()
            && text(crate::DASH_CODE).is_some_and(|code| gate.access.redeem_dash(code));
        return if known {
            Ok(None)
        } else {
            refuse(StatusCode::UNAUTHORIZED.into_response())
        };
    }

    if path == asks::HOOK_PATH && text("origin").is_none() {
        // hold_prompt checks the secret, which works for nothing else.
        return Ok(None);
    }

    let cookies = request.headers().get_all(header::COOKIE).iter();
    let mut cookies = cookies.filter_map(|c| c.to_str().ok());
    // The login of this computer is the same for every browser, so it does not count for a remote one.
    let (known, device) = if remote.is_some() {
        let device = cookies.find_map(|c| gate.access.device(c));
        (device.is_some(), device)
    } else {
        (cookies.any(|c| gate.access.known(c)), None)
    };
    if path == "/login" && read {
        let query = request.uri().query().unwrap_or("");
        let code = query.split('&').find_map(|p| p.strip_prefix("code="));
        let to = [(header::LOCATION, "/"), (header::CACHE_CONTROL, "no-store")];
        if known {
            return refuse((StatusCode::FOUND, to).into_response());
        }
        let access = &gate.access;
        let cookie = if remote.is_some() {
            let right = code.is_some_and(|code| access.redeem_remote(code));
            right.then(|| access.new_device(text("user-agent").unwrap_or("")))
        } else {
            let right = code.is_some_and(|code| access.redeem(code));
            right.then(|| Ok(access.cookie()))
        };
        if let Some(cookie) = cookie {
            let Ok(cookie) = cookie else {
                return refuse(StatusCode::INTERNAL_SERVER_ERROR.into_response());
            };
            let cookie = [(header::SET_COOKIE, cookie)];
            return refuse((StatusCode::FOUND, to, cookie).into_response());
        }
    }
    if !known {
        return refuse(not_logged_in(api, remote.is_some()));
    }

    // These stop another site from calling or embedding the API.
    // A POST has its own Origin check, with a message for the page.
    let own_origin = text("origin").is_none_or(|o| o == own_origin(request.headers()));
    let own_site = matches!(text("sec-fetch-site"), None | Some("same-origin" | "none"));
    if api && request.method() != Method::POST && !(own_origin && own_site) {
        return refuse(StatusCode::FORBIDDEN.into_response());
    }
    Ok(device)
}

fn not_logged_in(api: bool, remote: bool) -> Response {
    let uncached = [(header::CACHE_CONTROL, "no-store")];
    if api {
        let body = Json(json!({ "message": "Log in first." }));
        return (StatusCode::UNAUTHORIZED, uncached, body).into_response();
    }
    let headers = [
        (header::CONTENT_TYPE, "text/html; charset=utf-8"),
        (
            header::CONTENT_SECURITY_POLICY,
            "default-src 'none'; style-src 'unsafe-inline'; frame-ancestors 'none'",
        ),
    ];
    let html = include_str!("../public/login.html").replacen(
        "{{LINK_COMMAND}}",
        if remote {
            "agent-dashboard-rs --remote-link"
        } else {
            "agent-dashboard-rs --link"
        },
        1,
    );
    (StatusCode::UNAUTHORIZED, uncached, headers, html).into_response()
}

async fn sessions_page(State(app): State<App>, headers: HeaderMap) -> Response {
    page(include_str!("../public/index.html"), &app.token, &headers)
}

async fn workflows_page(State(app): State<App>, headers: HeaderMap) -> Response {
    let html = include_str!("../public/workflows.html");
    page(html, &app.token, &headers)
}

/// The name of this computer. The same dashboard can be open for several computers, so every page shows it.
static HOST: LazyLock<String> = LazyLock::new(|| {
    // ponytail: Windows cuts this one after 15 characters. GetComputerNameExW has the whole name.
    let name = if cfg!(windows) {
        std::env::var("COMPUTERNAME").unwrap_or_default()
    } else {
        std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default()
    };
    // It goes into the HTML.
    let plain = |c: &char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_');
    let name: String = name.trim().chars().take_while(plain).collect();
    match name.as_str() {
        "" => "this computer".into(),
        name => name.to_ascii_lowercase(),
    }
});

/// `asked` holds the headers of the request.
pub fn page(html: &str, token: &str, asked: &HeaderMap) -> Response {
    let Ok(nonce) = crate::new_token() else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    // Only the scripts in our own files run: those carry the nonce, which is new for every answer.
    // The pages set inline styles.
    let policy = format!(
        "default-src 'none'; script-src 'nonce-{nonce}'; style-src 'unsafe-inline'; img-src 'self' data:; connect-src 'self'; frame-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'"
    );
    // Not cached and not framed: the token stays current, and no other site can lay this page under a click.
    let headers: [(HeaderName, &str); 3] = [
        (header::CONTENT_TYPE, "text/html; charset=utf-8"),
        (header::CACHE_CONTROL, "no-store"),
        (header::CONTENT_SECURITY_POLICY, &policy),
    ];
    let os = match std::env::consts::OS {
        "windows" => "Windows",
        "linux" => "Linux",
        other => other,
    };
    let (flag, remote) = if proxied(asked) {
        (r#"<span class="flag">remote</span>"#, " (remote)")
    } else {
        ("", "")
    };
    let host = &*HOST;
    let badge =
        format!(r#"<span class="host" translate="no"><span>{host} · {os}</span>{flag}</span>"#);
    let html = html
        .replace("{{NONCE}}", &nonce)
        .replacen("{{HOST}}", &format!("{host}{remote}"), 1)
        .replacen("{{HOST_BADGE}}", &badge, 1)
        .replacen("{{OS}}", std::env::consts::OS, 1)
        .replacen("{{OPEN_TOKEN}}", token, 1);
    (headers, html).into_response()
}

/// Runs file and database work outside the threads that serve requests.
pub async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    tokio::task::spawn_blocking(work).await.ok()
}

impl Sessions {
    /// Opens again what ran in the panes when the last server ended, in the same places. A pane whose
    /// program cannot be opened again stays as an empty one.
    // ponytail: one after the other, before the first request. A program that hangs at its start holds the page up.
    pub async fn reopen(self: &Arc<Self>) {
        let layouts = || self.layouts.lock().unwrap_or_else(|e| e.into_inner());
        let placed = layouts().terminals();
        let mut saved = self.terminals.saved();
        let own = saved.iter().map(|old| &old.id);
        let own: HashSet<_> = own.filter(|id| placed.contains(*id)).cloned().collect();
        let in_shell = |old: &Saved| old.shell.as_ref().is_some_and(|id| own.contains(id));
        saved.retain(|old| own.contains(&old.id) || in_shell(old));
        let mut lost = HashSet::new();
        if !saved.is_empty() {
            let live = self.live.run().await;
            let known = Arc::new(live.clone().unwrap_or_default());
            // Only these, as the page waits for this and reading all logs can take many seconds.
            let only = saved.iter().filter_map(|old| old.session.clone()).collect();
            let logs = self.claude.join("projects");
            let then = known.clone();
            let scan = move || {
                let scan = Scanner::only(only).scan(&logs, js::now(), &then);
                scan.sessions
            };
            let sessions = blocking(scan).await.unwrap_or_default();
            let mut sessions = self.with_others(sessions).await;
            let mut used = HashSet::new();
            for old in saved {
                let twice = old.session.clone().is_some_and(|id| !used.insert(id));
                let start = match start_again(&old, &sessions, live.as_ref()) {
                    _ if twice => Err("another pane has its session".into()),
                    start => start,
                };
                let opened = match start {
                    Ok(mut start) => {
                        let shell = old.shell.as_ref();
                        start.shell = shell.and_then(|id| self.terminals.running(id));
                        self.terminals.start_as(old.id.clone(), start).await
                    }
                    Err(e) => Err(e),
                };
                if let Err(e) = opened {
                    let name = old.tool.name();
                    let _ = writeln!(std::io::stderr(), "A pane of {name} is empty now: {e}.");
                    lost.insert(old.id);
                }
            }
            sessions.retain(|s| used.contains(&s.id));
            *self.early() = Some((sessions, known));
        }
        layouts().reopened(&self.terminals.ids(), &lost);
    }

    fn early(&self) -> MutexGuard<'_, Option<(Vec<Session>, Arc<Live>)>> {
        self.early.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Claude Code only.
    async fn scan(self: &Arc<Self>) -> Scan {
        let live = self.live.read().await;
        self.scan_with(live).await
    }

    async fn scan_with(self: &Arc<Self>, live: Arc<Live>) -> Scan {
        let app = self.clone();
        blocking(move || {
            // A panic while parsing leaves the cache usable: entries are added whole.
            let mut scanner = app.scanner.lock().unwrap_or_else(|e| e.into_inner());
            scanner.scan(&app.claude.join("projects"), js::now(), &live)
        })
        .await
        .unwrap_or_default()
    }

    /// Recorded sessions, including those available as working directories for new terminals.
    async fn recorded_sessions(self: &Arc<Self>, live: Arc<Live>) -> Vec<Session> {
        let sessions = self.scan_with(live).await.sessions;
        self.with_others(sessions).await
    }

    /// Adds those of opencode and Codex.
    async fn with_others(self: &Arc<Self>, mut sessions: Vec<Session>) -> Vec<Session> {
        sessions.extend(self.opencode(|o| o.sessions(js::now())).await);
        for codex in blocking(codex::sessions).await.unwrap_or_default() {
            if !sessions.iter().any(|s| s.id == codex.id) {
                sessions.push(codex);
            }
        }
        sessions
    }

    /// Everything that is listed, with the terminals that run here.
    async fn sessions(self: &Arc<Self>) -> Vec<Session> {
        let live = self.live.read().await;
        let mut sessions = self.recorded_sessions(live.clone()).await;
        self.terminals.show(&mut sessions, &live);
        sessions
    }

    async fn opencode<T: Default + Send + 'static>(
        self: &Arc<Self>,
        read: impl FnOnce(&mut Opencode) -> T + Send + 'static,
    ) -> T {
        let app = self.clone();
        blocking(move || read(&mut app.opencode.lock().unwrap_or_else(|e| e.into_inner())))
            .await
            .unwrap_or_default()
    }

    /// A file is named by session, agent and its place in that agent's list. A path in the request is never used.
    async fn recorded(self: &Arc<Self>, session: &str, agent: &str, index: &str) -> Option<String> {
        let at: usize = index.parse().ok()?;
        if index.len() > 6 || at.to_string() != index {
            return None;
        }
        let scan = self.scan().await;
        scan.exact(agent, session)?.files().get(at).cloned()
    }

    /// The References list, and for opencode the rest of the answer of /api/refs.
    async fn list_refs(self: &Arc<Self>, session: &str) -> Option<(Arc<List>, Option<Value>)> {
        let known = self.scan().await.refs(session).cloned();
        let (extras, sources) = match known {
            Some(sources) => (None, sources),
            None if codex::valid_id(session) => {
                let id = session.to_string();
                let sources = blocking(move || codex_refs::sources(&id)).await??;
                (None, sources)
            }
            None => {
                let id = session.to_string();
                let found = self.opencode(move |o| o.extras(&id, js::now())).await;
                found.map(|(extras, sources)| (Some(extras), sources))?
            }
        };
        let list = Arc::new(blocking(move || refs::references(&sources)).await?);
        let mut lists = self.lists.lock().unwrap_or_else(|e| e.into_inner());
        lists.retain(|(id, _)| id != session);
        lists.push((session.into(), list.clone()));
        if lists.len() > MAX_LISTS {
            lists.remove(0);
        }
        Some((list, extras))
    }

    /// The file that a request names by session and place: in an agent's list, or in the References list.
    /// There `id` must match too, as that list changes order.
    async fn named(self: &Arc<Self>, text: impl Fn(&str) -> Option<String>) -> Option<Named> {
        let get = |name| text(name).unwrap_or_default();
        let session = get("session");
        let Some(place) = text("ref") else {
            let (agent, index) = (get("agent"), get("file"));
            return Some(Named::Written(
                self.recorded(&session, &agent, &index).await?,
            ));
        };
        let at: usize = place.parse().ok()?;
        if place.len() > 6 || at.to_string() != place {
            return None;
        }
        let id = get("id");
        let known = {
            let lists = self.lists.lock().unwrap_or_else(|e| e.into_inner());
            let mut lists = lists.iter();
            lists.find(|(id, _)| *id == session).map(|l| l.1.clone())
        };
        let list = match known {
            Some(list) => list,
            None => self.list_refs(&session).await?.0,
        };
        list.file(at, &id)?;
        Some(Named::Listed(list, at))
    }
}

enum Named {
    /// The path of a file that an agent wrote.
    Written(String),
    /// A place in the References list.
    Listed(Arc<List>, usize),
}

impl Named {
    fn path(&self) -> &str {
        match self {
            Self::Written(path) => path,
            Self::Listed(list, at) => &list.items[*at].path,
        }
    }

    fn shown(&self) -> Option<files::Shown> {
        match self {
            Self::Written(path) => files::previewable(path),
            Self::Listed(list, at) => list.shown(&list.items[*at]),
        }
    }
}

/// With `?first`, which a page asks for when it opens, this does not wait for all logs after a restart.
async fn runs(State(app): State<App>, query: Pairs) -> Response {
    #[derive(Serialize)]
    struct Body {
        sessions: Vec<Session>,
        layout: Layout,
        #[serde(flatten)]
        first: Option<First>,
    }
    #[derive(Serialize)]
    struct First {
        /// Only the sessions with a terminal are here. The others need another request.
        partial: bool,
        /// A page has shown a terminal, so opening one could change its size for somebody.
        viewed: bool,
    }
    let first = query.iter().any(|(key, _)| key == "first");
    // First, so that every terminal in it is among the sessions.
    let layout = {
        let layouts = app.layouts.lock().unwrap_or_else(|e| e.into_inner());
        layouts.now()
    };
    let early = if first { app.early().clone() } else { None };
    let first = first.then(|| First {
        partial: early.is_some(),
        viewed: app.terminals.viewed.load(Ordering::Relaxed),
    });
    let mut sessions = match early {
        Some((mut sessions, live)) => {
            app.terminals.show(&mut sessions, &live);
            sessions.retain(|s| s.terminal.is_some());
            sessions
        }
        None => {
            let sessions = app.sessions().await;
            *app.early() = None;
            sessions
        }
    };
    sessions.sort_by(|a, b| b.last_activity.cmp(&a.last_activity));
    {
        let hidden = app.hidden.lock().unwrap_or_else(|e| e.into_inner());
        for session in &mut sessions {
            session.hidden = hidden.has(&session.id);
        }
    }
    let root = app.flows.clone();
    let steps = blocking(move || flows::read(&root, js::now())).await;
    flows::nest(&mut sessions, steps.unwrap_or_default());
    let shown = sessions.iter().filter(|s| !s.hidden);
    let shown = shown.filter_map(|s| s.terminal.as_ref());
    // The layout has the shell, also while an agent has its pane.
    let shown = shown.map(|t| t.shell.as_ref().unwrap_or(&t.id).clone());
    let layout = layout.keep(&shown.collect());
    let body = Body {
        sessions,
        layout,
        first,
    };
    Json(body).into_response()
}

fn param<'a>(query: &'a Pairs, name: &str) -> &'a str {
    let found = query.iter().find(|(key, _)| key == name);
    found.map_or("", |(_, value)| value)
}

/// The step of a flow run that is listed as this sub-agent.
async fn flow_step(app: &App, session: &str, agent: &str) -> Option<flows::Step> {
    let (root, session, agent) = (app.flows.clone(), session.to_string(), agent.to_string());
    let find = move || flows::find(&root, js::now(), &session, &agent);
    blocking(find).await.flatten()
}

async fn run(State(app): State<App>, query: Pairs) -> Response {
    let (id, session) = (param(&query, "id"), param(&query, "session"));
    if let Some(step) = flow_step(&app, session, id).await {
        let (prompt, report) = step.prompt_and_report();
        let body = json!({ "id": id, "prompt": prompt, "report": report, "files": [] });
        return Json(body).into_response();
    }
    let scan = app.scan().await;
    // Looked up by id in the listed set, never by path.
    let Some(detail) = scan.detail(id, session).cloned() else {
        let (child, parent) = (id.to_string(), session.to_string());
        let found = if codex::valid_id(session) && codex::valid_id(id) {
            blocking(move || codex::run(&child, &parent))
                .await
                .flatten()
        } else {
            app.opencode(move |o| o.run(&child, &parent, js::now()))
                .await
                .map(|(prompt, report)| (prompt, report, false))
        };
        return found.map_or_else(
            || StatusCode::NOT_FOUND.into_response(),
            |(prompt, report, encrypted)| {
                let mut body = json!({ "id": id, "prompt": prompt, "report": report, "files": [] });
                if encrypted {
                    body["promptEncrypted"] = json!(true);
                }
                Json(body).into_response()
            },
        );
    };
    let body = blocking(move || {
        let files = detail.files().iter().map(|f| {
            let preview = files::previewable(f).map(|p| p.preview);
            json!({ "name": js::basename(f), "path": f, "preview": preview })
        });
        let files: Vec<Value> = files.collect();
        json!({ "id": detail.id, "prompt": detail.prompt(), "report": detail.report(), "files": files })
    });
    match body.await {
        Some(body) => Json(body).into_response(),
        None => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

async fn session(State(app): State<App>, query: Pairs) -> Response {
    let id = param(&query, "id").to_string();
    let chat = match app.scan().await.chat(&id) {
        Some(chat) => Some(chat),
        None => {
            let key = id.clone();
            match app.opencode(move |o| o.chat(&key, js::now())).await {
                Some(chat) => Some(chat),
                None => blocking(move || codex::chat(&id)).await.flatten(),
            }
        }
    };
    chat.map_or_else(
        || StatusCode::NOT_FOUND.into_response(),
        |chat| Json(chat).into_response(),
    )
}

async fn references(State(app): State<App>, query: Pairs) -> Response {
    let id = param(&query, "session").to_string();
    let body = match app.list_refs(&id).await {
        Some((list, extras)) => {
            let mut body = extras.unwrap_or_else(|| json!({ "skills": list.skills }));
            body["items"] = json!(list.items);
            Some(body)
        }
        None => None,
    };
    body.map_or_else(
        || StatusCode::NOT_FOUND.into_response(),
        |body| Json(body).into_response(),
    )
}

/// The steps of a main chat (without `agent`) or a sub-agent, newest first, or with `step` the details of one.
async fn history(State(app): State<App>, query: Pairs) -> Response {
    let get = |name| param(&query, name).to_string();
    let (mut session, mut agent, step) = (get("session"), get("agent"), get("step"));
    // A step of a flow run has a session of its own, and its steps are those of that main chat.
    if let Some(own) = flow_step(&app, &session, &agent)
        .await
        .and_then(|s| s.session)
    {
        (session, agent) = (own, String::new());
    }
    let some = |name| Some(get(name)).filter(|id| !id.is_empty());
    let ask = Ask {
        before: some("before"),
        through: some("through"),
    };
    // Found by id among what is listed, never by path.
    let body = match app.scan().await.log(&session, &agent) {
        Some(log) => {
            let app = app.clone();
            let read = move || {
                let mut known = app.histories.lock().unwrap_or_else(|e| e.into_inner());
                if step.is_empty() {
                    let page = known.page(&log.file, log.main, log.status, &ask);
                    return page.map(|page| json!(page));
                }
                let found = known.detail(&log.file, log.main, &step);
                found.map(|found| json!(found))
            };
            blocking(read).await.flatten()
        }
        None if codex::valid_id(&session) => {
            blocking(move || crate::codex_history::read(&session, &agent, &step, &ask))
                .await
                .flatten()
        }
        None => {
            let read = move |o: &mut Opencode| {
                let now = js::now();
                if step.is_empty() {
                    let page = o.history(&session, &agent, &ask, now);
                    return page.map(|page| json!(page));
                }
                let found = o.step(&session, &agent, &step, now);
                found.map(|found| json!(found))
            };
            app.opencode(read).await
        }
    };
    body.map_or_else(
        || StatusCode::NOT_FOUND.into_response(),
        |body| Json(body).into_response(),
    )
}

async fn file(State(app): State<App>, query: Pairs) -> Response {
    let text = |name: &str| {
        let found = query.iter().find(|(key, _)| key == name);
        found.map(|(_, value)| value.clone())
    };
    let Some(known) = app.named(text).await else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let read = move || {
        let shown = known.shown()?;
        Some((shown.content_type, std::fs::read(shown.real).ok()?))
    };
    let Some((content_type, body)) = blocking(read).await.flatten() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    // Written by an agent, so untrusted: no scripts, no network, and no use by other sites.
    let headers = [
        (header::CONTENT_TYPE, content_type),
        (
            header::CONTENT_SECURITY_POLICY,
            "sandbox; default-src 'none'; style-src 'unsafe-inline'; img-src data:; frame-ancestors 'self'",
        ),
        (header::CACHE_CONTROL, "no-store"),
    ];
    (headers, body).into_response()
}

/// Every POST address starts a program, so every check must pass before the body is read.
pub async fn guarded(
    token: &str,
    method: Method,
    headers: &HeaderMap,
    body: Body,
) -> Result<Value, Reply> {
    let fail = |status, message: &str| Err((status, message.to_string()));
    let text = |name| {
        headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
    };
    if method != Method::POST {
        return fail(StatusCode::METHOD_NOT_ALLOWED, "POST only.");
    }
    if text("origin") != own_origin(headers) {
        return fail(StatusCode::FORBIDDEN, "Wrong origin.");
    }
    if !same(text("x-open-token"), token) {
        return fail(
            StatusCode::FORBIDDEN,
            "The dashboard was restarted. Reload this page and try again.",
        );
    }
    let kind = text("content-type").split(';').next().unwrap_or("");
    if !kind.eq_ignore_ascii_case("application/json") {
        return fail(StatusCode::UNSUPPORTED_MEDIA_TYPE, "JSON only.");
    }
    let bytes = match tokio::time::timeout(BODY_TIME, to_bytes(body, MAX_BODY)).await {
        Ok(Ok(bytes)) => bytes,
        Ok(Err(_)) => return fail(StatusCode::PAYLOAD_TOO_LARGE, "Too large."),
        Err(_) => return fail(StatusCode::REQUEST_TIMEOUT, "Too slow."),
    };
    serde_json::from_slice(&bytes).or_else(|_| fail(StatusCode::BAD_REQUEST, "Bad JSON."))
}

pub fn answer((status, message): Reply) -> Response {
    // An unread body would otherwise keep the connection busy.
    let headers = [(header::CONNECTION, "close")];
    (status, headers, Json(json!({ "message": message }))).into_response()
}

async fn post_session(
    State(app): State<App>,
    method: Method,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let opened = match guarded(&app.token, method, &headers, body).await {
        Ok(body) => open_session(&app, &body).await,
        Err(refused) => Err(refused),
    };
    started(opened)
}

fn started(result: Result<Arc<Terminal>, Reply>) -> Response {
    match result {
        Ok(terminal) => Json(json!({ "terminal": terminal.id })).into_response(),
        Err(refused) => answer(refused),
    }
}

/// The answer names the folder, or null after Cancel.
async fn post_pick(
    State(app): State<App>,
    method: Method,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let picked = match guarded(&app.token, method, &headers, body).await {
        Ok(_) => pick_folder(&app).await,
        Err(refused) => Err(refused),
    };
    match picked {
        Ok(folder) => Json(json!({ "folder": folder })).into_response(),
        Err(refused) => answer(refused),
    }
}

async fn pick_folder(app: &App) -> Result<Option<String>, Reply> {
    let Ok(_only) = app.dialog.try_lock() else {
        let message = "The folder window is already open.";
        return Err((StatusCode::CONFLICT, message.into()));
    };
    let picked = pick::ask().await.map_err(|e| {
        let message = format!("Could not choose a folder: {e}");
        (StatusCode::INTERNAL_SERVER_ERROR, message)
    })?;
    let Some(dir) = picked else {
        return Ok(None);
    };
    let dir = files::for_session(&dir).map_err(|why| (StatusCode::CONFLICT, why.into()))?;
    let mut known = app.picked.lock().unwrap_or_else(|e| e.into_inner());
    known.insert(dir.clone());
    Ok(Some(dir))
}

async fn post_folder(
    State(app): State<App>,
    method: Method,
    headers: HeaderMap,
    body: Body,
) -> Response {
    answer(match guarded(&app.token, method, &headers, body).await {
        Ok(body) => open_folder(&app, &body).await,
        Err(refused) => refused,
    })
}

async fn post_file(
    State(app): State<App>,
    method: Method,
    headers: HeaderMap,
    body: Body,
) -> Response {
    answer(match guarded(&app.token, method, &headers, body).await {
        Ok(body) => open_file(&app, &body).await,
        Err(refused) => refused,
    })
}

async fn post_stop(
    State(app): State<App>,
    method: Method,
    headers: HeaderMap,
    body: Body,
) -> Response {
    answer(match guarded(&app.token, method, &headers, body).await {
        Ok(body) => stop_work(&app, &body).await,
        Err(refused) => refused,
    })
}

/// Stops one sub-agent, or the main chat if none is named. Only of a session whose terminal is here.
async fn stop_work(app: &App, body: &Value) -> Reply {
    let sessions = app.sessions().await;
    let known = sessions.into_iter().find(|s| body["session"] == *s.id);
    let shown = known.as_ref().and_then(|s| s.terminal.as_ref());
    let terminal = shown.and_then(|t| app.terminals.running(&t.id));
    let (Some(session), Some(terminal)) = (known, terminal) else {
        let message = "That session does not run in this app.";
        return (StatusCode::NOT_FOUND, message.into());
    };
    let agent = match &body["agent"] {
        Value::Null => None,
        id => match session.agents.iter().position(|a| *id == *a.id) {
            Some(at) => Some(at),
            None => return (StatusCode::NOT_FOUND, "Unknown sub-agent.".into()),
        },
    };
    let works = agent.map_or(session.main_working, |at| session.agents[at].runs());
    if !works {
        let message = "Nothing sent: it is not working now.";
        return (StatusCode::CONFLICT, message.into());
    }
    // On its own, so that a page that goes away does not leave the keys half pressed.
    let work = tokio::spawn(async move {
        let agent = agent.map(|at| &session.agents[at]);
        stop::stop(&terminal, &session, agent).await
    });
    match work.await {
        Ok(Ok(done)) => (StatusCode::OK, done),
        Ok(Err(why)) => (StatusCode::CONFLICT, why),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn post_close(
    State(app): State<App>,
    method: Method,
    headers: HeaderMap,
    body: Body,
) -> Response {
    answer(match guarded(&app.token, method, &headers, body).await {
        Ok(body) => close_session(&app, &body).await,
        Err(refused) => refused,
    })
}

/// Ends the program in a terminal of this server. It is named by terminal, not by session:
/// Claude Code can go on to another session in the same terminal.
async fn close_session(app: &App, body: &Value) -> Reply {
    let terminal = app
        .terminals
        .running(body["terminal"].as_str().unwrap_or(""));
    let Some(terminal) = terminal else {
        let message = "That session does not run in this app.";
        return (StatusCode::NOT_FOUND, message.into());
    };
    let closed = match terminal.tool {
        Tool::Shell => "Shell closed.",
        _ => "Session closed.",
    };
    // On its own, so that a page that goes away does not leave it half closed.
    match tokio::spawn(async move { terminal.end().await }).await {
        Ok(true) => (StatusCode::OK, closed.into()),
        Ok(false) => {
            let message = "It did not end. Try again, or end it in its terminal.";
            (StatusCode::INTERNAL_SERVER_ERROR, message.into())
        }
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

/// The hook of a claude in a terminal here. The answer waits until the user gives one in the app.
/// An empty answer decides nothing: then only the terminal asks.
async fn hold_prompt(State(app): State<App>, headers: HeaderMap, body: Body) -> Response {
    let close = [(header::CONNECTION, "close")];
    let secret = headers.get(asks::SECRET_HEADER);
    let secret = secret.and_then(|v| v.to_str().ok()).unwrap_or("");
    let Some(terminal) = app.terminals.by_secret(secret) else {
        return (StatusCode::UNAUTHORIZED, close).into_response();
    };
    let read = tokio::time::timeout(BODY_TIME, to_bytes(body, MAX_HOOK)).await;
    let input = read.ok().and_then(Result::ok);
    let input = input.filter(|bytes| bytes.len() <= asks::MAX_INPUT);
    let input = input.and_then(|bytes| serde_json::from_slice(&bytes).ok());
    let place = app.terminals.holding.try_acquire();
    let reply = match (input, place) {
        (Some(input), Ok(_place)) => match terminal.asks.hold(input) {
            Some(waiting) => waiting.answer().await,
            None => None,
        },
        _ => None,
    };
    match reply {
        Some(reply) => (close, Json(reply)).into_response(),
        None => close.into_response(),
    }
}

async fn post_answer(
    State(app): State<App>,
    method: Method,
    headers: HeaderMap,
    body: Body,
) -> Response {
    answer(match guarded(&app.token, method, &headers, body).await {
        Ok(body) => answer_prompt(&app, body).await,
        Err(refused) => refused,
    })
}

/// Answers a prompt of claude or opencode with the numbers of the choices. Nothing is typed.
async fn answer_prompt(app: &App, body: Value) -> Reply {
    let terminal = body["terminal"].as_str().unwrap_or("");
    let Some(terminal) = app.terminals.running(terminal) else {
        let message = "That session does not run in this app.";
        return (StatusCode::NOT_FOUND, message.into());
    };
    if terminal.tool == Tool::Codex {
        return (
            StatusCode::CONFLICT,
            "Answer directly in the Codex terminal.".into(),
        );
    }
    if terminal.tool == Tool::Claude {
        terminal.asks.settle(&*app.live.fresh().await);
    }
    // On its own, so that a page that goes away does not leave it half sent.
    let work = tokio::spawn(async move {
        let id = body["ask"].as_str().unwrap_or("");
        terminal.answer(id, &body["choice"]).await
    });
    match work.await {
        Ok(Ok(())) => (StatusCode::OK, "Answered.".into()),
        Ok(Err(Refused::Gone)) => {
            let message = "Nothing sent: that prompt does not wait any more.";
            (StatusCode::CONFLICT, message.into())
        }
        Ok(Err(Refused::Choice)) => {
            let message = "Nothing sent: choose or write an answer for each question.";
            (StatusCode::BAD_REQUEST, message.into())
        }
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn post_message(
    State(app): State<App>,
    method: Method,
    headers: HeaderMap,
    body: Body,
) -> Response {
    answer(match guarded(&app.token, method, &headers, body).await {
        Ok(body) => send_message(&app, body).await,
        Err(refused) => refused,
    })
}

/// Sends a new message to the program in a terminal of this server. Nothing is sent while a prompt waits.
async fn send_message(app: &App, body: Value) -> Reply {
    let terminal = body["terminal"].as_str().unwrap_or("");
    let Some(terminal) = app.terminals.running(terminal) else {
        let message = "That session does not run in this app.";
        return (StatusCode::NOT_FOUND, message.into());
    };
    let text = body["text"].as_str().unwrap_or("");
    if js::trim(text).is_empty() {
        return (StatusCode::BAD_REQUEST, "Write a message first.".into());
    }
    if text.encode_utf16().count() > asks::MAX_TEXT {
        let message = format!("The message is over {} characters.", asks::MAX_TEXT);
        return (StatusCode::PAYLOAD_TOO_LARGE, message);
    }
    // A control character could end the paste early or press a key of its own.
    if text
        .chars()
        .any(|c| c.is_control() && c != '\n' && c != '\t')
    {
        let message = "The message has a character that cannot be sent.";
        return (StatusCode::BAD_REQUEST, message.into());
    }
    if terminal.tool == Tool::Claude {
        terminal.asks.settle(&*app.live.fresh().await);
    }
    let text = text.to_string();
    // On its own, so that a page that goes away does not leave it half sent.
    let work = tokio::spawn(async move { terminal.message(&text).await });
    match work.await {
        Ok(Ok(())) => (StatusCode::OK, "Sent.".into()),
        Ok(Err(why)) => (StatusCode::CONFLICT, why.to_string()),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn post_hide(
    State(app): State<App>,
    method: Method,
    headers: HeaderMap,
    body: Body,
) -> Response {
    answer(match guarded(&app.token, method, &headers, body).await {
        Ok(body) => hide_sessions(&app, body).await,
        Err(refused) => refused,
    })
}

/// Takes sessions off the lists of the page and the sprite, or puts them back.
async fn hide_sessions(app: &App, mut body: Value) -> Reply {
    let ids = serde_json::from_value::<Vec<String>>(body["sessions"].take());
    let (Ok(ids), Some(hidden)) = (ids, body["hidden"].as_bool()) else {
        return (StatusCode::BAD_REQUEST, "Name the sessions.".into());
    };
    let app = app.clone();
    let save = move || {
        let mut known = app.hidden.lock().unwrap_or_else(|e| e.into_inner());
        known.set(ids, hidden)
    };
    match blocking(save).await {
        Some(Ok(())) if hidden => {
            let message = "Hidden. To get it back, use “Show hidden” on the Sessions page.";
            (StatusCode::OK, message.into())
        }
        Some(Ok(())) => (StatusCode::OK, "Back in the list.".into()),
        Some(Err(e)) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("The list of hidden sessions could not be saved: {e}"),
        ),
        None => (
            StatusCode::INTERNAL_SERVER_ERROR,
            "The list of hidden sessions could not be saved.".into(),
        ),
    }
}

/// The answer has the layout that counts now, also if this change was too late.
async fn post_layout(
    State(app): State<App>,
    method: Method,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let body = match guarded(&app.token, method, &headers, body).await {
        Ok(body) => body,
        Err(refused) => return answer(refused),
    };
    let wrong = "That is not a layout of panes.";
    let Ok(next) = serde_json::from_value::<Layout>(body) else {
        return answer((StatusCode::BAD_REQUEST, wrong.into()));
    };
    let save = move || {
        let known = app.terminals.ids();
        let mut layouts = app.layouts.lock().unwrap_or_else(|e| e.into_inner());
        let saved = layouts.set(next, &known);
        (saved, layouts.now().keep(&known))
    };
    let Some((saved, layout)) = blocking(save).await else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    match saved {
        Ok(()) => Json(json!({ "layout": layout })).into_response(),
        Err(Unsaved::Stale) => {
            let message = "Another window changed the panes first.";
            let body = json!({ "message": message, "layout": layout });
            (StatusCode::CONFLICT, Json(body)).into_response()
        }
        Err(Unsaved::Wrong) => answer((StatusCode::BAD_REQUEST, wrong.into())),
        Err(Unsaved::File(e)) => {
            let message = format!("The layout of the panes could not be saved: {e}");
            answer((StatusCode::INTERNAL_SERVER_ERROR, message))
        }
    }
}

async fn open_session(app: &App, body: &Value) -> Result<Arc<Terminal>, Reply> {
    let fail = |status, message: &str| Err((status, message.to_string()));
    if body["resume"] == true {
        return resume_session(app, body).await;
    }
    let tool = body["tool"].as_str().unwrap_or("claude");
    let Some(tool) = Tool::parse(tool) else {
        return fail(StatusCode::BAD_REQUEST, "Unknown program.");
    };
    let prompt = body["prompt"].as_str().unwrap_or("");
    if (matches!(tool, Tool::Claude | Tool::Opencode) && js::trim(prompt).is_empty())
        || (tool != Tool::Shell && prompt.contains('\0'))
    {
        return fail(StatusCode::BAD_REQUEST, "Write a prompt first.");
    }
    if prompt.encode_utf16().count() > MAX_PROMPT {
        let message = format!("The prompt is over {MAX_PROMPT} characters.");
        return fail(StatusCode::PAYLOAD_TOO_LARGE, &message);
    }
    // "Terminal here": the folder is that of the named terminal, whatever else the request names.
    let beside = body["terminal"].as_str().filter(|_| tool == Tool::Shell);
    let cwd = if let Some(id) = beside {
        let Some(cwd) = app.terminals.folder(id) else {
            return fail(StatusCode::NOT_FOUND, "Unknown terminal.");
        };
        cwd
    } else {
        working_folder(app, body).await?
    };
    let not_started = |e: crate::Error| {
        let message = format!("Could not start {}: {e}", tool.name());
        (StatusCode::INTERNAL_SERVER_ERROR, message)
    };
    let start = Start::fresh(tool, prompt, cwd).map_err(not_started)?;
    app.terminals.start(start).await.map_err(not_started)
}

/// The folder that a request names: one that was picked, or that of a recorded session.
async fn working_folder(app: &App, body: &Value) -> Result<String, Reply> {
    if let Some(dir) = body["folder"].as_str() {
        return picked_folder(app, dir);
    }
    // The folder comes from the logs, by session id.
    let sessions = app.recorded_sessions(app.live.read().await).await;
    let Some(known) = sessions.into_iter().find(|s| body["session"] == *s.id) else {
        return Err((StatusCode::NOT_FOUND, "Unknown session.".into()));
    };
    known.cwd.ok_or_else(|| {
        let message = "The folder of that session no longer exists.";
        (StatusCode::CONFLICT, message.into())
    })
}

/// A path in the request only counts if the user picked it in the dialog of this server.
fn picked_folder(app: &App, dir: &str) -> Result<String, Reply> {
    let known = app.picked.lock().unwrap_or_else(|e| e.into_inner());
    if !known.contains(dir) {
        let message = "Choose that folder with “Open folder…” first.";
        return Err((StatusCode::NOT_FOUND, message.into()));
    }
    // It can be gone, or a link to another place by now.
    match files::for_session(dir) {
        Ok(real) if real == dir => Ok(real),
        Ok(_) => Err((
            StatusCode::CONFLICT,
            "That folder has moved. Choose it again.".into(),
        )),
        Err(why) => Err((StatusCode::CONFLICT, why.into())),
    }
}

/// An error if nothing is recorded of its session, or if that may still run outside this server.
fn start_again(
    old: &Saved,
    sessions: &[Session],
    live: Option<&Live>,
) -> Result<Start, crate::Error> {
    if old.tool == Tool::Shell {
        return Start::fresh(old.tool, "", old.cwd.clone());
    }
    let id = old.session.as_deref().ok_or("nothing is recorded yet")?;
    // One that was not used for a day is not listed.
    let listed = sessions.iter().find(|s| s.id == id);
    if may_run(old.tool, id, listed.map(|s| s.status), live) {
        return Err("its session may still run outside the dashboard".into());
    }
    let cwd = listed.and_then(|s| s.cwd.clone());
    let start = Start::resume(old.tool, id, cwd.unwrap_or_else(|| old.cwd.clone()));
    start.ok_or_else(|| "its session cannot be resumed".into())
}

/// Claude Code tells which sessions are open. Without that, and for the others, a session may run unless the
/// logs say that it is idle, as for the Resume button (public/draw.js).
fn may_run(tool: Tool, id: &str, status: Option<&str>, live: Option<&Live>) -> bool {
    match live.filter(|_| tool == Tool::Claude) {
        Some(live) => live.contains_key(id),
        None => status.is_some_and(|status| status != "idle"),
    }
}

/// Only the id comes from the request: the program and the folder are those of the listed session.
async fn resume_session(app: &App, body: &Value) -> Result<Arc<Terminal>, Reply> {
    let fail = |status, message: &str| Err((status, message.to_string()));
    let sessions = app.sessions().await;
    let Some(known) = sessions.into_iter().find(|s| body["session"] == *s.id) else {
        return fail(StatusCode::NOT_FOUND, "Unknown session.");
    };
    // Two programs would write to the same session.
    if known.terminal.is_some_and(|t| t.exited.is_none()) {
        return fail(StatusCode::CONFLICT, "That session already runs here.");
    }
    let Some(cwd) = known.cwd else {
        let message = "The folder of that session no longer exists.";
        return fail(StatusCode::CONFLICT, message);
    };
    let tool = known.source.and_then(Tool::parse).unwrap_or(Tool::Claude);
    let start = known
        .resume
        .and_then(|_| Start::resume(tool, &known.id, cwd));
    let Some(start) = start else {
        return fail(StatusCode::CONFLICT, "That session cannot be resumed.");
    };
    app.terminals.start(start).await.map_err(|e| {
        let message = format!("Could not start {}: {e}", tool.name());
        (StatusCode::INTERNAL_SERVER_ERROR, message)
    })
}

async fn list_workflows() -> Response {
    let list = blocking(workflows::all).await.unwrap_or_default();
    Json(json!({ "flows": list })).into_response()
}

/// Of every flow, also those that a session started.
async fn workflow_runs(State(app): State<App>) -> Response {
    let root = app.flows.clone();
    let runs = blocking(move || flows::all(&root, js::now())).await;
    Json(json!({ "runs": runs.unwrap_or_default() })).into_response()
}

async fn workflow_call(State(app): State<App>, query: Pairs) -> Response {
    let (run, call) = (
        param(&query, "run").to_string(),
        param(&query, "call").to_string(),
    );
    let root = app.flows.clone();
    let read = move || flows::call(&root, js::now(), &run, &call);
    blocking(read).await.flatten().map_or_else(
        || StatusCode::NOT_FOUND.into_response(),
        |(prompt, output)| Json(json!({ "prompt": prompt, "output": output })).into_response(),
    )
}

fn why_wrong(wrong: Wrong) -> Reply {
    let bad = |message: &str| (StatusCode::BAD_REQUEST, message.to_string());
    match wrong {
        Wrong::Name => bad(
            "Use letters, digits, _ or - for the name, at most 60, and start with a letter or digit.",
        ),
        Wrong::Places => bad("Those are not places on the canvas."),
        Wrong::Unknown => (
            StatusCode::NOT_FOUND,
            "There is no saved workflow with that name.".into(),
        ),
        Wrong::Flow(why) => (StatusCode::BAD_REQUEST, why),
        Wrong::Changed(why) => (StatusCode::CONFLICT, why.into()),
        Wrong::File(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn post_workflow_save(
    State(app): State<App>,
    method: Method,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let body = match guarded(&app.token, method, &headers, body).await {
        Ok(body) => body,
        Err(refused) => return answer(refused),
    };
    let text = |name: &str| body[name].as_str().unwrap_or("").to_string();
    let was = body["was"].as_str().map(Into::into);
    let was = was.map(|was: String| (was, body["changed"].as_f64().unwrap_or(-1.0)));
    let (name, flow, places) = (text("name"), text("text"), body["places"].clone());
    // On its own, so that a page that goes away does not leave it half done.
    let save = async move {
        let was = was.as_ref().map(|(was, at)| (&**was, *at));
        workflows::save(&name, was, &flow, &places).await
    };
    match tokio::spawn(save).await {
        Ok(Ok(changed)) => Json(json!({ "changed": changed })).into_response(),
        Ok(Err(wrong)) => answer(why_wrong(wrong)),
        Err(e) => answer((StatusCode::INTERNAL_SERVER_ERROR, e.to_string())),
    }
}

async fn post_workflow_delete(
    State(app): State<App>,
    method: Method,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let body = match guarded(&app.token, method, &headers, body).await {
        Ok(body) => body,
        Err(refused) => return answer(refused),
    };
    let done = workflows::delete(body["name"].as_str().unwrap_or("")).await;
    answer(match done {
        Ok(()) => (StatusCode::OK, "Workflow deleted.".into()),
        Err(wrong) => why_wrong(wrong),
    })
}

async fn post_workflow_run(
    State(app): State<App>,
    method: Method,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let started = match guarded(&app.token, method, &headers, body).await {
        Ok(body) => run_workflow(&app, body).await,
        Err(refused) => Err(refused),
    };
    match started {
        Ok(run) => Json(json!({ "run": run })).into_response(),
        Err(refused) => answer(refused),
    }
}

async fn post_workflow_stop(
    State(app): State<App>,
    method: Method,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let body = match guarded(&app.token, method, &headers, body).await {
        Ok(body) => body,
        Err(refused) => return answer(refused),
    };
    let run = body["run"].as_str().unwrap_or("");
    answer(match flows::stop(&app.flows, run).await {
        Ok(done) => (StatusCode::OK, done.into()),
        Err(NotStopped::Unknown) => (StatusCode::NOT_FOUND, "Unknown run.".into()),
        Err(NotStopped::Why(why)) => (StatusCode::CONFLICT, why.into()),
        Err(NotStopped::File(e)) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    })
}

/// The folder is found as for a new session. What a step may do there is up to the saved flow.
async fn run_workflow(app: &App, body: Value) -> Result<String, Reply> {
    let text = |name: &str| body[name].as_str().unwrap_or("").to_string();
    let (name, task) = (text("name"), text("task"));
    if js::trim(&task).is_empty() || task.contains('\0') {
        return Err((StatusCode::BAD_REQUEST, "Write a task first.".into()));
    }
    if task.encode_utf16().count() > MAX_PROMPT {
        let message = format!("The task is over {MAX_PROMPT} characters.");
        return Err((StatusCode::PAYLOAD_TOO_LARGE, message));
    }
    let cwd = working_folder(app, &body).await?;
    if !std::path::Path::new(&cwd).is_dir() {
        let message = "That folder no longer exists.";
        return Err((StatusCode::CONFLICT, message.into()));
    }
    // On its own, so that a page that goes away does not leave it half started.
    let start = tokio::spawn(async move { workflows::start(&name, &task, &cwd).await });
    match start.await {
        Ok(started) => started.map_err(why_wrong),
        Err(e) => Err((StatusCode::INTERNAL_SERVER_ERROR, e.to_string())),
    }
}

async fn named(app: &App, body: &Value) -> Option<Named> {
    let text = |name: &str| (!body[name].is_null()).then(|| js::string(&body[name], ""));
    app.named(text).await
}

async fn open_folder(app: &App, body: &Value) -> Reply {
    let Some(known) = named(app, body).await else {
        return (StatusCode::NOT_FOUND, "Unknown file.".into());
    };
    let Some(dir) = files::folder_of(known.path()) else {
        let message = "That folder no longer exists, or is not on this computer.";
        return (StatusCode::CONFLICT, message.into());
    };
    match files::open_folder(&dir) {
        Ok(()) => (StatusCode::OK, dir),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Could not open the folder: {e}"),
        ),
    }
}

/// The page can then run its scripts, so only a file that passes the preview checks, and only HTML.
async fn open_file(app: &App, body: &Value) -> Reply {
    let Some(known) = named(app, body).await else {
        return (StatusCode::NOT_FOUND, "Unknown file.".into());
    };
    let Some(shown) = known.shown().filter(|s| s.preview == "html") else {
        let message = "That file no longer exists, or is not a web page that may be opened.";
        return (StatusCode::CONFLICT, message.into());
    };
    match files::open_in_browser(&shown.real) {
        Ok(()) => (StatusCode::OK, shown.real.to_string_lossy().into_owned()),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Could not open the browser: {e}"),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runs::Open;

    #[test]
    fn a_session_that_may_run_elsewhere_is_not_opened_again() {
        let open = Open {
            status: "idle".into(),
            waiting_for: String::new(),
            pids: vec![1],
        };
        let live = Live::from([("open".to_string(), open)]);
        let (claude, codex) = (Tool::Claude, Tool::Codex);
        // Claude Code knows, also of one that worked a moment ago, or that waits for an answer.
        assert!(may_run(claude, "open", Some("idle"), Some(&live)));
        assert!(!may_run(claude, "ended", Some("active"), Some(&live)));
        assert!(!may_run(claude, "ended", Some("waiting"), Some(&live)));
        // Nobody tells, so the logs count.
        for (tool, live) in [(claude, None), (codex, Some(&live))] {
            assert!(may_run(tool, "ended", Some("active"), live));
            assert!(may_run(tool, "ended", Some("waiting"), live));
            assert!(!may_run(tool, "ended", Some("idle"), live));
            assert!(!may_run(tool, "ended", None, live));
        }
    }
}

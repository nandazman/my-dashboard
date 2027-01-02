//! The Tailscale page: whether `tailscale serve` passes requests on to this server, which remote devices use it
//! now, and which ones are logged in. Nothing from a request reaches the command line of `tailscale`.

use std::{
    collections::{BTreeMap, HashMap},
    net::IpAddr,
    process::Stdio,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use axum::{
    Extension, Json, Router,
    body::Body,
    extract::State,
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{any, get},
};
use qrcode::{QrCode, render::svg};
use serde_json::{Value, json};
use tokio::{io::AsyncReadExt, process::Command, time::timeout};

use crate::{
    auth::{Access, Device, Remote},
    js, open_session,
    web::{Reply, answer, blocking, guarded, page, proxied},
};

/// Several open pages share one answer of `tailscale`.
const KEEP: Duration = Duration::from_secs(3);
const READ_TIME: Duration = Duration::from_secs(5);
const CHANGE_TIME: Duration = Duration::from_secs(15);
/// How long a device without an open terminal is listed after its last request.
const RECENT_MS: f64 = 5.0 * 60.0 * 1000.0;
const MISSING: &str = "Tailscale was not found on this computer.";

/// The remote devices that came in, by address in the tailnet and login. Only in memory.
#[derive(Default)]
pub struct Seen(Mutex<HashMap<(IpAddr, String), Use>>);

#[derive(Clone, Copy, Default)]
struct Use {
    last: f64,
    terminals: usize,
}

impl Seen {
    fn change(&self, key: &(IpAddr, String), act: impl FnOnce(&mut Use)) {
        let mut all = self.0.lock().unwrap_or_else(|e| e.into_inner());
        act(all.entry(key.clone()).or_default());
        let now = js::now();
        all.retain(|_, one| one.terminals > 0 || now - one.last < RECENT_MS);
    }

    fn all(&self) -> Vec<((IpAddr, String), Use)> {
        let all = self.0.lock().unwrap_or_else(|e| e.into_inner());
        all.iter().map(|(key, one)| (key.clone(), *one)).collect()
    }
}

/// The address of the client in the tailnet. serve connects from 127.0.0.1, and sets this header itself:
/// what the client sent in it is dropped (addProxyForwardedHeaders in ipn/ipnlocal/serve.go of Tailscale).
fn address(headers: &HeaderMap) -> Option<IpAddr> {
    let value = headers.get("x-forwarded-for")?.to_str().ok()?;
    value.trim().parse().ok()
}

/// A request that web::guard let in from a remote device.
#[derive(Clone)]
pub struct Visit {
    seen: Arc<Seen>,
    key: (IpAddr, String),
}

impl Visit {
    pub fn note(seen: &Arc<Seen>, headers: &HeaderMap, device: &Device) -> Option<Self> {
        let key = (address(headers)?, device.id.clone());
        seen.change(&key, |one| one.last = js::now());
        let seen = seen.clone();
        Some(Self { seen, key })
    }

    /// Counts as an open terminal until it is dropped.
    pub fn terminal(self) -> OpenTerminal {
        self.seen.change(&self.key, |one| one.terminals += 1);
        OpenTerminal(self)
    }
}

pub struct OpenTerminal(Visit);

impl Drop for OpenTerminal {
    fn drop(&mut self) {
        let Visit { seen, key } = &self.0;
        seen.change(key, |one| one.terminals = one.terminals.saturating_sub(1));
    }
}

/// Where the user turns serve on for the tailnet, from what `tailscale serve` says. No other address counts.
fn enable_link(said: &str) -> Option<&str> {
    let plain = |b: u8| b.is_ascii_alphanumeric() || b"-._~/?=&%".contains(&b);
    said.split_whitespace().find(|word| {
        let rest = word.strip_prefix("https://login.tailscale.com/");
        rest.is_some_and(|rest| !rest.is_empty() && rest.bytes().all(plain))
    })
}

/// Runs `tailscale`. An error holds what to tell the user. `change` is for a command that changes something.
async fn run(args: &[&str], change: bool) -> Result<String, String> {
    let limit = if change { CHANGE_TIME } else { READ_TIME };
    // TAILSCALE_CMD, a JSON array, replaces the program in tests.
    let command = open_session::command_from("TAILSCALE_CMD").map_err(|e| e.to_string())?;
    let command = command.unwrap_or_else(|| vec!["tailscale".into()]);
    let program = skills::program(&command[0]).ok();
    // A server that started before Tailscale was installed still has the old PATH.
    #[cfg(windows)]
    let program = program.or_else(|| {
        let at = std::path::PathBuf::from(std::env::var_os("ProgramFiles")?)
            .join(r"Tailscale\tailscale.exe");
        (command[0] == "tailscale" && at.is_file()).then_some(at)
    });
    let program = program.ok_or(MISSING)?;
    let mut process = Command::new(program);
    process
        .args(&command[1..])
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    process.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    let failed = |e: std::io::Error| format!("Could not run Tailscale: {e}");
    let mut child = process.spawn().map_err(failed)?;
    let (Some(mut stdout), Some(mut stderr)) = (child.stdout.take(), child.stderr.take()) else {
        return Err("Could not run Tailscale.".into());
    };
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let ended = timeout(limit, async {
        let (mut more_out, mut more_err) = (true, true);
        while more_out || more_err {
            tokio::select! {
                read = stdout.read_buf(&mut out), if more_out => more_out = read? > 0,
                read = stderr.read_buf(&mut err), if more_err => more_err = read? > 0,
            }
            // It would wait for the user now. Only whole lines count, so that the link is not cut.
            let asks = |said: &[u8]| {
                let whole = said.iter().rposition(|b| *b == b'\n').unwrap_or(0);
                enable_link(&String::from_utf8_lossy(&said[..whole])).is_some()
            };
            if change && (asks(&out) || asks(&err)) {
                return Ok(None);
            }
        }
        child.wait().await.map(Some)
    })
    .await;
    let (out, err) = (String::from_utf8_lossy(&out), String::from_utf8_lossy(&err));
    match ended {
        Ok(Ok(Some(status))) if status.success() => Ok(out.into_owned()),
        Ok(Ok(Some(_))) => Err(format!("Tailscale says: {}", err.trim())),
        Ok(Ok(None)) => Err(format!("{out}\n{err}")),
        Ok(Err(e)) => Err(failed(e)),
        Err(_) => {
            let said = format!("{}\n{}", out.trim(), err.trim());
            Err(format!("Tailscale did not answer in time. {}", said.trim()))
        }
    }
}

/// What port 443 of this computer does.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Serve {
    /// It passes requests on to this server.
    on: bool,
    /// Why this server does not change it.
    blocked: Option<&'static str>,
}

impl Serve {
    /// From `tailscale serve status --json`.
    fn read(config: &Value, host: &str, port: u16) -> Self {
        const TERMINAL: &str =
            "A tailscale serve command in a terminal uses port 443. Stop it there first.";
        const OTHER: &str = "Tailscale already serves something else on port 443, so the dashboard does not change it. To see it, run: tailscale serve status";
        const PATHS: &str = "Port 443 also serves other paths, so the dashboard does not turn it off. In a terminal, run: tailscale serve --https=443 --set-path=/ off";
        let used = |config: &Value| !config["TCP"]["443"].is_null();
        let name = format!("{host}:443");
        let own = |config: &Value| {
            let proxy = config["Web"][&name]["Handlers"]["/"]["Proxy"].as_str();
            let proxy = proxy.unwrap_or("").trim_end_matches('/');
            config["TCP"]["443"]["HTTPS"] == true
                && ["127.0.0.1", "localhost"]
                    .iter()
                    .any(|at| proxy == format!("http://{at}:{port}"))
        };
        // Without --bg, the config lasts as long as the command.
        let mut running = config["Foreground"]
            .as_object()
            .into_iter()
            .flat_map(|all| all.values());
        if let Some(config) = running.find(|config| used(config)) {
            return Self {
                on: own(config),
                blocked: Some(TERMINAL),
            };
        }
        let on = own(config);
        let paths = config["Web"][&name]["Handlers"]
            .as_object()
            .map_or(0, |all| all.len());
        let blocked = match used(config) {
            true if !on => Some(OTHER),
            true if paths > 1 => Some(PATHS),
            _ => None,
        };
        Self { on, blocked }
    }
}

/// Another computer of the same user in the tailnet.
#[derive(Debug)]
struct Computer {
    host: String,
    os: String,
    online: bool,
    ips: Vec<IpAddr>,
}

/// What `tailscale` said last.
#[derive(Default)]
struct Tail {
    /// Why it does not work now.
    problem: Option<String>,
    /// `BackendState` of `tailscale status`.
    state: String,
    /// Where the user signs this computer in, while Tailscale waits for that.
    sign_in: Option<String>,
    /// The tailnet gives this computer a certificate: MagicDNS and HTTPS certificates are on.
    certificate: bool,
    /// The name of this computer in the tailnet.
    host: Option<String>,
    user: Option<String>,
    /// The name and the system of each computer in the tailnet, this one too.
    machines: HashMap<IpAddr, (String, String)>,
    computers: Vec<Computer>,
    serve: Serve,
}

impl Tail {
    async fn ask(port: u16) -> Self {
        let (status, serve) = tokio::join!(
            run(&["status", "--json"], false),
            run(&["serve", "status", "--json"], false)
        );
        let parse = |text: String| {
            let parsed = serde_json::from_str::<Value>(&text);
            parsed
                .map_err(|_| "Tailscale gave an answer that the dashboard cannot read.".to_string())
        };
        let mut tail = match status.and_then(parse) {
            Ok(status) => Self::read(&status),
            Err(problem) => Self {
                problem: Some(problem),
                ..Self::default()
            },
        };
        match serve.and_then(parse) {
            Ok(config) => {
                let host = tail.host.as_deref().unwrap_or("");
                tail.serve = Serve::read(&config, host, port);
            }
            Err(problem) => {
                tail.problem.get_or_insert(problem);
            }
        }
        tail
    }

    /// From `tailscale status --json`.
    fn read(status: &Value) -> Self {
        let own = &status["Self"];
        let dns = |node: &Value| {
            let name = node["DNSName"].as_str().unwrap_or("").trim_end_matches('.');
            name.to_ascii_lowercase()
        };
        let problem = match status["BackendState"].as_str().unwrap_or("") {
            "Running" => None,
            "NeedsLogin" | "NoState" => Some("Tailscale is not signed in.".into()),
            "NeedsMachineAuth" => {
                Some("An admin of the tailnet must approve this computer.".into())
            }
            "Stopped" => Some("Tailscale is turned off.".into()),
            other => Some(format!("Tailscale is not ready: {other}.")),
        };
        // A tagged computer belongs to the tailnet, not to a user.
        let id = own["UserID"].as_u64();
        let id = id.filter(|_| own["Tags"].as_array().is_none_or(Vec::is_empty));
        let user = id.map(|id| &status["User"][id.to_string()]["LoginName"]);
        let user = user.and_then(Value::as_str).unwrap_or("");
        let mut machines = HashMap::new();
        let mut computers = Vec::new();
        let peers = status["Peer"]
            .as_object()
            .into_iter()
            .flat_map(|all| all.values());
        for node in peers.chain([own]) {
            let name = dns(node);
            let name = name.split('.').next().filter(|name| !name.is_empty());
            let name = name.or(node["HostName"].as_str()).unwrap_or("");
            let os = js::string(&node["OS"], "");
            let ips = node["TailscaleIPs"].as_array().into_iter().flatten();
            let ips = ips.filter_map(|ip| ip.as_str()?.parse().ok());
            let ips: Vec<IpAddr> = ips.collect();
            for ip in &ips {
                machines.insert(*ip, (name.to_string(), os.clone()));
            }
            // The dashboard does not run on a phone.
            let phone = matches!(&*os, "iOS" | "android" | "tvOS");
            if std::ptr::eq(node, own) || id.is_none() || node["UserID"].as_u64() != id || phone {
                continue;
            }
            // Its name becomes a link, so it has to be one that could be saved here.
            if let Some(Remote { host, .. }) = Remote::new(&dns(node), user) {
                let online = node["Online"] == true;
                computers.push(Computer {
                    host,
                    os,
                    online,
                    ips,
                });
            }
        }
        computers.sort_by(|a, b| (!a.online, &a.host).cmp(&(!b.online, &b.host)));
        let sign_in = status["AuthURL"].as_str();
        Self {
            problem,
            state: js::string(&status["BackendState"], ""),
            sign_in: sign_in
                .filter(|url| enable_link(url) == Some(*url))
                .map(Into::into),
            certificate: status["CertDomains"]
                .as_array()
                .is_some_and(|all| !all.is_empty()),
            host: Some(dns(own)).filter(|host| !host.is_empty()),
            user: Some(user.to_string()).filter(|user| !user.is_empty()),
            machines,
            computers,
            serve: Serve::default(),
        }
    }
}

type Last = Option<(Instant, Arc<Tail>)>;

pub struct Tailscale {
    /// Only the Tailscale page gets this. It is not the token of the Sessions page, so neither page can do
    /// what only the other one may.
    token: String,
    port: u16,
    access: Arc<Access>,
    seen: Arc<Seen>,
    /// Held while `tailscale` runs, so that two changes cannot cross.
    last: tokio::sync::Mutex<Last>,
}

type App = Arc<Tailscale>;

pub fn router(token: String, port: u16, access: Arc<Access>, seen: Arc<Seen>) -> Router {
    let last = tokio::sync::Mutex::default();
    let app = Arc::new(Tailscale {
        token,
        port,
        access,
        seen,
        last,
    });
    Router::new()
        .route("/tailscale", get(tailscale_page))
        .route("/api/tailscale", get(state))
        .route("/api/tailscale/serve", any(post_serve))
        .route("/api/tailscale/link", any(post_link))
        .route("/api/tailscale/revoke", any(post_revoke))
        .with_state(app)
}

async fn tailscale_page(State(app): State<App>, headers: HeaderMap) -> Response {
    let mut response = page(
        include_str!("../public/tailscale.html"),
        &app.token,
        &headers,
    );
    // The page asks the other computers of the user whether they answer.
    let policy = response
        .headers_mut()
        .get_mut(header::CONTENT_SECURITY_POLICY);
    if let Some(policy) = policy {
        let wider = policy
            .to_str()
            .unwrap_or("")
            .replace("connect-src 'self'", "connect-src 'self' https://*.ts.net");
        if let Ok(wider) = HeaderValue::from_str(&wider) {
            *policy = wider;
        }
    }
    response
}

impl Tailscale {
    async fn renew(&self, last: &mut Last) -> Arc<Tail> {
        let tail = Arc::new(Tail::ask(self.port).await);
        *last = Some((Instant::now(), tail.clone()));
        tail
    }

    async fn read(&self) -> Arc<Tail> {
        // Requests that arrive while `tailscale` runs wait here and share its answer.
        let mut last = self.last.lock().await;
        match &*last {
            Some((at, tail)) if at.elapsed() < KEEP => tail.clone(),
            _ => self.renew(&mut last).await,
        }
    }

    /// The remote devices that use this server now. `me` is the one that asks.
    fn connected(&self, tail: &Tail, logins: &[String], me: Option<IpAddr>) -> Vec<Value> {
        // Two browsers, or both kinds of address, of one computer are one device.
        let mut rows = BTreeMap::new();
        let now = js::now();
        for ((ip, login), one) in self.seen.all() {
            let recent = tail.serve.on && now - one.last < RECENT_MS;
            if !logins.contains(&login) || !(one.terminals > 0 || recent) {
                continue;
            }
            let (name, os) = match tail.machines.get(&ip) {
                Some((name, os)) => (name.clone(), os.clone()),
                None => (ip.to_string(), String::new()),
            };
            let row = rows.entry(name).or_insert((os, Use::default(), false));
            row.1.last = row.1.last.max(one.last);
            row.1.terminals += one.terminals;
            row.2 |= me == Some(ip);
        }
        let row = |(name, (os, one, here)): (String, (String, Use, bool))| {
            let ago = (now - one.last).max(0.0);
            json!({ "name": name, "os": os, "terminals": one.terminals, "agoMs": ago, "here": here })
        };
        rows.into_iter().map(row).collect()
    }
}

async fn state(
    State(app): State<App>,
    device: Option<Extension<Device>>,
    headers: HeaderMap,
) -> Response {
    let tail = app.read().await;
    let Some(Ok(devices)) = blocking(Device::all).await else {
        let message = "The list of logged-in devices could not be read.";
        return answer((StatusCode::INTERNAL_SERVER_ERROR, message.into()));
    };
    let logins: Vec<String> = devices
        .iter()
        .map(|(device, ..)| device.id.clone())
        .collect();
    let me = device.map(|Extension(device)| device.id);
    let devices = devices.into_iter().rev().map(|(device, made, about)| {
        let here = me.as_ref() == Some(&device.id);
        json!({ "id": device.id, "made": js::iso(js::ms(made)), "about": about, "here": here })
    });
    let from = address(&headers);
    let computers = tail.computers.iter().map(|one| {
        let here = from.is_some_and(|ip| one.ips.contains(&ip));
        json!({ "host": one.host, "os": one.os, "online": one.online, "here": here })
    });
    let env = Remote::from_env();
    let setting = app.access.remote();
    // Whether it names this computer and the user who is signed in.
    let own = Remote::new(
        tail.host.as_deref().unwrap_or(""),
        tail.user.as_deref().unwrap_or(""),
    );
    Json(json!({
        "remote": proxied(&headers),
        "port": app.port,
        "problem": tail.problem,
        "installed": tail.problem.as_deref() != Some(MISSING),
        "state": tail.state,
        // Who opens it chooses the account of this computer.
        "signIn": tail.sign_in.as_ref().filter(|_| !proxied(&headers)),
        "certificate": tail.certificate,
        "host": tail.host,
        "user": tail.user,
        "serve": { "on": tail.serve.on, "blocked": tail.serve.blocked },
        "settingHost": setting.as_ref().map(|remote| &remote.host),
        "settingRight": setting.is_some() && setting == own,
        "settingFromEnv": !matches!(env, Ok(None)),
        "settingProblem": env.err().map(|e| e.to_string()),
        "computers": computers.collect::<Vec<_>>(),
        "connected": app.connected(&tail, &logins, from),
        "devices": devices.collect::<Vec<_>>(),
    }))
    .into_response()
}

/// Refuses what only a browser on this computer may do. Asked before anything else, whatever the page shows.
fn on_host(headers: &HeaderMap) -> Result<(), Reply> {
    if proxied(headers) {
        let message = "Do this on the host computer.";
        return Err((StatusCode::FORBIDDEN, message.into()));
    }
    Ok(())
}

async fn post_serve(
    State(app): State<App>,
    method: Method,
    headers: HeaderMap,
    body: Body,
) -> Response {
    if let Err(refused) = on_host(&headers) {
        return answer(refused);
    }
    let body = match guarded(&app.token, method, &headers, body).await {
        Ok(body) => body,
        Err(refused) => return answer(refused),
    };
    let Some(on) = body["on"].as_bool() else {
        return answer((StatusCode::BAD_REQUEST, "Say on or off.".into()));
    };
    // On its own, so that a page that goes away does not stop it halfway.
    let done = tokio::spawn(async move {
        match on {
            true => enable(&app).await,
            false => disable(&app).await,
        }
    });
    match done.await {
        Ok(Ok(())) => {
            let message = if on {
                "Remote access is on."
            } else {
                "Remote access is off."
            };
            answer((StatusCode::OK, message.into()))
        }
        Ok(Err(NotSet::Refused(refused))) => answer(refused),
        Ok(Err(NotSet::Denied(command))) => {
            let message = "Tailscale would not let the dashboard change serve.";
            let body = json!({ "message": message, "command": command });
            (StatusCode::FORBIDDEN, Json(body)).into_response()
        }
        Ok(Err(NotSet::NotEnabled(link))) => {
            let message = "Serve is not enabled on your tailnet yet.";
            let body = json!({ "message": message, "enable": link });
            (StatusCode::CONFLICT, Json(body)).into_response()
        }
        Err(e) => answer((StatusCode::INTERNAL_SERVER_ERROR, e.to_string())),
    }
}

enum NotSet {
    Refused(Reply),
    /// The user has to run this command.
    Denied(String),
    /// The user has to turn serve on for the tailnet at this address.
    NotEnabled(String),
}

fn conflict(why: &str) -> NotSet {
    NotSet::Refused((StatusCode::CONFLICT, why.into()))
}

/// Lets the user of this computer in from the other devices in the tailnet.
async fn enable(app: &Tailscale) -> Result<(), NotSet> {
    let mut last = app.last.lock().await;
    let tail = app.renew(&mut last).await;
    if let Some(problem) = &tail.problem {
        return Err(conflict(problem));
    }
    let env = Remote::from_env().map_err(|e| conflict(&format!("In the environment, {e}.")))?;
    let from_env = env.is_some();
    let own = || Remote::new(tail.host.as_deref()?, tail.user.as_deref()?);
    let Some(remote) = env.or_else(own) else {
        return Err(conflict(
            "Tailscale did not give a .ts.net name and a user for this computer. Turn on MagicDNS in the Tailscale admin console, and sign in as a user, not with a tag.",
        ));
    };
    // Serve first: until the setting is there it lets nobody in, so a failure leaves nothing half open.
    set_serve(app, &mut last, &tail, true).await?;
    if from_env {
        app.access.set_remote(Some(remote));
        return Ok(());
    }
    app.access.save_remote(remote).map_err(|e| {
        let why = format!("Could not save the setting: {e}");
        NotSet::Refused((StatusCode::INTERNAL_SERVER_ERROR, why))
    })
}

/// Lets only this computer in, whatever Tailscale does. Open requests and terminals of remote devices end.
async fn disable(app: &Tailscale) -> Result<(), NotSet> {
    // At once, and again after an enable that was still running.
    let _ = app.access.forget_remote();
    let mut last = app.last.lock().await;
    let forgotten = app.access.forget_remote();
    let tail = app.renew(&mut last).await;
    let served = set_serve(app, &mut last, &tail, false).await;
    forgotten.map_err(|e| {
        let why = format!("The saved setting could not be deleted, so remote access can come back after a restart: {e}");
        NotSet::Refused((StatusCode::INTERNAL_SERVER_ERROR, why))
    })?;
    served.map_err(|e| match e {
        NotSet::Refused((status, why)) => {
            let why = format!("Only this computer can open the dashboard now. {why}");
            NotSet::Refused((status, why))
        }
        other => other,
    })
}

/// `tail` is from just now, so that nothing else on port 443 is replaced.
async fn set_serve(app: &Tailscale, last: &mut Last, tail: &Tail, on: bool) -> Result<(), NotSet> {
    if let Some(problem) = &tail.problem {
        return Err(conflict(problem));
    }
    if tail.serve.on == on {
        return Ok(());
    }
    if let Some(why) = tail.serve.blocked {
        return Err(conflict(why));
    }
    let port = app.port.to_string();
    let args: &[&str] = match on {
        true => &["serve", "--bg", &port],
        false => &["serve", "--https=443", "off"],
    };
    let said = run(args, true).await;
    if app.renew(last).await.serve.on == on {
        return Ok(());
    }
    let said = match said {
        Err(said) if said.to_ascii_lowercase().contains("access denied") => {
            return Err(NotSet::Denied(if cfg!(windows) {
                format!("tailscale {}", args.join(" "))
            } else {
                // Once, and then the button works.
                "sudo tailscale set --operator=$USER".into()
            }));
        }
        Err(said) => match enable_link(&said) {
            Some(link) => return Err(NotSet::NotEnabled(link.into())),
            None => said,
        },
        Ok(said) => format!("Tailscale did not change serve. {}", said.trim()),
    };
    Err(NotSet::Refused((StatusCode::INTERNAL_SERVER_ERROR, said)))
}

/// A login link for a remote device, as `--remote-link` prints it.
async fn post_link(
    State(app): State<App>,
    method: Method,
    headers: HeaderMap,
    body: Body,
) -> Response {
    if let Err(refused) = on_host(&headers) {
        return answer(refused);
    }
    if let Err(refused) = guarded(&app.token, method, &headers, body).await {
        return answer(refused);
    }
    let Some(remote) = app.access.remote() else {
        let message = "Remote access is off. Turn it on first.";
        return answer((StatusCode::CONFLICT, message.into()));
    };
    let link = match app.access.remote_link(&remote) {
        Ok(link) => link,
        Err(e) => return answer((StatusCode::INTERNAL_SERVER_ERROR, e.to_string())),
    };
    // Drawn here: the link is a secret, so no outside service may see it.
    match QrCode::new(&link) {
        Ok(code) => {
            let qr = code.render::<svg::Color>().build();
            Json(json!({ "link": link, "qr": qr })).into_response()
        }
        Err(e) => answer((StatusCode::INTERNAL_SERVER_ERROR, e.to_string())),
    }
}

/// Its open requests and terminals end within a second, see Device::revoked.
async fn post_revoke(
    State(app): State<App>,
    method: Method,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let body = match guarded(&app.token, method, &headers, body).await {
        Ok(body) => body,
        Err(refused) => return answer(refused),
    };
    let id = js::string(&body["device"], "");
    let revoke = move || Device::revoke(&id).map_err(|e| e.to_string());
    answer(match blocking(revoke).await {
        Some(Ok(())) => (StatusCode::OK, "Revoked.".into()),
        Some(Err(why)) => (StatusCode::CONFLICT, why),
        None => (
            StatusCode::INTERNAL_SERVER_ERROR,
            "Could not revoke it.".into(),
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOST: &str = "my-pc.tail1234.ts.net";

    fn web(host: &str, handlers: Value) -> Value {
        let name = format!("{host}:443");
        json!({ "TCP": { "443": { "HTTPS": true } }, "Web": { name: { "Handlers": handlers } } })
    }

    #[test]
    fn only_its_own_serve_is_on_and_may_be_changed() {
        let own = json!({ "/": { "Proxy": "http://127.0.0.1:4890" } });
        let read = |config: &Value| {
            let serve = Serve::read(config, HOST, 4890);
            (serve.on, serve.blocked.is_some())
        };
        assert_eq!(read(&json!({})), (false, false));
        assert_eq!(read(&web(HOST, own.clone())), (true, false));
        let local = json!({ "/": { "Proxy": "http://localhost:4890/" } });
        assert_eq!(read(&web(HOST, local)), (true, false));
        // Another port of this computer stays free.
        let other_port = json!({ "TCP": { "8443": { "HTTPS": true } }, "Web": { format!("{HOST}:8443"): { "Handlers": own } } });
        assert_eq!(read(&other_port), (false, false));

        for other in [
            json!({ "/": { "Proxy": "http://127.0.0.1:3000" } }),
            json!({ "/": { "Path": "/srv" } }),
            json!({ "/app": { "Proxy": "http://127.0.0.1:4890" } }),
        ] {
            assert_eq!(read(&web(HOST, other.clone())), (false, true), "{other}");
        }
        assert_eq!(
            read(&web("old-name.tail1234.ts.net", own.clone())),
            (false, true)
        );
        let tcp = json!({ "TCP": { "443": { "TCPForward": "127.0.0.1:4890" } } });
        assert_eq!(read(&tcp), (false, true));
        // Turning it off would remove the other path too.
        let both = json!({ "/": own["/"], "/app": { "Path": "/srv" } });
        assert_eq!(read(&web(HOST, both)), (true, true));
        // A command that still runs in a terminal.
        assert_eq!(
            read(&json!({ "Foreground": { "1": web(HOST, own) } })),
            (true, true)
        );
        let other = json!({ "/": { "Path": "/srv" } });
        assert_eq!(
            read(&json!({ "Foreground": { "1": web(HOST, other) } })),
            (false, true)
        );
    }

    #[test]
    fn reads_the_status_of_tailscale() {
        let status = json!({
            "BackendState": "Running",
            "Self": { "DNSName": "My-PC.tail1234.ts.net.", "HostName": "MY-PC", "OS": "windows", "UserID": 7, "TailscaleIPs": ["100.64.0.1"] },
            "User": { "7": { "LoginName": "me@example.com" } },
            "Peer": {
                "a": { "DNSName": "phone.tail1234.ts.net.", "HostName": "localhost", "OS": "iOS", "TailscaleIPs": ["100.64.0.2", "fd7a::2"] },
                "b": { "HostName": "bare", "OS": "linux", "TailscaleIPs": ["100.64.0.3", "x"] },
                "c": {},
            },
        });
        let tail = Tail::read(&status);
        assert_eq!((tail.problem, tail.host.as_deref()), (None, Some(HOST)));
        assert_eq!(tail.user.as_deref(), Some("me@example.com"));
        let name = |ip: &str| {
            tail.machines
                .get(&ip.parse().unwrap())
                .map(|m| m.0.as_str())
        };
        assert_eq!(name("100.64.0.1"), Some("my-pc"));
        assert_eq!(
            (name("100.64.0.2"), name("fd7a::2")),
            (Some("phone"), Some("phone"))
        );
        assert_eq!(
            (name("100.64.0.3"), name("100.64.0.4")),
            (Some("bare"), None)
        );
        assert!(!tail.certificate && tail.sign_in.is_none());
        // Signed out.
        let link = "https://login.tailscale.com/a/abc123";
        let out = |url: &str| {
            Tail::read(
                &json!({ "BackendState": "NeedsLogin", "Self": { "DNSName": "" }, "AuthURL": url, "CertDomains": null }),
            )
        };
        let tail = out(link);
        assert!(tail.problem.is_some() && tail.host.is_none() && tail.user.is_none());
        assert_eq!(
            (tail.sign_in.as_deref(), &*tail.state),
            (Some(link), "NeedsLogin")
        );
        assert_eq!(out("https://evil.example/a/abc123").sign_in, None);
        assert!(Tail::read(&json!({ "CertDomains": [HOST] })).certificate);
    }

    #[test]
    fn lists_only_the_other_computers_of_the_same_user() {
        let node = |name: &str, user: u64, os: &str, online: bool| json!({ "DNSName": format!("{name}."), "UserID": user, "OS": os, "Online": online, "TailscaleIPs": ["100.64.0.2"] });
        let mut status = json!({
            "BackendState": "Running",
            "Self": node(HOST, 7, "windows", true),
            "User": { "7": { "LoginName": "me@example.com" } },
            "Peer": {
                "a": node("away.tail1234.ts.net", 7, "macOS", false),
                "b": node("laptop.tail1234.ts.net", 7, "linux", true),
                "c": node("friend.tail1234.ts.net", 8, "linux", true),
                "d": node("phone.tail1234.ts.net", 7, "iOS", true),
                "e": node("evil.example/x.ts.net", 7, "linux", true),
                "f": { "OS": "linux", "UserID": 7 },
                "g": { "DNSName": "nobody.tail1234.ts.net.", "OS": "linux" },
            },
        });
        let list = |status: &Value| -> Vec<(String, bool)> {
            let computers = Tail::read(status).computers;
            computers.into_iter().map(|c| (c.host, c.online)).collect()
        };
        let wanted = [
            ("laptop.tail1234.ts.net".to_string(), true),
            ("away.tail1234.ts.net".to_string(), false),
        ];
        assert_eq!(list(&status), wanted);
        // All tagged computers share one user.
        status["Self"]["Tags"] = json!(["tag:server"]);
        assert!(list(&status).is_empty() && Tail::read(&status).user.is_none());
    }

    #[test]
    fn takes_only_a_link_to_the_login_of_tailscale() {
        let link = "https://login.tailscale.com/f/serve?node=nAbc1CNTRL";
        let said =
            format!("Serve is not enabled on your tailnet.\nTo enable, visit:\n\n\t{link}\n");
        assert_eq!(enable_link(&said), Some(link));
        for other in [
            "https://login.tailscale.com/",
            "http://login.tailscale.com/f/serve",
            "https://login.tailscale.com.evil.example/f/serve",
            "https://login.tailscale.com@evil.example/f",
            "https://evil.example/https://login.tailscale.com/f",
            "https://login.tailscale.com/f\"onclick=x",
        ] {
            assert_eq!(enable_link(other), None, "{other}");
        }
    }

    #[test]
    fn counts_open_terminals_until_they_close() {
        let seen = Arc::new(Seen::default());
        let device = Device {
            id: "ab".repeat(16),
        };
        let mut headers = HeaderMap::new();
        assert!(Visit::note(&seen, &headers, &device).is_none());
        headers.insert("x-forwarded-for", "100.64.0.2".parse().unwrap());
        let visit = Visit::note(&seen, &headers, &device).unwrap();
        let (one, two) = (visit.clone().terminal(), visit.clone().terminal());
        let open = || seen.all()[0].1.terminals;
        assert_eq!((seen.all().len(), open()), (1, 2));
        drop(one);
        assert_eq!(open(), 1);
        // Long ago, but its terminal is open.
        seen.change(&visit.key, |one| one.last = 1.0);
        assert_eq!(open(), 1);
        drop(two);
        assert!(seen.all().is_empty());
    }
}

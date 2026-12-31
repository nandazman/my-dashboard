//! The login. Every page, API address, file and WebSocket needs a cookie, which a browser gets once
//! from a launch link.
//! The secret behind both is in a file that only this user can read, so a restart keeps the browser
//! logged in. The Node version uses the same file and the same rules (auth.js): one login covers both.

use std::{
    collections::HashMap,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use hmac::{Hmac, KeyInit, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use tokio::sync::watch;

use crate::{Error, hex};

const LINK_MS: u64 = 10 * 60 * 1000;
const COOKIE: &str = "agent-dashboard";
const YEAR: u32 = 365 * 24 * 60 * 60;
/// Of a remote device. With this prefix a browser takes it only over HTTPS and only from this host.
const DEVICE_COOKIE: &str = "__Host-agent-dashboard-device";
/// How long an open connection of a revoked device can last.
const REVOKED_CHECK: Duration = Duration::from_secs(1);

/// The folder of the dashboard for data that only this user can read.
pub fn folder() -> PathBuf {
    let home = std::env::home_dir().unwrap_or_default();
    let base = if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA")
            .filter(|p| !p.is_empty())
            .map_or_else(|| home.join("AppData").join("Local"), PathBuf::from)
    } else {
        home.join(".local/state")
    };
    base.join("agent-dashboard")
}

fn secret_file() -> PathBuf {
    folder().join("login-secret")
}

/// Leaves this user as the only one with access to the folder and what is later put in it.
#[cfg(windows)]
fn keep_private(dir: &Path) -> io::Result<()> {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    let system =
        |name: &str| std::process::Command::new(Path::new(&root).join("System32").join(name));
    let whoami = system("whoami.exe")
        .args(["/user", "/fo", "csv", "/nh"])
        .output()?;
    let text = String::from_utf8_lossy(&whoami.stdout);
    let sid = text
        .split('"')
        .find(|part| part.starts_with("S-1-"))
        .ok_or_else(|| io::Error::other("Windows did not name the current user."))?;
    let done = system("icacls.exe")
        .arg(dir)
        .args(["/inheritance:r", "/grant:r", &format!("*{sid}:(OI)(CI)F")])
        .output()?;
    if !done.status.success() {
        let why = String::from_utf8_lossy(&done.stderr).into_owned();
        return Err(io::Error::other(why));
    }
    Ok(())
}

#[cfg(unix)]
fn keep_private(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
}

fn random(bytes: usize) -> Result<String, Error> {
    let mut raw = vec![0u8; bytes];
    getrandom::fill(&mut raw)?;
    Ok(hex(&raw))
}

fn load_secret(file: &Path) -> Result<String, Error> {
    if !file.exists() {
        let dir = file.parent().ok_or("no folder")?;
        fs::create_dir_all(dir)?;
        keep_private(dir)?;
        // Linked into place when complete, so that two servers starting together end up with the same secret.
        let draft = dir.join(format!("login-secret.{}", random(8)?));
        fs::File::create_new(&draft)?.write_all(random(32)?.as_bytes())?;
        let linked = fs::hard_link(&draft, file);
        fs::remove_file(&draft)?;
        linked.or_else(|e| match e.kind() {
            io::ErrorKind::AlreadyExists => Ok(()),
            _ => Err(e),
        })?;
    }
    let text = fs::read_to_string(file)?;
    let secret = text.trim();
    if !is_hex(secret, 64) {
        let file = file.display();
        return Err(format!("{file} is damaged. Delete it and start again.").into());
    }
    Ok(secret.into())
}

fn is_hex(text: &str, len: usize) -> bool {
    text.len() == len && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn now() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |d| d.as_millis() as u64)
}

/// Compares without stopping at the first difference.
pub fn same(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0, |diff, (x, y)| diff | (x ^ y))
            == 0
}

/// Who may come in through `tailscale serve`.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub struct Remote {
    /// The name of this computer in the tailnet.
    pub host: String,
    /// The Tailscale login of the user.
    pub user: String,
}

impl Remote {
    /// None unless both are right.
    pub fn new(host: &str, user: &str) -> Option<Self> {
        // Tailscale prints the name with a dot at the end.
        let host = host.trim().trim_end_matches('.').to_ascii_lowercase();
        let user = user.trim().to_string();
        let plain = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.');
        let name = host.strip_suffix(".ts.net")?;
        let right = !name.is_empty() && name.bytes().all(plain) && !user.is_empty();
        right.then_some(Self { host, user })
    }

    /// From the environment, else what the Tailscale page saved. An error also means that only this computer gets in.
    pub fn load() -> Result<Option<Self>, Error> {
        if let Some(remote) = Self::from_env()? {
            return Ok(Some(remote));
        }
        let file = remote_file();
        let text = match fs::read_to_string(&file) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            text => text?,
        };
        let saved = serde_json::from_str::<Self>(&text).ok();
        let saved = saved.and_then(|saved| Self::new(&saved.host, &saved.user));
        let why = || format!("{} is damaged", file.display());
        Ok(Some(saved.ok_or_else(why)?))
    }

    /// None if neither is set. An error also means that only this computer gets in.
    pub fn from_env() -> Result<Option<Self>, Error> {
        const HOST: &str = "AGENT_DASHBOARD_REMOTE_HOST";
        const USER: &str = "AGENT_DASHBOARD_REMOTE_USER";
        let get = |name| std::env::var(name).unwrap_or_default().trim().to_string();
        let (host, user) = (get(HOST), get(USER));
        if host.is_empty() && user.is_empty() {
            return Ok(None);
        }
        let why = || {
            format!(
                "set both {HOST} (a name that ends in .ts.net) and {USER} (your Tailscale login)"
            )
        };
        Ok(Some(Self::new(&host, &user).ok_or_else(why)?))
    }
}

fn remote_file() -> PathBuf {
    folder().join("remote-access.json")
}

fn devices_folder() -> PathBuf {
    folder().join("remote-devices")
}

/// The login of one remote device. It counts while its file exists, so any process of this user can revoke it.
#[derive(Clone)]
pub struct Device {
    pub id: String,
}

impl Device {
    fn parse(id: &str) -> Option<Self> {
        // The id becomes a file name.
        is_hex(id, 32).then(|| Self { id: id.into() })
    }

    fn file(&self) -> PathBuf {
        devices_folder().join(&self.id)
    }

    async fn revoked(&self) {
        while self.file().is_file() {
            tokio::time::sleep(REVOKED_CHECK).await;
        }
    }

    pub fn revoke(id: &str) -> Result<(), Error> {
        let device = Self::parse(id).ok_or("That is not the ID of a device.")?;
        fs::remove_file(device.file()).map_err(|e| match e.kind() {
            io::ErrorKind::NotFound => "No device has that ID.".into(),
            _ => e.into(),
        })
    }

    /// Each device, when it logged in and what its browser called itself then.
    pub fn all() -> io::Result<Vec<(Self, SystemTime, String)>> {
        let files = match fs::read_dir(devices_folder()) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            files => files?,
        };
        let mut all = Vec::new();
        for file in files {
            let file = file?;
            if let Some(device) = file.file_name().to_str().and_then(Self::parse) {
                // A file that cannot be read still is a login, so it is listed.
                let about = fs::read_to_string(file.path()).unwrap_or_default();
                all.push((device, file.metadata()?.modified()?, about));
            }
        }
        all.sort_by_key(|(_, made, _)| *made);
        Ok(all)
    }
}

pub struct Access {
    secret: String,
    port: u16,
    started: u64,
    /// The nonce of each used link, and when the link was made.
    used: Mutex<HashMap<String, u64>>,
    pass: String,
    /// None if only this computer may come in. Everything that asks reads it here, so a change counts at once.
    remote: watch::Sender<Option<Remote>>,
}

impl Access {
    pub fn load(port: u16) -> Result<Self, Error> {
        Ok(Self::new(load_secret(&secret_file())?, port, now()))
    }

    fn new(secret: String, port: u16, started: u64) -> Self {
        let pass = sign(&secret, "cookie");
        Self {
            secret,
            port,
            started,
            used: Mutex::default(),
            pass,
            remote: watch::Sender::new(None),
        }
    }

    pub fn remote(&self) -> Option<Remote> {
        self.remote.borrow().clone()
    }

    pub fn set_remote(&self, remote: Option<Remote>) {
        self.remote.send_if_modified(|now| {
            let changed = *now != remote;
            *now = remote;
            changed
        });
    }

    /// Lets this remote in, also after a restart.
    pub fn save_remote(&self, remote: Remote) -> Result<(), Error> {
        // A crash can leave half of it, which lets nobody in.
        fs::write(remote_file(), serde_json::to_vec(&remote)?)?;
        self.set_remote(Some(remote));
        Ok(())
    }

    /// Lets only this computer in. An error means that the saved setting is still there for the next start.
    pub fn forget_remote(&self) -> io::Result<()> {
        self.set_remote(None);
        fs::remove_file(remote_file()).or_else(|e| match e.kind() {
            io::ErrorKind::NotFound => Ok(()),
            _ => Err(e),
        })
    }

    /// Ends when the device is revoked, or when remote access is turned off or changed.
    pub async fn ended(&self, device: &Device) {
        let mut remote = self.remote.subscribe();
        if remote.borrow_and_update().is_none() {
            return;
        }
        tokio::select! {
            () = device.revoked() => {}
            _ = remote.changed() => {}
        }
    }

    /// Signed, so `--link` can make one without asking the running server.
    pub fn link(&self) -> Result<String, Error> {
        let code = self.code("link", now(), &random(16)?);
        Ok(format!("http://127.0.0.1:{}/login?code={code}", self.port))
    }

    /// As `link`, but for a device that comes in through `tailscale serve`. Neither link works in place of the other.
    #[allow(dead_code)] // not in dash
    pub fn remote_link(&self, remote: &Remote) -> Result<String, Error> {
        let code = self.code("remote", now(), &random(16)?);
        Ok(format!("https://{}/login?code={code}", remote.host))
    }

    /// What `dash` shows the server. A login cookie is not enough for that, so a page cannot do it.
    #[allow(dead_code)] // the server only checks it
    pub fn dash_code(&self) -> Result<String, Error> {
        Ok(self.code("dash", now(), &random(16)?))
    }

    /// What the server answers to that code, so that `dash` does not type into another program that took the port.
    pub fn dash_proof(&self, code: &str) -> String {
        sign(&self.secret, &format!("dash-server {} {code}", self.port))
    }

    fn code(&self, kind: &str, made: u64, nonce: &str) -> String {
        let mac = sign(
            &self.secret,
            &format!("{kind} {} {made} {nonce}", self.port),
        );
        format!("{made}.{nonce}.{mac}")
    }

    /// True once per link. Links from before this start are refused, because what was used then is forgotten.
    pub fn redeem(&self, code: &str) -> bool {
        self.redeem_at("link", code, now())
    }

    pub fn redeem_remote(&self, code: &str) -> bool {
        self.redeem_at("remote", code, now())
    }

    pub fn redeem_dash(&self, code: &str) -> bool {
        self.redeem_at("dash", code, now())
    }

    fn redeem_at(&self, kind: &str, code: &str, now: u64) -> bool {
        let parts: Vec<&str> = code.split('.').collect();
        let [made, nonce, _] = parts[..] else {
            return false;
        };
        let Ok(at) = made.parse::<u64>() else {
            return false;
        };
        if !is_hex(nonce, 32) || !same(code, &self.code(kind, at, nonce)) {
            return false;
        }
        let fresh = |at: u64| now.saturating_sub(at) <= LINK_MS;
        if at < self.started || at > now || !fresh(at) {
            return false;
        }
        let mut used = self.used.lock().unwrap_or_else(|e| e.into_inner());
        used.retain(|_, made| fresh(*made));
        used.insert(nonce.into(), at).is_none()
    }

    /// Whether a Cookie header holds the login.
    pub fn known(&self, header: &str) -> bool {
        values(header, COOKIE).any(|value| same(value, &self.pass))
    }

    /// The remote device whose login a Cookie header holds, if it is not revoked.
    pub fn device(&self, header: &str) -> Option<Device> {
        values(header, DEVICE_COOKIE).find_map(|value| {
            let (id, pass) = value.split_once('.')?;
            let device = Device::parse(id)?;
            (same(pass, &self.device_pass(id)) && device.file().is_file()).then_some(device)
        })
    }

    fn device_pass(&self, id: &str) -> String {
        sign(&self.secret, &format!("device {id}"))
    }

    /// Makes a login for a remote device and gives its cookie. `about` is for the list of devices.
    pub fn new_device(&self, about: &str) -> Result<String, Error> {
        let device = Device { id: random(16)? };
        fs::create_dir_all(devices_folder())?;
        let about: String = about.chars().take(200).collect();
        fs::File::create_new(device.file())?.write_all(about.as_bytes())?;
        let (id, pass) = (&device.id, self.device_pass(&device.id));
        Ok(format!(
            "{DEVICE_COOKIE}={id}.{pass}; Secure; HttpOnly; SameSite=Strict; Path=/; Max-Age={YEAR}"
        ))
    }

    pub fn cookie(&self) -> String {
        let pass = &self.pass;
        format!("{COOKIE}={pass}; HttpOnly; SameSite=Strict; Path=/; Max-Age={YEAR}")
    }
}

/// The values that a Cookie header has for a name.
fn values<'a>(header: &'a str, name: &str) -> impl Iterator<Item = &'a str> {
    header.split(';').filter_map(move |part| {
        let (own, value) = part.split_once('=')?;
        (own.trim() == name).then(|| value.trim())
    })
}

fn sign(secret: &str, text: &str) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("any key length works");
    mac.update(text.as_bytes());
    hex(&mac.finalize().into_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_works_once_for_its_port_and_not_after_a_restart() {
        let secret = "ab".repeat(32);
        let nonce = |n: u8| hex(&[n; 16]);
        let access = Access::new(secret.clone(), 1, 1000);
        let early = access.code("link", 1000, &nonce(1));
        assert!(access.redeem_at("link", &early, 1000 + LINK_MS));
        assert!(!access.redeem_at("link", &early, 1000 + LINK_MS));
        assert!(!access.redeem_at(
            "link",
            &access.code("link", 1000, &nonce(2)),
            1001 + LINK_MS
        ));
        assert!(!access.redeem_at("link", &access.code("link", 999, &nonce(3)), 1000));
        assert!(!access.redeem_at("link", &access.code("link", 1001, &nonce(4)), 1000));
        let other = Access::new(secret, 2, 1000);
        assert!(!other.redeem_at("link", &access.code("link", 1000, &nonce(5)), 1000));
        let wrong = Access::new("cd".repeat(32), 1, 1000);
        assert!(!wrong.redeem_at("link", &access.code("link", 1000, &nonce(5)), 1000));
        let dash = access.code("dash", 1000, &nonce(6));
        assert!(!access.redeem_at("link", &dash, 1000));
        assert!(access.redeem_at("dash", &dash, 1000));
        assert!(!access.redeem_at("dash", &dash, 1000));
        for code in ["", "..", "1000", &format!("+{early}"), &format!("{early}.")] {
            assert!(!access.redeem_at("link", code, 1000), "{code}");
        }
    }

    /// Printed by auth.js for the same secret, so that one login covers both versions.
    #[test]
    fn signs_like_the_node_version() {
        let access = Access::new("ab".repeat(32), 4890, 0);
        assert_eq!(
            access.pass,
            "cd4e2e3baf8f63e79c7613bedb4bb7e62abcdde4291301d909b0d4f0696c5c5b"
        );
        assert_eq!(
            access.code("link", 5, &"0".repeat(32)),
            "5.00000000000000000000000000000000.04ac72e6f83a093020a20b166f80bd925dd3aaf93f3c8091ee508eb4e951702e"
        );
    }
}

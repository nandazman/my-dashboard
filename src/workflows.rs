//! The flows that the user saved on the Workflows page, and starting one. Each is a file that
//! flows/run.mjs can read, in the folder of the dashboard. Only the runner knows what a right flow is.

use std::{
    fs, io,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use serde::Serialize;
use serde_json::Value;
use tokio::{
    process::Command,
    time::{sleep, timeout},
};

use crate::{auth, js, open_session};

/// Written beside the flows, so that the runner is there without the repository.
const RUNNER: [(&str, &str); 2] = [
    ("run.mjs", include_str!("../flows/run.mjs")),
    ("validate.mjs", include_str!("../flows/validate.mjs")),
];
const FEATURE: &str = include_str!("../flows/feature.json");
const MAX_FILE: u64 = 1 << 20;
const MAX_NODES: usize = 1000;
const CHECK_TIME: Duration = Duration::from_secs(15);
const START_TIME: Duration = Duration::from_secs(15);

/// The places of the steps on the canvas.
type Places = Vec<[f64; 2]>;

#[derive(Serialize)]
pub struct Flow {
    name: String,
    /// The file as it is. It can be wrong if something else wrote it.
    text: String,
    places: Option<Places>,
    /// When the file last changed, to notice that another window or program did that.
    changed: f64,
}

pub enum Wrong {
    Name,
    Unknown,
    /// Another flow has the name, or the file is not the one that the page read.
    Changed(&'static str),
    Places,
    Flow(String),
    File(io::Error),
}

impl From<io::Error> for Wrong {
    fn from(e: io::Error) -> Self {
        Self::File(e)
    }
}

/// Safe as a file name and as an argument. The same rule as NAME in flows/validate.mjs.
pub fn is_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    let word = |b: &u8| b.is_ascii_alphanumeric() || b"-_".contains(b);
    // Windows opens a device for these, also with an extension.
    let lower = name.to_ascii_lowercase();
    let port = lower
        .strip_prefix("com")
        .or_else(|| lower.strip_prefix("lpt"));
    let port = port.is_some_and(|n| n.len() == 1 && n.as_bytes()[0].is_ascii_digit());
    (1..=60).contains(&bytes.len())
        && bytes[0].is_ascii_alphanumeric()
        && bytes.iter().all(word)
        && !port
        && !["con", "prn", "aux", "nul"].contains(&&*lower)
}

fn folder() -> PathBuf {
    auth::folder().join("workflows")
}

fn file(name: &str) -> PathBuf {
    folder().join(format!("{name}.json"))
}

/// A name has no dot, so this is never a flow.
fn places_file(name: &str) -> PathBuf {
    folder().join(format!("{name}.places.json"))
}

fn changed(file: &Path) -> Option<f64> {
    Some(js::ms(fs::metadata(file).ok()?.modified().ok()?).floor())
}

/// Puts the first flow there. Only once: the user may delete it.
pub fn prepare() -> io::Result<()> {
    if !folder().exists() {
        fs::create_dir_all(folder())?;
        fs::write(file("feature"), FEATURE)?;
    }
    Ok(())
}

pub fn all() -> Vec<Flow> {
    let flow = |entry: fs::DirEntry| {
        let found = entry.file_name().into_string().ok()?;
        let name = found.strip_suffix(".json").filter(|name| is_name(name))?;
        if entry.metadata().ok()?.len() > MAX_FILE {
            return None;
        }
        let places = fs::read(places_file(name)).unwrap_or_default();
        Some(Flow {
            name: name.into(),
            changed: changed(&entry.path())?,
            text: String::from_utf8_lossy(&fs::read(entry.path()).ok()?).into_owned(),
            places: serde_json::from_slice(&places).ok(),
        })
    };
    let all = fs::read_dir(folder()).into_iter().flatten().flatten();
    let mut all: Vec<_> = all.filter_map(flow).collect();
    all.sort_by(|a, b| a.name.cmp(&b.name));
    all
}

/// `node run.mjs`, without a window and without what belongs to the session that started the dashboard.
fn runner() -> io::Result<Command> {
    let dir = auth::folder().join("runner");
    fs::create_dir_all(&dir)?;
    for (name, text) in RUNNER {
        let file = dir.join(name);
        if fs::read(&file).ok().as_deref() != Some(text.as_bytes()) {
            fs::write(file, text)?;
        }
    }
    let node = skills::program("node")
        .map_err(|e| io::Error::other(format!("{e} Workflows need Node.js.")))?;
    let mut command = Command::new(node);
    command
        .arg(dir.join("run.mjs"))
        .current_dir(&dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        // The port of this server is not for a program that an agent starts.
        .env_remove("PORT");
    for name in open_session::INHERITED {
        command.env_remove(name);
    }
    #[cfg(windows)]
    command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    Ok(command)
}

/// Asks the runner. Its own words say what is wrong.
async fn check(file: &Path) -> Result<(), Wrong> {
    let mut command = runner()?;
    command
        .arg("--check")
        .arg(file)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let late = |_| io::Error::other("Node.js did not answer in time.");
    let said = timeout(CHECK_TIME, command.output())
        .await
        .map_err(late)??;
    if said.status.success() && said.stdout.starts_with(b"Valid.") {
        return Ok(());
    }
    let why = String::from_utf8_lossy(&said.stderr);
    Err(Wrong::Flow(js::cut(js::trim(&why), 1000)))
}

const TAKEN: &str = "There is already a workflow with that name. Choose another one.";
const STALE: &str = "This workflow was changed or deleted somewhere else. Reload the page to see it. Copy what you want to keep first.";

/// `was` is the name and the time of change of the file that the page read, or None for a new flow.
/// The answer is the new time of change.
pub async fn save(
    name: &str,
    was: Option<(&str, f64)>,
    text: &str,
    places: &Value,
) -> Result<f64, Wrong> {
    if !is_name(name) || was.is_some_and(|(old, _)| !is_name(old)) {
        return Err(Wrong::Name);
    }
    let places: Option<Places> =
        serde_json::from_value(places.clone()).map_err(|_| Wrong::Places)?;
    if places.as_ref().is_some_and(|p| p.len() > MAX_NODES) {
        return Err(Wrong::Places);
    }
    let _only = SAVING.lock().await;
    let old = was.filter(|(old, _)| *old != name);
    if old.is_some() || was.is_none() {
        // Also one that differs only in capitals, where the disk sees no difference.
        if file(name).exists() {
            return Err(Wrong::Changed(TAKEN));
        }
    }
    if was.is_some_and(|(old, at)| changed(&file(old)) != Some(at)) {
        return Err(Wrong::Changed(STALE));
    }
    fs::create_dir_all(folder())?;
    // Checked in a second file, which then takes the place of the first: a crash cannot leave half of it.
    let random = crate::new_token().map_err(io::Error::other)?;
    let draft = folder().join(format!("draft.{random}"));
    let written = async {
        fs::write(&draft, text)?;
        check(&draft).await?;
        match places {
            Some(places) => fs::write(places_file(name), serde_json::json!(places).to_string())?,
            None => gone(&places_file(name))?,
        }
        Ok(fs::rename(&draft, file(name))?)
    };
    let written: Result<(), Wrong> = written.await;
    if written.is_err() {
        let _ = fs::remove_file(&draft);
    }
    written?;
    if let Some((old, _)) = old {
        gone(&file(old))?;
        gone(&places_file(old))?;
    }
    changed(&file(name)).ok_or_else(|| io::Error::other("The file is gone again.").into())
}

/// One save at a time, so that nothing changes between the checks and the write.
static SAVING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn gone(file: &Path) -> io::Result<()> {
    match fs::remove_file(file) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

pub async fn delete(name: &str) -> Result<(), Wrong> {
    if !is_name(name) {
        return Err(Wrong::Name);
    }
    let _only = SAVING.lock().await;
    gone(&file(name))?;
    gone(&places_file(name))?;
    Ok(())
}

/// Starts a saved flow in a folder that the caller has checked. The answer is the id of the run.
/// Each value is an argument of its own: no shell reads them.
// ponytail: on Windows a run ends with the server, as the terminals do (job.rs). On Linux it goes on.
pub async fn start(name: &str, task: &str, cwd: &str) -> Result<String, Wrong> {
    if !is_name(name) || !file(name).is_file() {
        return Err(Wrong::Unknown);
    }
    check(&file(name)).await?;
    let random = crate::new_token().map_err(io::Error::other)?;
    let time = js::iso(js::now()).replace([':', '.'], "-");
    let id = format!("{time}-{}", &random[..8]);
    let mut command = runner()?;
    // The options come first: the runner takes the first "--cwd", and a task can be that word.
    command.args(["--cwd", cwd, "--run-id", &id, name, task]);
    let mut child = command.spawn()?;
    let summary = auth::folder().join("flows").join(&id).join("summary.json");
    let began = async {
        loop {
            // First, as a short run can have ended by now.
            let ended = child.try_wait()?.is_some();
            if summary.exists() {
                return Ok(());
            }
            if ended {
                return Err(io::Error::other("The runner stopped at once."));
            }
            sleep(Duration::from_millis(50)).await;
        }
    };
    let late = |_| io::Error::other("The runner did not start in time.");
    let began = timeout(START_TIME, began).await.map_err(late);
    if let Err(e) = began.and_then(|began| began) {
        let _ = child.kill().await;
        return Err(e.into());
    }
    // So that the system can forget it when it ends.
    tokio::spawn(async move { child.wait().await });
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_never_a_path_an_option_or_a_device() {
        for good in ["a", "feature", "My_flow-2", "com", "com10", "console"] {
            assert!(is_name(good), "{good}");
        }
        let long = "x".repeat(61);
        for bad in [
            "", ".", "..", "../a", "a/b", r"a\b", "a.json", "a:b", "-x", "--cwd", "_x", "a b",
            "a\n", "a\0", "é", "CON", "nul", "Com1", "lpt9", &long,
        ] {
            assert!(!is_name(bad), "{bad:?}");
        }
    }
}

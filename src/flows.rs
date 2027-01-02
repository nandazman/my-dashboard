//! The steps of a flow run (flows/run.mjs), listed as sub-agents of the session that started the run.
//! The runner writes `flows/<run>/` in the folder of the dashboard. Its files are read as untrusted.

use std::{
    collections::HashSet,
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
    time::Duration,
};

use serde_json::{Value, json};
use tokio::time::sleep;

use crate::{
    js,
    meter::Usage,
    runs::{Agent, RECENT_MS, Session},
};

/// A runner writes its summary every 10 seconds. One that was killed stops doing that.
const ALIVE_MS: f64 = 60_000.0;
const MAX_FILE: u64 = 1 << 20;
const MAX_CALLS: usize = 100;
/// How long a runner may take to end its agents.
const STOP_TIME: Duration = Duration::from_secs(15);
const STOP_LOOK: Duration = Duration::from_millis(200);
/// On the Workflows page.
const MAX_RUNS: usize = 200;

pub struct Run {
    parent: String,
    /// Neither finished nor killed.
    alive: bool,
    changed: f64,
    pub steps: Vec<Step>,
}

pub struct Step {
    /// The id of the sub-agent: "flow-<run>-<call>".
    pub id: String,
    /// The session of the CLI, once it has told it.
    pub session: Option<String>,
    call: String,
    dir: PathBuf,
    tool: &'static str,
    model: Option<String>,
    status: &'static str,
    usage: Option<Usage>,
    started: Option<String>,
    ended: Option<String>,
}

/// Safe as a part of a file name, an address and a test id.
fn name(value: &Value) -> Option<&str> {
    let ok = |b: u8| b.is_ascii_alphanumeric() || b == b'-' || b == b'_';
    value
        .as_str()
        .filter(|s| (1..=100).contains(&s.len()) && s.bytes().all(ok))
}

fn text(file: &Path) -> Option<String> {
    let mut bytes = Vec::new();
    let file = File::open(file).ok()?;
    file.take(MAX_FILE).read_to_end(&mut bytes).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

fn step(run: &str, dir: &Path, alive: bool, row: &Value) -> Option<Step> {
    let call = name(&row["call"])?;
    let tool = ["claude", "codex", "opencode"]
        .into_iter()
        .find(|tool| row["tool"] == *tool)?;
    let status = match row["status"].as_str()? {
        "ok" => "done",
        "failed" => "failed",
        "running" if alive => "running",
        _ => "stopped",
    };
    let count = |key: &str| row[key].as_u64();
    let usage = (count("input").is_some() || count("output").is_some()).then(|| Usage {
        input: count("input").unwrap_or(0),
        output: count("output").unwrap_or(0),
        cache_write: 0,
        cache_read: 0,
    });
    let from = row["started"].as_f64().filter(|at| *at > 0.0 && *at < 1e14);
    let seconds = row["seconds"].as_f64().unwrap_or(0.0).clamp(0.0, 1e7);
    let model = row["model"].as_str().filter(|m| *m != "default");
    Some(Step {
        id: format!("flow-{run}-{call}"),
        session: name(&row["sessionId"]).map(Into::into),
        call: call.into(),
        dir: dir.into(),
        tool,
        model: model.map(|m| js::cut(&js::one_line(m), 100)),
        status,
        usage,
        started: from.map(js::iso),
        ended: from
            .filter(|_| status != "running")
            .map(|at| js::iso(at + seconds * 1000.0)),
    })
}

/// What a runner wrote in the folder of a run.
struct Found {
    id: String,
    dir: PathBuf,
    summary: Value,
    changed: f64,
    /// Neither finished nor killed.
    alive: bool,
}

/// None if its last change was `age` ago or longer, or if it is not a run.
fn open(dir: &Path, id: &str, now: f64, age: f64) -> Option<Found> {
    let id = name(&json!(id))?.to_string();
    let dir = dir.join(&id);
    let file = dir.join("summary.json");
    let changed = js::ms(fs::metadata(&file).ok()?.modified().ok()?);
    if now - changed >= age {
        return None;
    }
    let summary: Value = serde_json::from_str(&text(&file)?).ok()?;
    let alive = summary["finished"].is_null() && now - changed < ALIVE_MS;
    Some(Found {
        id,
        dir,
        summary,
        changed,
        alive,
    })
}

impl Found {
    fn steps(&self) -> Vec<Step> {
        let calls = self.summary["calls"].as_array();
        let calls = calls.into_iter().flatten().take(MAX_CALLS);
        let step = |row| step(&self.id, &self.dir, self.alive, row);
        calls.filter_map(step).collect()
    }

    /// For the Workflows page.
    fn shown(&self) -> Value {
        let line = |value: &Value, max| value.as_str().map(|s| js::cut(s, max));
        let row = |row: &Value| {
            let step = step(&self.id, &self.dir, self.alive, row)?;
            let pass = row["verdict"]["pass"].as_bool();
            Some(json!({
                "call": step.call, "tool": step.tool, "model": step.model, "status": step.status,
                "input": row["input"].as_u64(), "output": row["output"].as_u64(),
                "seconds": row["seconds"].as_f64(), "started": row["started"].as_f64(),
                "error": line(&row["error"], 2000),
                "verdict": pass.map(|pass| json!({ "pass": pass, "issues": line(&row["verdict"]["issues"], 2000) })),
            }))
        };
        let (run, calls) = (&self.summary, self.summary["calls"].as_array());
        let calls = calls.into_iter().flatten().take(MAX_CALLS);
        let status = match (run["finished"].is_null(), run["error"].is_null()) {
            (false, _) if run["stopped"] == true => "stopped",
            (false, true) => "done",
            (false, false) => "failed",
            _ if self.alive => "running",
            _ => "stopped",
        };
        json!({
            "id": self.id, "status": status,
            // Of a saved flow. Another one only has its file.
            "name": line(&run["name"], 100), "file": line(&run["flow"], 1000),
            "task": line(&run["task"], 2000), "cwd": line(&run["cwd"], 1000), "error": line(&run["error"], 2000),
            "fromSession": run["parentSessionId"].is_string(),
            "started": run["started"].as_f64(), "changed": self.changed,
            "calls": calls.filter_map(row).collect::<Vec<_>>(),
        })
    }
}

/// The runs of the last 24 hours in `root` that a session started.
// ponytail: every poll reads them all again; cache by time of change if there are ever hundreds a day.
pub fn read(root: &Path, now: f64) -> Vec<Run> {
    let Ok(all) = fs::read_dir(root) else {
        return Vec::new();
    };
    let run = |entry: fs::DirEntry| {
        let found = open(root, entry.file_name().to_str()?, now, RECENT_MS)?;
        Some(Run {
            parent: name(&found.summary["parentSessionId"])?.to_string(),
            alive: found.alive,
            changed: found.changed,
            steps: found.steps(),
        })
    };
    all.flatten().filter_map(run).collect()
}

/// The newest runs in `root`, whoever started them.
pub fn all(root: &Path, now: f64) -> Vec<Value> {
    let names = fs::read_dir(root).into_iter().flatten().flatten();
    let names = names.filter_map(|entry| entry.file_name().into_string().ok());
    // A name starts with the time.
    let mut names: Vec<_> = names.collect();
    names.sort_unstable_by(|a, b| b.cmp(a));
    let runs = names.iter().filter_map(|id| open(root, id, now, f64::MAX));
    runs.take(MAX_RUNS).map(|run| run.shown()).collect()
}

/// The prompt and the output of one call.
pub fn call(root: &Path, now: f64, run: &str, call: &str) -> Option<(String, String)> {
    let steps = open(root, run, now, f64::MAX)?.steps();
    let step = steps.into_iter().find(|step| step.call == call)?;
    Some(step.prompt_and_report())
}

pub enum NotStopped {
    Unknown,
    /// For the user.
    Why(&'static str),
    File(io::Error),
}

/// Asks the runner to end itself and its agents, and waits until it has. Nothing is killed from here: a pid in
/// the summary can be old, or of another program by now.
pub async fn stop(root: &Path, id: &str) -> Result<&'static str, NotStopped> {
    let find = || open(root, id, js::now(), f64::MAX).ok_or(NotStopped::Unknown);
    let run = find()?;
    if !run.summary["finished"].is_null() {
        return Err(NotStopped::Why("Nothing to stop: this run has ended."));
    }
    if !run.alive {
        return Err(NotStopped::Why(
            "Nothing stopped: the runner gave no sign of life for a minute, so it was killed or hangs. If agents of this run still work, end them in the task manager.",
        ));
    }
    // Never through a link or over a file that is there.
    let marker = File::options()
        .write(true)
        .create_new(true)
        .open(run.dir.join("stop"));
    match marker {
        Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(NotStopped::File(e)),
        _ => {}
    }
    let mut left = STOP_TIME;
    while !left.is_zero() {
        sleep(STOP_LOOK).await;
        left = left.saturating_sub(STOP_LOOK);
        // It can be half written for a moment.
        let Ok(now) = find() else { continue };
        if now.summary["stopped"] == true {
            return Ok("Stopped the run and its agents.");
        }
        if !now.summary["finished"].is_null() {
            return Ok("The run ended by itself just before.");
        }
    }
    Err(NotStopped::Why(
        "The runner was asked to stop, and has not done that yet. It stops as soon as it sees the request. An older runner never does.",
    ))
}

/// The step that a request names by parent session and sub-agent id.
pub fn find(root: &Path, now: f64, parent: &str, id: &str) -> Option<Step> {
    let runs = read(root, now).into_iter().filter(|r| r.parent == parent);
    runs.flat_map(|r| r.steps).find(|s| s.id == id)
}

impl Step {
    pub fn prompt_and_report(&self) -> (String, String) {
        let read = |kind: &str| {
            let file = self
                .dir
                .join("calls")
                .join(format!("{}.{kind}.txt", self.call));
            text(&file).unwrap_or_default()
        };
        (read("prompt"), read("output"))
    }

    /// `own` is the row that its session would have.
    fn agent(self, own: Option<&Session>) -> Agent {
        // "01-plan" is the step "plan".
        let step = self.call.split_once('-').map_or(&*self.call, |(_, id)| id);
        let context = own.and_then(|s| s.main_context.clone());
        let model = context.as_ref().map(|c| c.model.clone());
        let model = model.filter(|m| !m.is_empty());
        Agent {
            description: format!(
                "{step} · {} · {}",
                self.tool,
                if self.status == "done" {
                    "ok"
                } else {
                    self.status
                }
            ),
            agent_type: "flow step".into(),
            model: model.or(self.model),
            effort: None,
            skills: Vec::new(),
            tools: 0,
            files: 0,
            started: self.started,
            ended: self.ended,
            status: if self.status == "failed" {
                "stopped"
            } else {
                self.status
            },
            waiting_for: None,
            // The log of the session splits the input by cache.
            usage: own.and_then(|s| s.main_usage).or(self.usage),
            context,
            id: self.id,
        }
    }
}

/// Moves the sessions of the steps under the session that started the run, if that one is listed.
pub fn nest(sessions: &mut Vec<Session>, runs: Vec<Run>) {
    let children: HashSet<String> = runs
        .iter()
        .flat_map(|r| r.steps.iter().filter_map(|s| s.session.clone()))
        .collect();
    let mut nested = HashSet::new();
    for run in runs {
        let listed = |s: &Session| s.id == run.parent && !s.hidden && !children.contains(&s.id);
        let Some(at) = sessions.iter().position(listed) else {
            continue;
        };
        for step in run.steps {
            let own = step
                .session
                .as_ref()
                .and_then(|id| sessions.iter().find(|s| s.id == *id));
            nested.extend(own.map(|s| s.id.clone()));
            let agent = step.agent(own);
            sessions[at].agents.push(agent);
        }
        let parent = &mut sessions[at];
        parent.agents.sort_by(|a, b| a.started.cmp(&b.started));
        if run.alive {
            if parent.status == "idle" {
                parent.status = "active";
            }
            let changed = js::iso(run.changed);
            if changed > parent.last_activity {
                parent.last_activity = changed;
            }
        }
    }
    // One that the user has opened here keeps its row.
    sessions.retain(|s| s.terminal.is_some() || !nested.contains(&s.id));
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_killed_runner_does_not_run_and_bad_names_are_left_out() {
        let row = |call: &str, session: &str| json!({ "call": call, "tool": "opencode", "status": "running", "sessionId": session, "input": 5 });
        let dir = Path::new("d");
        let live = step("r", dir, true, &row("01-a", "ses_1")).unwrap();
        let dead = step("r", dir, false, &row("01-a", "a/../b")).unwrap();
        assert_eq!((live.status, dead.status), ("running", "stopped"));
        assert_eq!((dead.session, live.usage.unwrap().input), (None, 5));
        assert!(step("r", dir, true, &row("..\\x", "s")).is_none());

        let root = std::env::temp_dir().join(format!("flows-{}", std::process::id()));
        fs::create_dir_all(root.join("r")).unwrap();
        let summary =
            json!({ "parentSessionId": "p", "finished": null, "calls": [row("01-a", "s")] });
        fs::write(root.join("r/summary.json"), summary.to_string()).unwrap();
        let now = js::now();
        let states = |at: f64| {
            let runs = read(&root, at);
            runs.iter()
                .map(|r| (r.alive, r.steps[0].status))
                .collect::<Vec<_>>()
        };
        assert_eq!(states(now), [(true, "running")]);
        assert_eq!(states(now + 2.0 * ALIVE_MS), [(false, "stopped")]);
        assert!(states(now + 2.0 * RECENT_MS).is_empty());
        // The Workflows page also lists old runs, and those without a session.
        let shown = all(&root, now + 2.0 * RECENT_MS);
        assert_eq!(
            (&shown[0]["id"], &shown[0]["status"]),
            (&json!("r"), &json!("stopped"))
        );
        let summary = json!({ "parentSessionId": null, "name": "f", "finished": 1, "error": null, "calls": [row("01-a", "s")] });
        fs::write(root.join("r/summary.json"), summary.to_string()).unwrap();
        assert!(read(&root, now).is_empty());
        let shown = all(&root, now);
        assert_eq!(
            (&shown[0]["name"], &shown[0]["status"]),
            (&json!("f"), &json!("done"))
        );
        assert!(call(&root, now, "r", "01-a").is_some());
        for (run, step) in [("..", "01-a"), ("r", "..\\x"), ("r/../r", "01-a"), ("", "")] {
            assert!(call(&root, now, run, step).is_none());
        }
        fs::remove_dir_all(root).unwrap();
    }
}

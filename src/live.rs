//! A popup is logged only after it is answered, so Claude Code is also asked what each open session
//! is doing.

use std::{
    process::Stdio,
    sync::Arc,
    time::{Duration, Instant},
};

use serde_json::Value;
use tokio::{process::Command, sync::Mutex};

use crate::{
    js,
    runs::{Live, Open},
};

const MAX_OUTPUT: usize = 4 * 1024 * 1024;

pub struct LiveReader {
    command: Vec<String>,
    keep: Duration,
    limit: Duration,
    last: Mutex<Option<(Instant, Arc<Live>)>>,
}

impl LiveReader {
    pub fn new(command: Vec<String>, limit: Duration) -> Self {
        Self {
            command,
            keep: Duration::from_secs(3),
            limit,
            last: Mutex::new(None),
        }
    }

    pub fn claude() -> Self {
        let command = ["claude", "agents", "--json"].map(Into::into).into();
        Self::new(command, Duration::from_secs(3))
    }

    /// By session id. Empty when the command fails.
    pub async fn read(&self) -> Arc<Live> {
        // Requests that arrive while the command runs wait here and share its result.
        let mut last = self.last.lock().await;
        if let Some((at, live)) = &*last
            && at.elapsed() < self.keep
        {
            return live.clone();
        }
        self.renew(&mut last).await
    }

    /// As it is now, not some seconds ago.
    pub async fn fresh(&self) -> Arc<Live> {
        self.renew(&mut *self.last.lock().await).await
    }

    async fn renew(&self, last: &mut Option<(Instant, Arc<Live>)>) -> Arc<Live> {
        let live = Arc::new(self.run().await.unwrap_or_default());
        *last = Some((Instant::now(), live.clone()));
        live
    }

    /// None when the command fails.
    pub async fn run(&self) -> Option<Live> {
        let mut command = Command::new(skills::program(&self.command[0]).ok()?);
        command
            .args(&self.command[1..])
            .stdin(Stdio::null())
            .kill_on_drop(true);
        #[cfg(windows)]
        command.creation_flags(0x0800_0000); // no console window
        let output = tokio::time::timeout(self.limit, command.output())
            .await
            .ok()?
            .ok()?;
        if !output.status.success() || output.stdout.len() > MAX_OUTPUT {
            return None;
        }
        Some(parse(&serde_json::from_slice(&output.stdout).ok()?))
    }
}

fn parse(listed: &Value) -> Live {
    let mut live = Live::new();
    for s in listed.as_array().into_iter().flatten() {
        let (Some(id), Some(status)) = (s["sessionId"].as_str(), s["status"].as_str()) else {
            continue;
        };
        let pid = s["pid"].as_u64().and_then(|pid| u32::try_from(pid).ok());
        let mut pids = live.get(id).map_or_else(Vec::new, |o| o.pids.clone());
        pids.extend(pid);
        // One session can be listed twice; waiting wins, then busy.
        let old = live.get(id).map_or("", |o| o.status.as_str());
        if !id.is_empty()
            && !status.is_empty()
            && old != "waiting"
            && (old != "busy" || status == "waiting")
        {
            let open = Open {
                status: status.into(),
                waiting_for: js::string(&s["waitingFor"], ""),
                pids: Vec::new(),
            };
            live.insert(id.into(), open);
        }
        if let Some(open) = live.get_mut(id) {
            open.pids = pids;
        }
    }
    live
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(code: &str) -> Vec<String> {
        ["node", "-e", code].map(Into::into).into()
    }

    #[tokio::test]
    async fn reads_the_live_status_once_for_all_callers() {
        let calls = std::env::temp_dir().join(format!("live-calls-{}", std::process::id()));
        let _ = std::fs::remove_file(&calls);
        let listed = r#"[{"sessionId":"popup","pid":7,"status":"waiting","waitingFor":"input needed"},{"sessionId":"popup","pid":8,"status":"busy"},{"sessionId":"both","status":"busy"},{"sessionId":"both","status":"idle"},{"sessionId":"both","status":"waiting"},{"sessionId":"working","status":"busy"},{"sessionId":"background","state":"blocked"}]"#;
        let code = format!(
            "require('fs').appendFileSync({:?}, 'x'); console.log({listed:?})",
            calls.to_str().unwrap()
        );
        let reader = LiveReader::new(node(&code), Duration::from_secs(20));
        let (one, two) = tokio::join!(reader.read(), reader.read());
        let three = reader.read().await;
        assert!(Arc::ptr_eq(&one, &two) && Arc::ptr_eq(&one, &three));
        assert_eq!(std::fs::read_to_string(&calls).unwrap(), "x");
        std::fs::remove_file(&calls).unwrap();
        assert_eq!(one.len(), 3);
        assert_eq!(one["popup"].status, "waiting");
        assert_eq!(one["popup"].waiting_for, "input needed");
        assert_eq!(one["popup"].pids, [7, 8]);
        assert_eq!(one["both"].status, "waiting");
        assert_eq!(one["working"].status, "busy");
    }

    /// A missing, failing, slow or garbled command leaves the log in charge.
    #[tokio::test]
    async fn a_broken_command_gives_nothing() {
        let broken = [
            vec!["no-such-program-here".to_string()],
            node("process.exit(1)"),
            node("console.log('nope')"),
            node("console.log('{}')"),
            node("setTimeout(() => {}, 60000)"),
        ];
        for command in broken {
            let reader = LiveReader::new(command.clone(), Duration::from_millis(500));
            assert!(reader.read().await.is_empty(), "{command:?}");
        }
    }
}

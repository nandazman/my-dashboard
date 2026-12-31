//! Turns the server's session list into notifications: one per change, none for what was there at the start.
//! Also keeps the list of active sessions, by the same rule as "Active now" in the page (public/nav.js).

use std::{
    cmp::Reverse,
    collections::HashMap,
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Claude Code is asked for popups with a short time limit, so the first lists can miss an old one.
const SETTLING_POLLS: u32 = 3;
/// Between a sub-agent's report and the main chat reading it, nothing seems to work for a moment.
const QUIET_POLLS: u32 = 2;
/// The page does not list older ones, so they could not be opened.
const FINISHED_FOR: Duration = Duration::from_secs(24 * 60 * 60);

/// The used part of a session in GET /api/runs.
#[derive(Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Session {
    pub id: String,
    pub title: String,
    pub status: String,
    pub waiting: bool,
    pub waiting_for: String,
    pub main_working: bool,
    pub agents: Vec<Agent>,
    pub last_activity: String,
    /// The user took it off the lists. It still notifies.
    pub hidden: bool,
    /// Not set for Claude Code.
    pub source: Option<String>,
    pub cwd: Option<String>,
    pub project: String,
    /// Set if the server runs the session.
    pub terminal: Option<Terminal>,
}

#[derive(Clone, Default, Deserialize)]
#[serde(default)]
pub struct Terminal {
    pub id: String,
    pub tool: String,
    /// The logs do not have the session: a shell, or a program that was just started.
    pub only: bool,
    /// `dash` shows it in the user's own terminal.
    pub dash: bool,
    /// The user closed the session in the page.
    pub closed: bool,
    /// The exit code. None while the program runs.
    pub exited: Option<u32>,
    /// The prompts that the server takes an answer to. Only the popup reads what is in them.
    pub asks: Vec<Value>,
}

#[derive(Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Agent {
    pub id: String,
    pub description: String,
    pub status: String,
    pub waiting_for: String,
}

/// In the order of the list: what needs the user comes first. Only the first three are notifications.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Permission,
    Answer,
    Finished,
    Working,
    Idle,
}

impl Kind {
    fn waits(text: &str) -> Self {
        match text {
            "Waiting for permission" => Self::Permission,
            _ => Self::Answer,
        }
    }

    pub fn asks(self) -> bool {
        matches!(self, Self::Permission | Self::Answer)
    }
}

/// A notification, or a row in the list of active sessions.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Notice {
    pub kind: Kind,
    pub id: String,
    pub session: String,
    pub source: &'static str,
    pub folder: String,
    pub detail: String,
    /// The sub-agents that work or wait.
    pub agents: Vec<Sub>,
    /// Whether the main chat can be interrupted, by the rule of the page (public/draw.js).
    pub stop: bool,
    /// Set if the session can be closed. Then its sub-agents can be stopped too.
    pub close: Option<Close>,
    /// The prompts that can be answered from here. A session can also wait without one.
    pub asks: Vec<Value>,
    /// Not in the list and the count. Its toasts still need to know when it stops waiting.
    pub hidden: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Sub {
    pub id: String,
    pub name: String,
    pub kind: Kind,
    pub detail: String,
}

/// The terminal to close, and what the user has to know before.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Close {
    pub terminal: String,
    pub tool: String,
    pub only: bool,
    pub dash: bool,
}

impl Session {
    /// What the main chat, or else a sub-agent, waits for.
    fn wait(&self) -> Option<&str> {
        if self.waiting {
            return Some(&self.waiting_for);
        }
        let agent = self.agents.iter().find(|a| a.status == "waiting");
        agent
            .filter(|_| self.status == "waiting")
            .map(|a| &*a.waiting_for)
    }

    fn working(&self) -> bool {
        let active = self.status == "active";
        // Then "active" only means that the program runs, so its end is not the end of any work.
        if self.terminal.as_ref().is_some_and(|t| t.only) {
            return false;
        }
        if self.source.is_some() {
            return active;
        }
        // "active" alone also means that the log changed in the last 2 minutes. "unknown" is a
        // sub-agent that has written nothing for 2 minutes, as during a long command.
        self.main_working
            || self
                .agents
                .iter()
                .any(|a| a.status == "running" || (active && a.status == "unknown"))
    }

    /// The sub-agents that work, by the same rule, or wait.
    fn open_agents(&self) -> Vec<Sub> {
        let open = |a: &Agent| {
            let (kind, detail) = match &*a.status {
                "waiting" => (Kind::waits(&a.waiting_for), &*a.waiting_for),
                "running" => (Kind::Working, ""),
                "unknown" if self.status == "active" => (Kind::Working, "quiet for 2 minutes"),
                _ => return None,
            };
            let name = match a.description.trim() {
                "" => "Sub-agent with no description",
                name => name,
            };
            Some(Sub {
                id: a.id.clone(),
                name: name.into(),
                kind,
                detail: detail.into(),
            })
        };
        self.agents.iter().filter_map(open).collect()
    }

    fn notice(&self, kind: Kind, detail: &str) -> Notice {
        let title = self.title.trim();
        let cwd = self.cwd.as_deref().unwrap_or_default();
        let folder = cwd.split(['/', '\\']).rfind(|part| !part.is_empty());
        // Only the server's own terminals can be stopped.
        let here = self.terminal.as_ref().filter(|t| t.exited.is_none());
        Notice {
            kind,
            id: self.id.clone(),
            source: match self.source.as_deref() {
                None => "Claude",
                Some("codex") => "Codex",
                Some("opencode") => "opencode",
                Some(_) => "Shell",
            },
            folder: match folder.unwrap_or(&self.project) {
                "" => "no project",
                folder => folder,
            }
            .into(),
            session: if title.is_empty() {
                "Untitled session"
            } else {
                title
            }
            .into(),
            detail: detail.into(),
            agents: self.open_agents(),
            stop: here.is_some() && self.main_working && !self.waiting,
            close: here.filter(|t| t.tool != "shell").map(|t| Close {
                terminal: t.id.clone(),
                tool: t.tool.clone(),
                only: t.only,
                dash: t.dash,
            }),
            asks: here.map(|t| t.asks.clone()).unwrap_or_default(),
            hidden: self.hidden,
        }
    }
}

#[derive(Default)]
struct Known {
    /// The last wait, and the session's last activity then. Kept after it ends, so that a list
    /// that misses it once does not announce it twice.
    wait: Option<(String, String)>,
    waiting: bool,
    working: bool,
    quiet: u32,
    /// Since when it is finished and not opened.
    finished: Option<Instant>,
}

#[derive(Default)]
pub struct Watch {
    polls: u32,
    /// The latest activity in the first list.
    start: String,
    /// A session that is gone from the list stays here: it can come back.
    known: HashMap<String, Known>,
}

impl Watch {
    pub fn update(&mut self, sessions: &[Session]) -> Vec<Notice> {
        if self.polls == 0 {
            let latest = sessions.iter().map(|s| &s.last_activity).max();
            self.start = latest.cloned().unwrap_or_default();
        }
        let settling = self.polls < SETTLING_POLLS;
        self.polls = self.polls.saturating_add(1);

        let mut notices = Vec::new();
        for s in sessions {
            let known = self.known.entry(s.id.clone()).or_default();
            if let Some(text) = s.wait() {
                let same = known.wait.as_ref().is_some_and(|(before, at)| {
                    before == text && (known.waiting || *at == s.last_activity)
                });
                let backlog = settling && s.last_activity <= self.start;
                if !same && !backlog {
                    notices.push(s.notice(Kind::waits(text), text));
                }
                *known = Known {
                    wait: Some((text.into(), s.last_activity.clone())),
                    waiting: true,
                    ..Known::default()
                };
                continue;
            }
            known.waiting = false;
            if s.terminal.as_ref().is_some_and(|t| t.closed) {
                known.working = false;
                known.quiet = 0;
                known.finished = None;
            } else if s.working() {
                known.working = true;
                known.quiet = 0;
                known.finished = None;
            } else if known.working {
                known.quiet += 1;
                if known.quiet == QUIET_POLLS {
                    known.working = false;
                    known.quiet = 0;
                    known.finished = Some(Instant::now());
                    notices.push(s.notice(Kind::Finished, ""));
                }
            }
        }
        notices
    }

    /// The user opened the session, so that it finished is no news any more.
    pub fn seen(&mut self, id: &str) {
        if let Some(known) = self.known.get_mut(id) {
            known.finished = None;
        }
    }

    /// The active sessions of the list that `update` read last, also the hidden ones.
    pub fn active(&self, sessions: &[Session]) -> Vec<Notice> {
        let row = |s: &Session| {
            let known = self.known.get(&s.id);
            let runs = s.terminal.as_ref().is_some_and(|t| t.exited.is_none());
            let (kind, detail) = if let Some(text) = s.wait() {
                (Kind::waits(text), text)
            } else if known.is_some_and(|k| k.working) {
                (Kind::Working, "")
            } else if known
                .and_then(|k| k.finished)
                .is_some_and(|at| runs || at.elapsed() < FINISHED_FOR)
            {
                (Kind::Finished, "")
            } else if runs {
                (Kind::Idle, "")
            } else {
                return None;
            };
            Some((s.notice(kind, detail), Reverse(s.last_activity.clone())))
        };
        let mut rows: Vec<_> = sessions.iter().filter_map(row).collect();
        rows.sort_by(|(a, at), (b, bt)| (a.kind, at).cmp(&(b.kind, bt)));
        rows.into_iter().map(|(row, _)| row).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn session(id: &str, at: u32, more: Value) -> Session {
        let mut all = json!({ "id": id, "title": format!("Title {id}"), "status": "idle", "waiting": false,
            "waitingFor": "", "agents": [], "lastActivity": format!("2026-01-01T00:00:{at:02}.000Z") });
        for (key, value) in more.as_object().unwrap() {
            all[key] = value.clone();
        }
        serde_json::from_value(all).unwrap()
    }

    fn waits(id: &str, at: u32, text: &str) -> Session {
        session(
            id,
            at,
            json!({ "status": "waiting", "waiting": true, "waitingFor": text }),
        )
    }

    fn works(id: &str, at: u32) -> Session {
        session(id, at, json!({ "status": "active", "mainWorking": true }))
    }

    /// Finished less than 2 minutes ago.
    fn rests(id: &str, at: u32) -> Session {
        session(id, at, json!({ "status": "active" }))
    }

    fn kinds(watch: &mut Watch, sessions: &[Session]) -> Vec<Kind> {
        watch.update(sessions).iter().map(|n| n.kind).collect()
    }

    /// A watch that is past its first lists.
    fn settled(sessions: &[Session]) -> Watch {
        let mut watch = Watch::default();
        for _ in 0..SETTLING_POLLS {
            assert_eq!(watch.update(sessions), []);
        }
        watch
    }

    #[test]
    fn the_backlog_is_silent() {
        let old = [
            waits("a", 1, "Tea?"),
            rests("b", 9),
            session("c", 2, json!({})),
        ];
        let mut watch = settled(&old);
        assert_eq!(watch.update(&old), []);
    }

    #[test]
    fn a_popup_that_the_first_list_missed_is_backlog_but_a_new_one_is_not() {
        let mut watch = Watch::default();
        assert_eq!(watch.update(&[rests("a", 1), rests("b", 5)]), []);
        let second = [
            waits("a", 1, "Waiting for permission"),
            waits("b", 6, "Tea?"),
        ];
        let notices = watch.update(&second);
        assert_eq!(notices.len(), 1);
        assert_eq!(
            (notices[0].kind, &*notices[0].session),
            (Kind::Answer, "Title b")
        );
        assert_eq!(watch.update(&second), []);
    }

    #[test]
    fn a_wait_is_told_once_and_the_next_one_again() {
        let mut watch = settled(&[works("a", 1)]);
        let tea = [waits("a", 2, "Tea?")];
        let expected = Notice {
            kind: Kind::Answer,
            id: "a".into(),
            session: "Title a".into(),
            source: "Claude",
            folder: "no project".into(),
            detail: "Tea?".into(),
            agents: vec![],
            stop: false,
            close: None,
            asks: vec![],
            hidden: false,
        };
        assert_eq!(watch.update(&tea), [expected]);
        assert_eq!(watch.update(&tea), []);
        // A sub-agent writes while the question is open.
        assert_eq!(watch.update(&[waits("a", 3, "Tea?")]), []);
        let permission = [waits("a", 4, "Waiting for permission")];
        assert_eq!(kinds(&mut watch, &permission), [Kind::Permission]);
        assert_eq!(watch.update(&[works("a", 5)]), []);
        let again = [waits("a", 6, "Waiting for permission")];
        assert_eq!(kinds(&mut watch, &again), [Kind::Permission]);
    }

    #[test]
    fn a_hidden_session_still_tells_when_it_waits() {
        let hide = |mut s: Session| {
            s.hidden = true;
            s
        };
        let mut watch = settled(&[hide(works("a", 1))]);
        let asked = [hide(waits("a", 2, "Waiting for permission"))];
        assert_eq!(kinds(&mut watch, &asked), [Kind::Permission]);
        assert!(watch.active(&asked)[0].hidden);
    }

    #[test]
    fn a_wait_that_one_list_misses_is_not_told_twice() {
        let mut watch = settled(&[works("a", 1)]);
        let asked = [waits("a", 2, "Waiting for permission")];
        assert_eq!(kinds(&mut watch, &asked), [Kind::Permission]);
        assert_eq!(watch.update(&[rests("a", 2)]), []);
        assert_eq!(watch.update(&asked), []);
        assert_eq!(watch.update(&[]), []);
        assert_eq!(watch.update(&asked), []);
    }

    #[test]
    fn finished_is_told_once_after_two_quiet_lists() {
        let mut watch = settled(&[works("a", 1)]);
        assert_eq!(watch.update(&[rests("a", 2)]), []);
        assert_eq!(kinds(&mut watch, &[rests("a", 2)]), [Kind::Finished]);
        assert_eq!(watch.update(&[session("a", 2, json!({}))]), []);
        // The next turn.
        assert_eq!(watch.update(&[works("a", 3)]), []);
        assert_eq!(watch.update(&[rests("a", 4)]), []);
        assert_eq!(kinds(&mut watch, &[rests("a", 4)]), [Kind::Finished]);
    }

    #[test]
    fn a_session_that_the_user_closed_is_not_finished() {
        let mut watch = settled(&[works("a", 1)]);
        let closed = [session("a", 2, json!({ "terminal": { "closed": true } }))];
        for _ in 0..3 {
            assert_eq!(watch.update(&closed), []);
        }
    }

    #[test]
    fn not_finished_while_a_sub_agent_runs_or_its_report_is_read() {
        let with = |at, status: &str, agent: &str| {
            session(
                "a",
                at,
                json!({ "status": status, "agents": [{ "status": agent }] }),
            )
        };
        let mut watch = settled(&[works("a", 1)]);
        for _ in 0..3 {
            assert_eq!(watch.update(&[with(2, "active", "running")]), []);
            // A long command: the sub-agent's log stands still.
            assert_eq!(watch.update(&[with(2, "active", "unknown")]), []);
        }
        assert_eq!(watch.update(&[with(3, "active", "done")]), []);
        assert_eq!(watch.update(&[works("a", 4)]), []);
        assert_eq!(watch.update(&[with(5, "active", "done")]), []);
        assert_eq!(
            kinds(&mut watch, &[with(5, "active", "done")]),
            [Kind::Finished]
        );
    }

    #[test]
    fn a_question_at_the_end_is_not_also_finished() {
        let mut watch = settled(&[works("a", 1)]);
        let asked = [waits("a", 2, "Asked a question: Continue?")];
        assert_eq!(kinds(&mut watch, &asked), [Kind::Answer]);
        for _ in 0..3 {
            assert_eq!(watch.update(&[session("a", 2, json!({}))]), []);
        }
    }

    #[test]
    fn a_sub_agent_that_waits_counts() {
        let mut watch = settled(&[works("a", 1)]);
        let agents =
            json!([{ "status": "done" }, { "status": "waiting", "waitingFor": "Which one?" }]);
        let notices = watch.update(&[session(
            "a",
            2,
            json!({ "status": "waiting", "agents": agents }),
        )]);
        assert_eq!(
            (notices[0].kind, &*notices[0].detail),
            (Kind::Answer, "Which one?")
        );
    }

    #[test]
    fn opencode_works_while_it_is_active() {
        let oc =
            |at, status: &str| session("o", at, json!({ "status": status, "source": "opencode" }));
        let mut watch = settled(&[oc(1, "active")]);
        // A failed query lists no opencode sessions.
        for _ in 0..3 {
            assert_eq!(watch.update(&[]), []);
        }
        assert_eq!(watch.update(&[oc(2, "idle")]), []);
        assert_eq!(kinds(&mut watch, &[oc(2, "idle")]), [Kind::Finished]);
    }

    #[test]
    fn the_end_of_a_shell_or_an_unused_program_is_silent() {
        for source in ["shell", "opencode"] {
            let row = |status: &str| {
                let terminal = json!({ "id": "t", "tool": source, "exited": null, "only": true });
                session(
                    "terminal-t",
                    1,
                    json!({ "status": status, "source": source, "terminal": terminal }),
                )
            };
            let mut watch = settled(&[row("active")]);
            for _ in 0..3 {
                assert_eq!(watch.update(&[row("idle")]), []);
            }
        }
    }

    #[test]
    fn opencode_in_a_terminal_of_the_server_still_finishes() {
        let row = |status: &str| {
            let terminal = json!({ "id": "t", "tool": "opencode", "exited": null, "only": false });
            session(
                "o",
                1,
                json!({ "status": status, "source": "opencode", "terminal": terminal }),
            )
        };
        let mut watch = settled(&[row("active")]);
        assert_eq!(watch.update(&[row("idle")]), []);
        assert_eq!(kinds(&mut watch, &[row("idle")]), [Kind::Finished]);
    }

    /// What the list shows, as "id kind".
    fn active(watch: &Watch, sessions: &[Session]) -> Vec<String> {
        let rows = watch.active(sessions);
        rows.iter()
            .map(|r| format!("{} {:?}", r.id, r.kind))
            .collect()
    }

    #[test]
    fn a_notice_names_the_program_and_the_folder() {
        let more = json!({ "source": "opencode", "cwd": "F:\\Work\\shop api\\", "project": "x" });
        let row = session("a", 1, more).notice(Kind::Finished, "");
        assert_eq!((row.source, &*row.folder), ("opencode", "shop api"));
        let row = session("a", 1, json!({ "source": "codex" })).notice(Kind::Finished, "");
        assert_eq!(row.source, "Codex");
        let row =
            session("a", 1, json!({ "source": "shell", "project": "x" })).notice(Kind::Idle, "");
        assert_eq!((row.source, &*row.folder), ("Shell", "x"));
    }

    #[test]
    fn only_a_session_in_a_terminal_of_the_server_can_be_stopped_or_closed() {
        let row = |tool: &str, exited: Value, more: Value| {
            let terminal = json!({ "id": "t1", "tool": tool, "exited": exited, "dash": true });
            let mut s = session("a", 1, more);
            s.terminal = serde_json::from_value(terminal).unwrap();
            let row = s.notice(Kind::Working, "");
            (row.stop, row.close.map(|c| (c.terminal, c.dash)))
        };
        let busy = || json!({ "status": "active", "mainWorking": true });
        let closes = Some(("t1".to_string(), true));
        assert_eq!(row("claude", json!(null), busy()), (true, closes.clone()));
        assert_eq!(row("codex", json!(null), busy()), (true, closes.clone()));
        assert_eq!(
            row("claude", json!(null), json!({})),
            (false, closes.clone())
        );
        let asks = json!({ "mainWorking": true, "waiting": true });
        assert_eq!(row("claude", json!(null), asks), (false, closes));
        assert_eq!(row("claude", json!(0), busy()), (false, None));
        assert_eq!(row("shell", json!(null), json!({})), (false, None));
        let outside = works("a", 1).notice(Kind::Working, "");
        assert_eq!((outside.stop, outside.close), (false, None));
    }

    #[test]
    fn a_row_has_the_prompts_of_a_program_that_still_runs() {
        let asks = |exited: Value| {
            let terminal =
                json!({ "id": "t1", "tool": "claude", "exited": exited, "asks": [{ "id": "p" }] });
            let mut s = waits("a", 1, "Waiting for permission");
            s.terminal = serde_json::from_value(terminal).unwrap();
            s.notice(Kind::Permission, "").asks
        };
        assert_eq!(asks(json!(null)), [json!({ "id": "p" })]);
        assert_eq!(asks(json!(1)), Vec::<Value>::new());
    }

    #[test]
    fn a_row_names_the_sub_agents_that_work_or_wait() {
        let agents = json!([
            { "id": "1", "description": "Read the API", "status": "running" },
            { "id": "2", "description": "Old", "status": "done" },
            { "id": "3", "description": " ", "status": "waiting", "waitingFor": "Waiting for permission" },
            { "id": "4", "description": "Long command", "status": "unknown" },
        ]);
        let names = |status: &str| {
            let s = session("a", 1, json!({ "status": status, "agents": agents }));
            let subs = s.notice(Kind::Working, "").agents;
            let name = |a: Sub| format!("{} {} {:?}", a.id, a.name, a.kind);
            subs.into_iter().map(name).collect::<Vec<_>>()
        };
        let both = [
            "1 Read the API Working",
            "3 Sub-agent with no description Permission",
        ];
        assert_eq!(names("idle"), both);
        assert_eq!(names("active")[2..], ["4 Long command Working"]);
    }

    #[test]
    fn the_active_list_puts_what_needs_the_user_first() {
        let runs = json!({ "terminal": { "exited": null } });
        let ended = json!({ "terminal": { "exited": 0 } });
        let mut watch = settled(&[works("done", 1), works("busy", 1)]);
        let now = [
            session("old", 1, json!({})),
            session("ended", 1, ended),
            session("open", 3, runs),
            works("busy", 4),
            rests("done", 5),
            waits("tea", 6, "Tea?"),
            waits("may", 7, "Waiting for permission"),
        ];
        watch.update(&now);
        // One quiet list is not the end yet.
        let first = [
            "may Permission",
            "tea Answer",
            "done Working",
            "busy Working",
            "open Idle",
        ];
        assert_eq!(active(&watch, &now), first);
        watch.update(&now);
        let then = [
            "may Permission",
            "tea Answer",
            "done Finished",
            "busy Working",
            "open Idle",
        ];
        assert_eq!(active(&watch, &now), then);
        watch.seen("done");
        assert_eq!(
            active(&watch, &now),
            ["may Permission", "tea Answer", "busy Working", "open Idle"]
        );
    }

    #[test]
    fn a_finished_session_leaves_the_list_when_it_works_again_or_is_closed() {
        let mut watch = settled(&[works("a", 1)]);
        let rest = [rests("a", 2)];
        watch.update(&rest);
        watch.update(&rest);
        assert_eq!(active(&watch, &rest), ["a Finished"]);
        let busy = [works("a", 3)];
        watch.update(&busy);
        assert_eq!(active(&watch, &busy), ["a Working"]);
        let closed = [session(
            "a",
            4,
            json!({ "terminal": { "closed": true, "exited": 0 } }),
        )];
        watch.update(&closed);
        assert!(active(&watch, &closed).is_empty());
    }
}

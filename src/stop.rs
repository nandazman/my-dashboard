//! Stops the main chat or one sub-agent of a session that runs here.
//!
//! opencode has an address for that. Claude Code has none, only keys: Esc for the main chat, and x for the
//! sub-agent that is selected in the list below its prompt. So the screen is read before every key, and a
//! key that stops something is only sent when the screen names what it would stop.

use std::time::Duration;

use regex::Regex;
use tokio::time::sleep;

use crate::{
    runs::{Agent, Session},
    terminals::{Terminal, Tool},
};

const LOOK: Duration = Duration::from_millis(30);
/// How long a key may take to show.
const KEY_TIME: Duration = Duration::from_millis(700);
const STOP_TIME: Duration = Duration::from_secs(4);
const DOWN: &[u8] = b"\x1b[B";
const ESC: &[u8] = b"\x1b";

const NO_PROMPT: &str = "Nothing sent: Claude shows a question or another view. Use the terminal.";
const IN_AGENT: &str =
    "Nothing sent: a sub-agent is open in the terminal. Go back to the main chat there first.";

/// The lower end of Claude Code's screen, when it shows its prompt and no question.
#[derive(Debug, PartialEq)]
struct Foot {
    /// What the keys do now.
    hint: String,
    /// The spinner of the main chat shows, or the hint offers to interrupt it.
    working: bool,
    /// The main chat is shown, not one sub-agent.
    main: bool,
    /// The sub-agents in the list. It scrolls, so not all of them.
    rows: Vec<String>,
    /// The selected line: 0 is the main chat, then the rows.
    selected: Option<usize>,
}

fn foot(screen: &[String]) -> Option<Foot> {
    let line = |l: &String| l.chars().count() >= 10 && l.chars().all(|c| c == '─');
    let bottom = screen.iter().rposition(line)?;
    let top = screen[..bottom]
        .iter()
        .rposition(|l| l.starts_with("───"))?;
    if !screen[top + 1].starts_with('❯') {
        return None;
    }
    let below = &screen[bottom + 1..];
    let list = Regex::new(r"^[❯ ] [●◯○] ").unwrap();
    let at = below.iter().position(|l| list.is_match(l));
    let (hints, listed) = below.split_at(at.unwrap_or(below.len()));
    let listed: Vec<&String> = listed.iter().take_while(|l| list.is_match(l)).collect();
    if let Some(first) = listed.first()
        && first.chars().skip(4).take(4).collect::<String>() != "main"
    {
        return None;
    }
    let hint = hints.join("\n");
    let spinner = Regex::new(r"^\S \S.*… \((\d+[smhd] ?)+").unwrap();
    let above = &screen[top.saturating_sub(6)..top];
    Some(Foot {
        working: hint.contains("esc to interrupt") || above.iter().any(|l| spinner.is_match(l)),
        main: listed.first().is_none_or(|l| l.chars().nth(2) == Some('●')),
        selected: listed.iter().position(|l| l.starts_with('❯')),
        rows: listed.iter().skip(1).map(|l| l.to_string()).collect(),
        hint,
    })
}

impl Foot {
    fn row(&self) -> Option<&str> {
        self.rows
            .get(self.selected?.checked_sub(1)?)
            .map(String::as_str)
    }

    /// The selection, without the running time, which changes by itself.
    fn place(&self) -> Option<(usize, String)> {
        let row = self.row().map_or("", |r| before_time(r).unwrap_or(r));
        Some((self.selected?, row.into()))
    }
}

/// "  ◯ general-purpose  Fix it    21s · ↓ 1.2k tokens" without the time and what follows.
fn before_time(row: &str) -> Option<&str> {
    let time = Regex::new(r"\s(\w+ · )?(\d+[smhd] )+· ").unwrap();
    Some(row[..time.find_iter(row).last()?.start()].trim_end())
}

fn plain(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Whether a row of the list can be the sub-agent with this description. A long one is cut with "…".
fn shows(row: &str, description: &str) -> bool {
    let Some(row) = before_time(row) else {
        return false;
    };
    let name: String = row.chars().skip(4).collect();
    let Some((_, shown)) = name.split_once("  ") else {
        return false;
    };
    let (shown, description) = (plain(shown), plain(description));
    match shown.strip_suffix('…') {
        Some(start) => start.chars().count() >= 8 && description.starts_with(start.trim_end()),
        None => !shown.is_empty() && shown == description,
    }
}

/// The screen once it is as `wanted`, or else as it is after `time`.
async fn look(t: &Terminal, time: Duration, wanted: impl Fn(&Foot) -> bool) -> Option<Foot> {
    let mut left = time;
    loop {
        let now = foot(&t.screen());
        if now.as_ref().is_some_and(&wanted) || left.is_zero() {
            return now;
        }
        sleep(LOOK).await;
        left = left.saturating_sub(LOOK);
    }
}

/// Gives the keys back to the prompt. Esc does that only while a line of the list is selected.
async fn leave_list(t: &Terminal) {
    if foot(&t.screen()).is_some_and(|f| f.selected.is_some()) {
        t.press(ESC).await;
        look(t, KEY_TIME, |f| f.selected.is_none()).await;
    }
}

async fn claude_agent(t: &Terminal, wanted: &str, running: &[String]) -> Result<(), String> {
    let missing = || {
        Err("Nothing sent: this sub-agent is not in Claude's list below the prompt.".to_string())
    };
    if running.iter().filter(|d| plain(d) == plain(wanted)).count() != 1 {
        return Err(
            "Nothing sent: more than one running sub-agent has this name. Use the terminal.".into(),
        );
    }
    leave_list(t).await;
    let start = look(t, KEY_TIME, |_| true).await.ok_or(NO_PROMPT)?;
    if !start.main {
        return Err(IN_AGENT.into());
    }
    if start.rows.is_empty() {
        return missing();
    }
    let mut at = start.place();
    // The first presses can move through lines of a draft in the prompt.
    let mut tries = 0;
    let found = loop {
        t.press(DOWN).await;
        let now = look(t, KEY_TIME, |f| f.place() != at)
            .await
            .ok_or(NO_PROMPT)?;
        tries += 1;
        if now.place() == at && (at.is_some() || tries > 8) || tries > 200 {
            return missing();
        }
        at = now.place();
        if let Some(row) = now.row()
            && shows(row, wanted)
        {
            // Cut names can fit more than one.
            if running.iter().filter(|d| shows(row, d)).count() != 1
                || now.rows.iter().filter(|r| shows(r, wanted)).count() != 1
            {
                return Err("Nothing sent: the list does not show which sub-agent this is.".into());
            }
            break at.clone();
        }
    };
    // The same again a moment later: nothing is moving. When a selected sub-agent ends by itself, Claude Code
    // selects the main chat, where x is only a letter.
    sleep(LOOK * 2).await;
    let now = foot(&t.screen()).ok_or(NO_PROMPT)?;
    if now.place() != found || !now.hint.contains("x to stop") {
        return Err(
            "Nothing sent: this sub-agent has just ended, or the list moved. Try again.".into(),
        );
    }
    t.press(b"x").await;
    let stopped = |f: &Foot| f.place() != found || f.hint.contains("x to clear");
    match look(t, STOP_TIME, stopped).await {
        Some(f) if stopped(&f) => Ok(()),
        _ => Err("x was sent, but Claude does not show that the sub-agent stopped.".into()),
    }
}

async fn claude_main(t: &Terminal) -> Result<(), String> {
    leave_list(t).await;
    let now = look(t, KEY_TIME, |f| f.working).await.ok_or(NO_PROMPT)?;
    if !now.main {
        return Err(IN_AGENT.into());
    }
    if !now.working {
        return Err("Nothing sent: the main chat is not working now.".into());
    }
    t.press(ESC).await;
    match look(t, STOP_TIME, |f| !f.working).await {
        Some(f) if f.working => {
            Err("Esc was sent, but Claude still seems to work. Look at the terminal.".into())
        }
        _ => Ok(()),
    }
}

/// Stops `agent`, or else the main chat. Err says why not, for the user.
pub async fn stop(t: &Terminal, s: &Session, agent: Option<&Agent>) -> Result<String, String> {
    if t.tool == Tool::Codex {
        if agent.is_some() {
            return Err("Select that sub-agent in the Codex terminal to stop it.".into());
        }
        return t
            .alone(false, async {
                let screen = t.screen();
                if !t.codex_ready()
                    || !screen
                        .iter()
                        .rev()
                        .take(10)
                        .any(|line| line.contains("esc to interrupt"))
                {
                    return Err("Nothing sent. Codex is not showing its interrupt shortcut.".into());
                }
                t.press(ESC).await;
                Ok("Interrupt sent to Codex.".into())
            })
            .await
            .unwrap_or_else(|| Err("Codex took too long.".into()));
    }
    let done = match agent {
        Some(agent) => format!("Stopped “{}”.", agent.description),
        None => "Stopped the main chat.".into(),
    };
    if t.tool == Tool::Opencode {
        // For the main chat, this ends its sub-agents too.
        return match t.abort(agent.map_or(&s.id, |a| &a.id)).await {
            Ok(true) => Ok(done),
            Ok(false) => Err("opencode was asked to stop, and has not finished that yet.".into()),
            Err(e) => Err(format!("opencode did not stop it: {e}")),
        };
    }
    let Some(agent) = agent else {
        let result = t.alone(false, claude_main(t)).await;
        return result
            .unwrap_or(Err("Claude took too long.".into()))
            .map(|()| done);
    };
    let running = s.agents.iter().filter(|a| a.runs());
    let running: Vec<String> = running.map(|a| a.description.clone()).collect();
    let work = async {
        let result = claude_agent(t, &agent.description, &running).await;
        leave_list(t).await;
        result
    };
    let narrow = "Nothing stopped: the terminal is too narrow to tell the sub-agents apart, or Claude took too long.";
    t.alone(true, work)
        .await
        .unwrap_or(Err(narrow.into()))
        .map(|()| done)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINE: &str = "────────────────────────────────────────";

    fn screen(below: &str) -> Vec<String> {
        let text = format!(
            "● STARTED\n\n✶ Kneading… (1m 4s · ↓ 34 tokens)\n  ⎿  Tip\n{LINE}\n❯ draft\n{LINE}\n{below}"
        );
        text.lines().map(Into::into).collect()
    }

    const LIST: &str = "  enter to view · x to stop

  ● main                                       ↑ 8 more
  ◯ general-purpose  Fix it                21s · ↓ 1.2k tokens
❯ ◯ Explore          Fix it all        1m 21s · ↓ 1.2k tokens
  ◯ general-purpose  Job number 7 with a… 10s · ↓ 1.2k tokens
  ↓ 11 more";

    #[test]
    fn reads_the_list_below_the_prompt() {
        let foot = foot(&screen(LIST)).unwrap();
        assert!(foot.main && foot.working && foot.hint.contains("x to stop"));
        assert_eq!((foot.rows.len(), foot.selected), (3, Some(2)));
        assert_eq!(foot.place().unwrap().1, "❯ ◯ Explore          Fix it all");
        let shown = |d: &str| foot.rows.iter().filter(|r| shows(r, d)).count();
        assert_eq!(shown("Fix it"), 1);
        assert_eq!(shown("Fix  it\nall"), 1);
        assert_eq!(shown("Job number 7 with a long name"), 1);
        assert_eq!(shown("Job number 71"), 0);
        assert_eq!(shown("Fix"), 0);
    }

    /// Rows that do not name the sub-agent, or that are not a running one's.
    #[test]
    fn does_not_take_other_rows_for_the_sub_agent() {
        for row in [
            "❯ ◯ general-purpose   31s · ↓ 1.2k tokens",
            "❯ ◯ outer (+1)   waiting on 1 subagent · Fix it · since 7:01 PM",
            "❯ ● main",
            "❯ ◯ general-purpose  Fix…  5s · ↓ 1.2k tokens",
        ] {
            assert!(!shows(row, "Fix it"), "{row}");
        }
    }

    #[test]
    fn sees_no_prompt_behind_a_question() {
        let mut asks = screen(LIST);
        asks.extend([LINE, "  Do you want to proceed?", "  ❯ 1. Yes", "    2. No"].map(Into::into));
        assert_eq!(foot(&asks), None);
        assert_eq!(foot(&[]), None);
        assert_eq!(foot(&[LINE.to_string()]), None);
        let idle = "● OK\n\n✻ Waiting for 2 background agents to finish\n".to_string()
            + &format!("{LINE}\n❯\n{LINE}\n  ? for shortcuts");
        let idle: Vec<String> = idle.lines().map(Into::into).collect();
        assert!(!foot(&idle).unwrap().working);
    }
}

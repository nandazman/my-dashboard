//! What the logs say about tokens and skills. Claude Code repeats a message's usage on each of its
//! lines, and a forked sub-agent copies its parent's lines, so both are counted by id, once a session.

use std::{
    collections::{HashMap, HashSet},
    sync::LazyLock,
};

use regex::Regex;
use serde::Serialize;
use serde_json::Value;

/// A slash command as typed. Built-in ones, such as /clear, are not followed by a loaded prompt.
static COMMAND: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\s*(?:<command-message>[^<]*</command-message>\s*)?<command-name>/?([^<\s]+)</command-name>")
        .unwrap()
});

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Usage {
    pub input: u64,
    pub output: u64,
    pub cache_write: u64,
    pub cache_read: u64,
}

impl Usage {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    pub fn add(to: &mut Option<Self>, u: Self) {
        let to = to.get_or_insert_default();
        to.input += u.input;
        to.output += u.output;
        to.cache_write += u.cache_write;
        to.cache_read += u.cache_read;
    }
}

/// How much a chat holds now. Usage adds up all its requests; this is only the last one.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Context {
    /// None after a compaction: the log only gives the new size with the next request.
    pub used: Option<u64>,
    pub max: Option<u64>,
    pub model: String,
    /// Why there is no maximum.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<&'static str>,
}

impl Context {
    pub fn new(used: Option<u64>, max: Result<u64, &'static str>, model: &str) -> Self {
        // More than the maximum: then the maximum is not the one in use.
        let max = max.and_then(|max| match used {
            Some(used) if used > max => Err("It holds more than the known maximum of this model."),
            _ => Ok(max),
        });
        Self {
            used,
            max: max.ok(),
            model: model.into(),
            note: max.err(),
        }
    }
}

/// The context window of a Claude model in Claude Code, by the tables of
/// https://platform.claude.com/docs/en/models/overview and https://code.claude.com/docs/en/model-config
/// (read on 2026-12-26). A model that they do not list has none here.
fn window(model: &str, used: Option<u64>) -> Result<u64, &'static str> {
    static ID: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"claude-([a-z]+)-(\d{1,2})(?:-(\d{1,2}))?(?:$|\D)").unwrap());
    const SMALL: u64 = 200_000;
    const LARGE: u64 = 1_000_000;
    let unknown = Err("The maximum of this model is not known here.");
    let Some(id) = ID.captures(model) else {
        return unknown;
    };
    let number = |i| {
        id.get(i)
            .map_or(0, |n| n.as_str().parse::<u32>().unwrap_or(0))
    };
    match (&id[1], number(2), number(3)) {
        ("fable" | "mythos", 5, 0..=2) => Ok(LARGE),
        ("opus", 4, 7 | 8) | ("opus" | "sonnet", 5, 0 | 5 | 6) | ("haiku", 5, 5) => Ok(LARGE),
        // With 1M only as "[1m]", which Claude Code takes off before it logs the model.
        ("opus" | "sonnet", 4, 6) if model.contains("[1m]") || used > Some(SMALL) => Ok(LARGE),
        ("opus" | "sonnet", 4, 6) => Err("200k or 1M: the log does not say which."),
        ("opus", 4, 0 | 1 | 5) | ("sonnet", 4, 0 | 5) | ("haiku", 4, 5) => Ok(SMALL),
        _ => unknown,
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SkillUse {
    pub skill: String,
    /// None for the main chat.
    pub agent: Option<String>,
    pub at: String,
    pub via: &'static str,
}

/// What one log says.
#[derive(Debug, Default)]
pub struct Counts {
    /// By message id.
    usage: Vec<(String, Usage)>,
    /// By tool call or command entry id.
    skills: Vec<(String, SkillUse)>,
    /// The size and the model of the last request. No size after a compaction.
    last: Option<(Option<u64>, String)>,
    /// The largest one, which tells a window of 1M from one of 200k.
    most: Option<u64>,
}

impl Counts {
    pub fn context(&self) -> Option<Context> {
        let (used, model) = self.last.as_ref()?;
        Some(Context::new(*used, window(model, self.most), model))
    }
}

/// Follows one log. Give it every user and assistant entry of that log.
#[derive(Default)]
pub struct Meter {
    counts: Counts,
    usage_at: HashMap<String, usize>,
    /// The slash command that was typed last, until the next entry.
    command: Option<(String, SkillUse)>,
}

/// One entry of a log.
pub struct Line<'a> {
    pub user: bool,
    pub message: &'a Value,
    pub uuid: Option<&'a str>,
    pub time: Option<&'a str>,
    pub meta: bool,
}

impl Meter {
    /// `text` is asked for only where it is needed.
    pub fn read(&mut self, line: Line, text: impl FnOnce() -> String) {
        let blocks = line.message["content"]
            .as_array()
            .map_or(&[][..], Vec::as_slice);
        let at = line.time.unwrap_or("");
        let entry = line.uuid.or(line.time).unwrap_or("");
        if line.user {
            for b in blocks {
                if b["type"] == "tool_result" && crate::js::truthy(&b["is_error"]) {
                    let id = b["tool_use_id"].as_str().unwrap_or("");
                    self.counts.skills.retain(|(known, _)| known != id);
                }
            }
            let text = text();
            // The prompt that a slash command loads follows it as a "meta" entry.
            if let Some((id, used)) = self.command.take()
                && line.meta
                && !text.starts_with("<local-command")
            {
                self.skill(id, used);
            }
            if !line.meta
                && let Some(found) = COMMAND.captures(&text)
            {
                let used = SkillUse {
                    skill: found[1].into(),
                    agent: None,
                    at: at.into(),
                    via: "command",
                };
                self.command = Some((entry.into(), used));
            }
            return;
        }
        self.command = None;
        for b in blocks {
            if b["type"] == "tool_use"
                && b["name"] == "Skill"
                && let Some(skill) = b["input"]["skill"].as_str()
                && !skill.is_empty()
            {
                let used = SkillUse {
                    skill: skill.into(),
                    agent: None,
                    at: at.into(),
                    via: "tool",
                };
                self.skill(b["id"].as_str().unwrap_or("").into(), used);
            }
        }
        let u = &line.message["usage"];
        let count = |key: &str| u[key].as_u64().unwrap_or(0);
        let counts = Usage {
            input: count("input_tokens"),
            output: count("output_tokens"),
            cache_write: count("cache_creation_input_tokens"),
            cache_read: count("cache_read_input_tokens"),
        };
        // Claude Code's own notices have all zeros, which is no data.
        if counts.is_empty() {
            return;
        }
        let used = counts.input + counts.cache_write + counts.cache_read;
        if used > 0 {
            let model = line.message["model"].as_str().unwrap_or("");
            // Another model can have another window.
            if self
                .counts
                .last
                .as_ref()
                .is_some_and(|(_, last)| last != model)
            {
                self.counts.most = None;
            }
            self.counts.last = Some((Some(used), model.into()));
            self.counts.most = self.counts.most.max(Some(used));
        }
        let id = line.message["id"].as_str().unwrap_or(entry);
        match self.usage_at.get(id) {
            Some(place) => self.counts.usage[*place].1 = counts,
            None => {
                self.usage_at.insert(id.into(), self.counts.usage.len());
                self.counts.usage.push((id.into(), counts));
            }
        }
    }

    /// The chat was replaced by a summary.
    pub fn compacted(&mut self) {
        if let Some((used, _)) = &mut self.counts.last {
            *used = None;
        }
    }

    fn skill(&mut self, id: String, used: SkillUse) {
        match self
            .counts
            .skills
            .iter_mut()
            .find(|(known, _)| *known == id)
        {
            Some((_, old)) => *old = used,
            None => self.counts.skills.push((id, used)),
        }
    }

    pub fn done(self) -> Counts {
        self.counts
    }
}

/// Adds up the logs of one session, given in order: an id counts for the first log that has it.
#[derive(Default)]
pub struct Tally {
    messages: HashSet<String>,
    calls: HashSet<String>,
}

impl Tally {
    /// The tokens of a log, and its skills, which are added to `skills`.
    pub fn add(
        &mut self,
        log: &Counts,
        agent: Option<&str>,
        skills: &mut Vec<SkillUse>,
    ) -> Option<Usage> {
        let mut usage = None;
        for (id, u) in &log.usage {
            if self.messages.insert(id.clone()) {
                Usage::add(&mut usage, *u);
            }
        }
        for (id, used) in &log.skills {
            if self.calls.insert(id.clone()) {
                skills.push(SkillUse {
                    agent: agent.map(Into::into),
                    ..used.clone()
                });
            }
        }
        usage
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_the_windows_of_the_listed_models_only() {
        for (model, used, max) in [
            ("claude-opus-5-6", 5, Some(1_000_000)),
            ("claude-sonnet-5", 5, Some(1_000_000)),
            ("us.anthropic.claude-fable-5-2", 5, Some(1_000_000)),
            ("claude-haiku-5-5", 5, Some(1_000_000)),
            ("claude-opus-4-7", 5, Some(1_000_000)),
            ("claude-haiku-4-5-20251001", 5, Some(200_000)),
            ("claude-opus-4-20250514", 5, Some(200_000)),
            ("claude-sonnet-4-5@20250929", 5, Some(200_000)),
            ("claude-sonnet-4-6", 5, None),
            ("claude-sonnet-4-6", 200_001, Some(1_000_000)),
            ("claude-opus-4-6[1m]", 5, Some(1_000_000)),
            ("claude-haiku-4-5", 200_001, None),
            ("claude-opus-9", 5, None),
            ("m1", 5, None),
            ("", 5, None),
        ] {
            let context = Context::new(Some(used), window(model, Some(used)), model);
            assert_eq!(context.max, max, "{model} {used}");
            assert_eq!(context.note.is_none(), max.is_some(), "{model}");
        }
    }
}

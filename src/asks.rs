//! The prompts of the programs in the terminals, so that the app can answer them: questions and permissions.
//! Claude Code tells of a prompt through a hook that this server gives it. The server holds its reply to
//! the hook until there is an answer; meanwhile the prompt in the terminal works as always, and the first
//! answer counts. opencode tells in its events, see opencode_events.rs.
//! An answer names choices by number, or is a text of the user's own. What is sent is made here,
//! from what the program asked.

use std::{
    collections::{BTreeSet, HashSet},
    sync::{Mutex, MutexGuard},
};

use serde_json::{Value, json};
use tokio::sync::oneshot;

use crate::runs::Live;

/// Where the hook posts, and the header with the secret that tells the terminal. It only lets a program tell
/// what it asks: answers need the login and the token of the page.
pub const HOOK_PATH: &str = "/hook/permission";
pub const SECRET_HEADER: &str = "x-ask-secret";
pub const SECRET_ENV: &str = "AGENT_DASHBOARD_ASK";
/// Seconds. After it, only the terminal can answer.
const HOOK_TIME: u32 = 24 * 60 * 60;
/// A prompt with more than this is left to the terminal, as the app shows all of it.
pub const MAX_INPUT: usize = 256 * 1024;
/// The most that a typed answer or message may hold, in UTF-16 units, as the prompt of a new session.
pub const MAX_TEXT: usize = 12_000;

/// Whether these arguments of claude start a session that shows prompts. The user's own --settings stay as they are.
pub fn hooked(args: &[String]) -> bool {
    // A single word can be a command, such as "update".
    let command = args
        .first()
        .is_some_and(|a| !a.starts_with('-') && !a.contains(char::is_whitespace));
    let other = |a: &String| {
        let name = a.split_once('=').map_or(a.as_str(), |(name, _)| name);
        let short = a.strip_prefix('-').unwrap_or("");
        matches!(name, "--settings" | "--print" | "--bg" | "--background")
            || (short.contains('p') && short.chars().all(|c| "cp".contains(c)))
    };
    !command && !args.iter().take_while(|a| *a != "--").any(other)
}

/// The value of --settings for claude. The secret is not in it, because other programs can read a command line.
pub fn settings(origin: &str) -> String {
    let hook = json!({
        "type": "http",
        "url": format!("{origin}{HOOK_PATH}"),
        "timeout": HOOK_TIME,
        "headers": { SECRET_HEADER: format!("${SECRET_ENV}") },
        "allowedEnvVars": [SECRET_ENV],
    });
    json!({ "hooks": { "PermissionRequest": [{ "hooks": [hook] }] } }).to_string()
}

#[derive(Debug, PartialEq)]
pub enum Refused {
    /// Answered elsewhere, or never asked. Nothing was sent.
    Gone,
    /// These choices do not fit the prompt, which still waits.
    Choice,
}

#[derive(Debug, PartialEq)]
pub enum Answer {
    Once,
    Deny,
    /// The labels that were chosen, or the text that was typed, for each question.
    Picked(Vec<Vec<String>>),
}

struct Question {
    text: String,
    many: bool,
    labels: Vec<String>,
}

/// What a program asks.
pub struct Prompt {
    shown: Value,
    /// Empty for a permission.
    questions: Vec<Question>,
}

impl Prompt {
    pub fn permission(tool: &str, detail: &str, input: &Value) -> Self {
        // The order of the options is that of the numbers in `answer`.
        let options = ["Allow once", "Deny"];
        let shown = json!({ "kind": "permission", "tool": tool, "detail": detail, "input": input, "options": options });
        Self {
            shown,
            questions: Vec::new(),
        }
    }

    /// None if choices cannot answer it. `many` is the name of the field for a question with several answers.
    pub fn questions(asked: &Value, many: &str) -> Option<Self> {
        let mut questions = Vec::new();
        let mut shown = Vec::new();
        for q in asked.as_array()? {
            let text = q["question"].as_str()?;
            let several = q[many].as_bool().unwrap_or(false);
            let mut labels = Vec::new();
            let mut options = Vec::new();
            for option in q["options"].as_array()? {
                let label = option["label"].as_str()?;
                let mut one = json!({ "label": label, "description": option["description"].as_str().unwrap_or("") });
                if let Some(preview) = option["preview"].as_str() {
                    one["preview"] = preview.into();
                }
                labels.push(label.to_string());
                options.push(one);
            }
            if labels.is_empty() {
                return None;
            }
            shown.push(json!({ "question": text, "header": q["header"].as_str().unwrap_or(""), "multiSelect": several, "options": options }));
            questions.push(Question {
                text: text.into(),
                many: several,
                labels,
            });
        }
        // Claude Code tells the answers apart by the text of the question.
        let texts: HashSet<&str> = questions.iter().map(|q| q.text.as_str()).collect();
        if texts.is_empty() || texts.len() < questions.len() {
            return None;
        }
        let shown = json!({ "kind": "question", "questions": shown });
        Some(Self { shown, questions })
    }

    /// As the app gets it.
    pub fn show(&self, id: &str) -> Value {
        let mut shown = self.shown.clone();
        shown["id"] = id.into();
        shown
    }

    /// `choice` is 0 (once) or 1 (deny) for a permission, else for each question either a list of
    /// option numbers or a non-empty text of the user's own.
    pub fn answer(&self, choice: &Value) -> Option<Answer> {
        if self.questions.is_empty() {
            return match choice.as_u64()? {
                0 => Some(Answer::Once),
                1 => Some(Answer::Deny),
                _ => None,
            };
        }
        let lists = choice.as_array()?;
        if lists.len() != self.questions.len() {
            return None;
        }
        let picked = self.questions.iter().zip(lists).map(|(q, list)| {
            if let Some(text) = list.as_str() {
                let text = text.trim();
                if text.is_empty() || text.encode_utf16().count() > MAX_TEXT {
                    return None;
                }
                return Some(vec![text.to_string()]);
            }
            let list = list.as_array()?;
            let numbers: Option<BTreeSet<u64>> = list.iter().map(Value::as_u64).collect();
            let numbers = numbers.filter(|n| n.len() == list.len())?;
            if numbers.is_empty() || (numbers.len() > 1 && !q.many) {
                return None;
            }
            let label = |n: u64| q.labels.get(usize::try_from(n).ok()?).cloned();
            numbers.into_iter().map(label).collect()
        });
        Some(Answer::Picked(picked.collect::<Option<_>>()?))
    }
}

/// What the hook of Claude Code tells. None if it is not to be held.
fn claude(input: &Value) -> Option<Prompt> {
    // Claude Code shows the prompt of a sub-agent in the terminal only after the hooks have answered.
    // And in this mode it shows no prompts, but asks the hooks before it refuses.
    if !input["agent_id"].is_null() || input["permission_mode"] == "dontAsk" {
        return None;
    }
    let (tool, given) = (input["tool_name"].as_str()?, &input["tool_input"]);
    match tool {
        "AskUserQuestion" => Prompt::questions(&given["questions"], "multiSelect"),
        // Its prompt also asks how to go on, which "once" does not say.
        "ExitPlanMode" => None,
        _ => {
            let names = ["command", "file_path", "notebook_path", "url"];
            let main = names.iter().find_map(|name| given[*name].as_str());
            let detail = main.map_or_else(|| format!("{given:#}"), Into::into);
            Some(Prompt::permission(tool, &detail, given))
        }
    }
}

/// The reply to the hook. Never with a rule that lasts.
fn decision(input: &Value, prompt: &Prompt, answer: Answer) -> Value {
    let decision = match answer {
        Answer::Once => json!({ "behavior": "allow" }),
        Answer::Deny => json!({ "behavior": "deny", "message": "The user denied this." }),
        Answer::Picked(picked) => {
            let mut given = input["tool_input"].clone();
            let answers = prompt.questions.iter().zip(picked);
            given["answers"] = answers
                .map(|(q, labels)| (q.text.clone(), Value::from(labels.join(", "))))
                .collect();
            json!({ "behavior": "allow", "updatedInput": given })
        }
    };
    json!({ "hookSpecificOutput": { "hookEventName": "PermissionRequest", "decision": decision } })
}

struct Held {
    id: String,
    input: Value,
    prompt: Prompt,
    reply: oneshot::Sender<Value>,
}

impl Held {
    /// Claude Code does not close the hook's request when "Yes" is chosen in the terminal, but its status changes.
    fn open(&self, live: &Live) -> bool {
        let session = self.input["session_id"].as_str().unwrap_or("");
        live.get(session).is_none_or(|o| o.status == "waiting")
    }
}

/// The prompts of one claude that wait for an answer.
#[derive(Default)]
pub struct Asks(Mutex<Vec<Held>>);

impl Asks {
    fn lock(&self) -> MutexGuard<'_, Vec<Held>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// None if the terminal alone is to answer.
    pub fn hold(&self, input: Value) -> Option<Waiting<'_>> {
        let prompt = claude(&input)?;
        let id = crate::new_token().ok()?;
        let (reply, answer) = oneshot::channel();
        self.lock().push(Held {
            id: id.clone(),
            input,
            prompt,
            reply,
        });
        Some(Waiting {
            asks: self,
            id,
            answer,
        })
    }

    pub fn show(&self, live: &Live) -> Vec<Value> {
        let held = self.lock();
        let open = held.iter().filter(|h| h.open(live));
        open.map(|h| h.prompt.show(&h.id)).collect()
    }

    /// Leaves all prompts to the terminal.
    pub fn release(&self) {
        self.lock().clear();
    }

    /// Lets go of what was answered in the terminal. `live` must be new.
    pub fn settle(&self, live: &Live) {
        self.lock().retain(|h| h.open(live));
    }

    /// Whether a prompt still waits here, so that a message must not be typed over it.
    pub fn waiting(&self) -> bool {
        !self.lock().is_empty()
    }

    /// Works once for each prompt.
    pub fn answer(&self, id: &str, choice: &Value) -> Result<(), Refused> {
        let mut held = self.lock();
        let at = held.iter().position(|h| h.id == id).ok_or(Refused::Gone)?;
        let answer = held[at].prompt.answer(choice).ok_or(Refused::Choice)?;
        let held = held.swap_remove(at);
        let reply = decision(&held.input, &held.prompt, answer);
        held.reply.send(reply).map_err(|_| Refused::Gone)
    }
}

/// A prompt that is held. It is gone when this is dropped, as when Claude Code closes the request.
pub struct Waiting<'a> {
    asks: &'a Asks,
    id: String,
    answer: oneshot::Receiver<Value>,
}

impl Waiting<'_> {
    /// None if the terminal is to answer.
    pub async fn answer(mut self) -> Option<Value> {
        (&mut self.answer).await.ok()
    }
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        self.asks.lock().retain(|h| h.id != self.id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runs::Open;

    fn asked() -> Value {
        json!({ "session_id": "s", "tool_name": "AskUserQuestion", "tool_input": { "questions": [
            { "question": "Colour?", "header": "C", "multiSelect": false, "options": [{ "label": "Red", "description": "warm" }, { "label": "Blue, dark", "description": "" }] },
            { "question": "Pets?", "header": "P", "multiSelect": true, "options": [{ "label": "Cat", "description": "" }, { "label": "Dog", "description": "", "preview": "woof" }, { "label": "Fish", "description": "" }] },
        ] } })
    }

    fn shell() -> Value {
        json!({ "session_id": "s", "tool_name": "Bash", "tool_input": { "command": "rm x", "dangerouslyDisableSandbox": true }, "permission_suggestions": [{ "type": "setMode" }] })
    }

    #[test]
    fn hooks_only_a_session_that_shows_prompts_and_has_no_settings_of_its_own() {
        let hooked =
            |args: &[&str]| hooked(&args.iter().map(|a| a.to_string()).collect::<Vec<_>>());
        for args in [
            &[][..],
            &["-c"],
            &["--resume", "id"],
            &["fix the bug"],
            &["--session-id", "id", "--", "-p"],
            &["--permission-mode", "plan"],
        ] {
            assert!(hooked(args), "{args:?}");
        }
        for args in [
            &["update"][..],
            &["-p", "hi"],
            &["-cp"],
            &["--print"],
            &["-c", "--settings", "x.json"],
            &["--settings={}"],
            &["--bg", "hi there"],
        ] {
            assert!(!hooked(args), "{args:?}");
        }
    }

    #[tokio::test]
    async fn answers_questions_from_what_was_asked() {
        let asks = Asks::default();
        let waiting = asks.hold(asked()).unwrap();
        let shown = asks.show(&Live::new());
        let id = shown[0]["id"].as_str().unwrap();
        assert_eq!(
            (shown.len(), &shown[0]["kind"], id.len()),
            (1, &json!("question"), 64)
        );
        let second = &shown[0]["questions"][1];
        assert_eq!(
            (&second["multiSelect"], &second["question"]),
            (&json!(true), &json!("Pets?"))
        );
        assert_eq!(
            second["options"][1],
            json!({ "label": "Dog", "description": "", "preview": "woof" })
        );
        for bad in [
            json!(null),
            json!(0),
            json!("Red"),
            json!([[0]]),
            json!([[0], []]),
            json!([[0, 1], [0]]),
            json!([[2], [0]]),
            json!([[0], [1, 1]]),
            json!([[0], [-1]]),
            json!([["Red"], [0]]),
            json!([[0], [0], [0]]),
        ] {
            assert_eq!(asks.answer(id, &bad), Err(Refused::Choice), "{bad}");
        }
        assert_eq!(asks.answer("other", &json!([[1], [0]])), Err(Refused::Gone));
        assert_eq!(asks.answer(id, &json!([[1], [2, 0]])), Ok(()));
        assert_eq!(asks.answer(id, &json!([[1], [2, 0]])), Err(Refused::Gone));
        let mut input = asked()["tool_input"].clone();
        input["answers"] = json!({ "Colour?": "Blue, dark", "Pets?": "Cat, Fish" });
        assert_eq!(
            waiting.answer().await.unwrap()["hookSpecificOutput"],
            json!({ "hookEventName": "PermissionRequest", "decision": { "behavior": "allow", "updatedInput": input } })
        );
    }

    #[tokio::test]
    async fn answers_a_question_with_text_of_the_users_own() {
        let asks = Asks::default();
        let id = |asks: &Asks| {
            asks.show(&Live::new())[0]["id"]
                .as_str()
                .unwrap()
                .to_string()
        };
        let updated = |answers: Value| {
            let mut input = asked()["tool_input"].clone();
            input["answers"] = answers;
            input
        };
        // Wrong shapes and empty or too-long text leave the prompt waiting.
        let waiting = asks.hold(asked()).unwrap();
        let shown = id(&asks);
        let long = "x".repeat(MAX_TEXT + 1);
        for bad in [
            json!(["", [0]]),
            json!(["   ", [0]]),
            json!([long, [0]]),
            json!([0, [0]]),
            json!([true, [0]]),
            json!([{ "a": 1 }, [0]]),
            json!([[0, 1], [0]]),
            json!(["Green"]),
        ] {
            assert_eq!(asks.answer(&shown, &bad), Err(Refused::Choice), "{bad}");
        }
        assert_eq!(asks.answer(&shown, &json!(["  Green  ", "Hamster"])), Ok(()));
        assert_eq!(
            waiting.answer().await.unwrap()["hookSpecificOutput"]["decision"]["updatedInput"],
            updated(json!({ "Colour?": "Green", "Pets?": "Hamster" }))
        );
        // Numbers for one question, text for the other, in either order.
        let waiting = asks.hold(asked()).unwrap();
        let shown = id(&asks);
        assert_eq!(asks.answer(&shown, &json!([[1], "Hamster"])), Ok(()));
        assert_eq!(
            waiting.answer().await.unwrap()["hookSpecificOutput"]["decision"]["updatedInput"],
            updated(json!({ "Colour?": "Blue, dark", "Pets?": "Hamster" }))
        );
        let waiting = asks.hold(asked()).unwrap();
        let shown = id(&asks);
        assert_eq!(asks.answer(&shown, &json!(["Green", [0, 2]])), Ok(()));
        assert_eq!(
            waiting.answer().await.unwrap()["hookSpecificOutput"]["decision"]["updatedInput"],
            updated(json!({ "Colour?": "Green", "Pets?": "Cat, Fish" }))
        );
    }

    #[tokio::test]
    async fn allows_once_or_denies_and_nothing_that_lasts() {
        let asks = Asks::default();
        for (choice, behavior) in [(0, "allow"), (1, "deny")] {
            let waiting = asks.hold(shell()).unwrap();
            let shown = asks.show(&Live::new()).remove(0);
            assert_eq!(
                (
                    &shown["tool"],
                    &shown["detail"],
                    &shown["input"],
                    &shown["options"]
                ),
                (
                    &json!("Bash"),
                    &json!("rm x"),
                    &shell()["tool_input"],
                    &json!(["Allow once", "Deny"])
                )
            );
            let id = shown["id"].as_str().unwrap();
            for bad in [
                json!(2),
                json!(null),
                json!(true),
                json!("0"),
                json!([0]),
                json!(0.5),
            ] {
                assert_eq!(asks.answer(id, &bad), Err(Refused::Choice), "{bad}");
            }
            assert_eq!(asks.answer(id, &json!(choice)), Ok(()));
            let reply = waiting.answer().await.unwrap();
            assert_eq!(
                reply["hookSpecificOutput"]["decision"]["behavior"],
                behavior
            );
            assert!(!reply.to_string().contains("updated"));
        }
        let other = json!({ "tool_name": "mcp__x__y", "tool_input": { "a": 1 } });
        let _waiting = asks.hold(other).unwrap();
        assert_eq!(asks.show(&Live::new())[0]["detail"], "{\n  \"a\": 1\n}");
    }

    #[test]
    fn leaves_to_the_terminal_what_must_not_be_held() {
        let asks = Asks::default();
        let with = |name: &str, value: Value| {
            let mut input = shell();
            input[name] = value;
            input
        };
        let mut twice = asked();
        twice["tool_input"]["questions"][1]["question"] = "Colour?".into();
        let mut open = asked();
        open["tool_input"]["questions"][0]["options"] = json!([]);
        for input in [
            with("agent_id", json!("a1")),
            with("permission_mode", json!("dontAsk")),
            with("tool_name", json!("ExitPlanMode")),
            twice,
            open,
            json!(null),
        ] {
            assert!(asks.hold(input.clone()).is_none(), "{input}");
        }
        assert!(asks.show(&Live::new()).is_empty());
    }

    #[tokio::test]
    async fn a_prompt_that_is_gone_cannot_be_answered() {
        let asks = Asks::default();
        let id = |asks: &Asks| {
            asks.show(&Live::new())[0]["id"]
                .as_str()
                .unwrap()
                .to_string()
        };
        let status = |status: &str| {
            let open = Open {
                status: status.into(),
                waiting_for: String::new(),
                pids: Vec::new(),
            };
            Live::from([("s".to_string(), open)])
        };
        // Claude Code closed the request.
        let waiting = asks.hold(shell()).unwrap();
        let closed = id(&asks);
        drop(waiting);
        assert_eq!(asks.answer(&closed, &json!(0)), Err(Refused::Gone));
        // Someone typed in the terminal.
        let waiting = asks.hold(shell()).unwrap();
        let typed = id(&asks);
        asks.release();
        assert_eq!(asks.answer(&typed, &json!(0)), Err(Refused::Gone));
        assert_eq!(waiting.answer().await, None);
        // It works again, so it was answered in another way.
        let waiting = asks.hold(shell()).unwrap();
        let settled = id(&asks);
        asks.settle(&status("waiting"));
        assert_eq!(asks.show(&status("waiting")).len(), 1);
        assert!(asks.show(&status("busy")).is_empty());
        asks.settle(&status("busy"));
        assert_eq!(asks.answer(&settled, &json!(0)), Err(Refused::Gone));
        assert_eq!(waiting.answer().await, None);
    }
}

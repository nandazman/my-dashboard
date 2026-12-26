//! opencode can serve its events over HTTP. The ones it runs here are started that way, with a password
//! of their own. The events tell which session the terminal shows, and what it asks: permissions and questions.

use std::{
    collections::{HashMap, HashSet},
    net::TcpListener,
};

use std::sync::Mutex;

use axum::{
    body::Body,
    http::{Method, Request, header},
};
use http_body_util::BodyExt;
use hyper::body::Incoming;
use hyper_util::rt::TokioIo;
use serde_json::{Value, json};
use tokio::net::TcpStream;

use crate::{
    Error,
    asks::{Answer, Prompt, Refused},
};

const MAX_LINE: usize = 8 * 1024 * 1024;
const USER: &str = "opencode";

pub struct Server {
    pub port: u16,
    password: String,
}

impl Server {
    pub fn new() -> Result<Self, Error> {
        // Free now. If another program takes it first, opencode says so in the terminal.
        let port = TcpListener::bind(("127.0.0.1", 0))?.local_addr()?.port();
        let password = crate::new_token()?;
        Ok(Self { port, password })
    }

    pub fn env(&self) -> Vec<(&'static str, String)> {
        vec![
            ("OPENCODE_SERVER_USERNAME", USER.into()),
            ("OPENCODE_SERVER_PASSWORD", self.password.clone()),
        ]
    }
}

/// Whether these arguments start the terminal interface, on a port that the user did not choose.
/// The first one can also be a command, such as "run", or a folder.
pub fn serves(args: &[String]) -> bool {
    let own_port = args
        .iter()
        .any(|a| a == "--port" || a.starts_with("--port="));
    let first = args.first();
    !own_port && first.is_none_or(|a| a.starts_with('-') || a.contains(['/', '\\', '.']))
}

/// An unanswered prompt.
pub struct Asked {
    /// The session that asks, and the one that the user sees, which differ for a sub-agent.
    session: String,
    pub top: String,
    pub permission: bool,
    /// Where the answer goes.
    path: String,
    /// With an id of our own that works once. None if it was used, or if choices cannot answer the prompt.
    prompt: Option<(String, Prompt)>,
}

/// The unanswered prompts, by request.
pub type Asking = HashMap<String, Asked>;

/// What the events told.
#[derive(Default)]
pub struct Heard {
    pub asking: Asking,
    /// The sessions, also those of sub-agents, that work now.
    pub busy: HashSet<String>,
}

impl Heard {
    fn status(&mut self, event: &Value) {
        let of = &event["properties"];
        let Some(session) = of["sessionID"].as_str() else {
            return;
        };
        match event["type"].as_str() {
            Some("session.status") if of["status"]["type"] != "idle" => {
                self.busy.insert(session.into());
            }
            Some("session.status" | "session.idle") => {
                self.busy.remove(session);
            }
            _ => {}
        }
    }

    /// The prompts that can be answered, as the app gets them.
    pub fn asks(&self) -> Vec<Value> {
        let open = self.asking.values().filter_map(|a| a.prompt.as_ref());
        open.map(|(id, prompt)| prompt.show(id)).collect()
    }

    /// Where the answer to a prompt goes, and the answer. Works once.
    pub fn take(&mut self, id: &str, choice: &Value) -> Result<(String, Value), Refused> {
        let mut asked = self.asking.values_mut();
        let asked = asked.find(|a| a.prompt.as_ref().is_some_and(|(own, _)| own == id));
        let asked = asked.ok_or(Refused::Gone)?;
        let (_, prompt) = asked.prompt.as_ref().ok_or(Refused::Gone)?;
        // Never "always".
        let body = match prompt.answer(choice).ok_or(Refused::Choice)? {
            Answer::Once => json!({ "reply": "once" }),
            Answer::Deny => json!({ "reply": "reject" }),
            Answer::Picked(answers) => json!({ "answers": answers }),
        };
        asked.prompt = None;
        Ok((asked.path.clone(), body))
    }
}

/// The answer to one request. The connection ends with its body.
async fn ask(
    server: &Server,
    method: Method,
    path: &str,
    body: Option<Value>,
) -> Result<Incoming, Error> {
    let stream = TcpStream::connect(("127.0.0.1", server.port)).await?;
    let (mut sender, connection) =
        hyper::client::conn::http1::handshake(TokioIo::new(stream)).await?;
    let connection = tokio::spawn(connection);
    let login = base64(format!("{USER}:{}", server.password).as_bytes());
    let request = Request::builder()
        .method(method)
        .uri(path)
        .header(header::HOST, format!("127.0.0.1:{}", server.port))
        .header(header::AUTHORIZATION, format!("Basic {login}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(body.map_or_else(Body::empty, |b| b.to_string().into()))?;
    let response = sender.send_request(request).await?;
    if !response.status().is_success() {
        connection.abort();
        return Err(response.status().to_string().into());
    }
    Ok(response.into_body())
}

/// Ends the running turn of a session. The id must be one that opencode gave.
pub async fn abort(server: &Server, session: &str) -> Result<(), Error> {
    let path = format!("/session/{session}/abort");
    let body = ask(server, Method::POST, &path, None).await?;
    body.collect().await?;
    Ok(())
}

/// Sends what `Heard::take` gave. An error if opencode does not wait for it any more.
pub async fn reply(server: &Server, path: &str, body: Value) -> Result<(), Error> {
    let body = ask(server, Method::POST, path, Some(body)).await?;
    body.collect().await?;
    Ok(())
}

/// Calls `on_session` with the id of the session that is used and keeps `heard` up to date, until
/// the connection ends.
pub async fn follow(
    server: &Server,
    on_session: impl Fn(&str),
    heard: &Mutex<Heard>,
) -> Result<(), Error> {
    let mut body = ask(server, Method::GET, "/event", None).await?;
    let mut line = Vec::new();
    let mut top = Top::default();
    while let Some(frame) = body.frame().await {
        let Ok(data) = frame?.into_data() else {
            continue;
        };
        for part in data.split_inclusive(|b| *b == b'\n') {
            line.extend_from_slice(part);
            if line.len() > MAX_LINE {
                return Err("an event is too long".into());
            }
            if part.ends_with(b"\n") {
                if let Some(json) = line.strip_prefix(b"data:")
                    && let Ok(event) = serde_json::from_slice(json)
                {
                    if let Some(id) = top.used(&event) {
                        on_session(&id);
                    }
                    let mut heard = heard.lock().unwrap_or_else(|e| e.into_inner());
                    top.prompts(&event, &mut heard.asking);
                    heard.status(&event);
                }
                line.clear();
            }
        }
    }
    Ok(())
}

/// Tells the sessions of sub-agents from the ones that the user sees.
#[derive(Default)]
struct Top {
    subs: HashSet<String>,
    parents: HashMap<String, String>,
}

impl Top {
    /// The session that this event shows to be the one in the terminal: created, or written to by the user.
    fn used(&mut self, event: &Value) -> Option<String> {
        let info = &event["properties"]["info"];
        let id = match event["type"].as_str()? {
            "session.created" | "session.updated" if info["parentID"].is_string() => {
                self.subs.insert(info["id"].as_str()?.into());
                let parent = info["parentID"].as_str()?.into();
                self.parents.insert(info["id"].as_str()?.into(), parent);
                return None;
            }
            "session.created" => info["id"].as_str()?,
            "message.updated" if info["role"] == "user" => info["sessionID"].as_str()?,
            _ => return None,
        };
        (!self.subs.contains(id)).then(|| id.into())
    }

    fn prompts(&self, event: &Value, asking: &mut Asking) {
        let of = &event["properties"];
        let session = of["sessionID"].as_str();
        let kind = event["type"].as_str().unwrap_or("");
        match kind {
            "permission.asked" | "permission.v2.asked" | "question.asked" | "question.v2.asked" => {
                if let (Some(request), Some(session)) = (of["id"].as_str(), session) {
                    let mut top = session;
                    // A bounded walk, in case two sessions name each other.
                    for _ in 0..8 {
                        top = self.parents.get(top).map_or(top, String::as_str);
                    }
                    let permission = kind.starts_with("permission");
                    let name = if permission { "permission" } else { "question" };
                    let path = if kind.contains(".v2.") {
                        format!("/api/session/{session}/{name}/{request}/reply")
                    } else {
                        format!("/{name}/{request}/reply")
                    };
                    let prompt = if permission {
                        Some(may(of))
                    } else {
                        Prompt::questions(&of["questions"], "multiple")
                    };
                    // One prompt can be told in both forms. The first stays, as its id may be in use.
                    asking.entry(request.into()).or_insert_with(|| Asked {
                        session: session.into(),
                        top: top.into(),
                        permission,
                        path,
                        prompt: crate::new_token().ok().zip(prompt),
                    });
                }
            }
            "permission.replied"
            | "permission.v2.replied"
            | "question.replied"
            | "question.v2.replied"
            | "question.rejected"
            | "question.v2.rejected" => {
                asking.remove(of["requestID"].as_str().unwrap_or(""));
            }
            // A turn that was stopped leaves no reply.
            "session.idle" => asking.retain(|_, a| Some(a.session.as_str()) != session),
            _ => {}
        }
    }
}

/// A permission prompt: what is asked for, with the full command or files.
fn may(of: &Value) -> Prompt {
    let either = |a: &str, b: &str| {
        if of[a].is_null() {
            of[b].clone()
        } else {
            of[a].clone()
        }
    };
    let (tool, patterns) = (
        either("permission", "action"),
        either("patterns", "resources"),
    );
    let metadata = &of["metadata"];
    let main = ["command", "filepath", "url"];
    let main = main.iter().find_map(|name| metadata[*name].as_str());
    let listed = patterns.as_array().into_iter().flatten();
    let listed: Vec<&str> = listed.filter_map(Value::as_str).collect();
    let detail = main.map_or_else(|| listed.join("\n"), Into::into);
    let input = json!({ "patterns": patterns, "metadata": metadata });
    Prompt::permission(tool.as_str().unwrap_or(""), &detail, &input)
}

fn base64(bytes: &[u8]) -> String {
    const SIGNS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let at = |i: usize| u32::from(chunk.get(i).copied().unwrap_or(0));
        let bits = at(0) << 16 | at(1) << 8 | at(2);
        for i in 0..4 {
            let sign = SIGNS[(bits >> (18 - 6 * i) & 63) as usize];
            out.push(if i > chunk.len() { '=' } else { sign as char });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn encodes_the_login() {
        for (plain, coded) in [
            ("", ""),
            ("a", "YQ=="),
            ("ab", "YWI="),
            ("abc", "YWJj"),
            ("opencode:x~", "b3BlbmNvZGU6eH4="),
        ] {
            assert_eq!(base64(plain.as_bytes()), coded);
        }
    }

    #[test]
    fn adds_a_port_only_to_the_terminal_interface() {
        let serves =
            |args: &[&str]| serves(&args.iter().map(|a| a.to_string()).collect::<Vec<_>>());
        assert!(serves(&[]) && serves(&["--continue"]) && serves(&["."]) && serves(&[r"C:\x"]));
        assert!(
            !serves(&["run", "hi"]) && !serves(&["-c", "--port=1"]) && !serves(&["--port", "1"])
        );
    }

    #[test]
    fn follows_the_session_of_the_user_and_not_of_a_sub_agent() {
        let mut top = Top::default();
        let mut used = |event: Value| top.used(&event);
        let created = |id: &str, parent: Value| json!({ "type": "session.created", "properties": { "info": { "id": id, "parentID": parent } } });
        let wrote = |id: &str, role: &str| json!({ "type": "message.updated", "properties": { "info": { "sessionID": id, "role": role } } });
        assert_eq!(used(created("a", Value::Null)).unwrap(), "a");
        assert_eq!(used(created("sub", json!("a"))), None);
        assert_eq!(used(wrote("sub", "user")), None);
        assert_eq!(used(wrote("b", "assistant")), None);
        assert_eq!(used(wrote("b", "user")).unwrap(), "b");
        assert_eq!(used(json!({ "type": "server.connected" })), None);
        assert_eq!(used(json!(1)), None);
    }

    #[test]
    fn knows_which_sessions_work() {
        let mut heard = Heard::default();
        let mut hear = |kind: &str, properties: Value| {
            heard.status(&json!({ "type": kind, "properties": properties }));
            heard.busy.len()
        };
        let status = |id: &str, kind: &str| json!({ "sessionID": id, "status": { "type": kind } });
        assert_eq!(hear("session.status", status("a", "busy")), 1);
        assert_eq!(hear("session.status", status("sub", "retry")), 2);
        assert_eq!(hear("session.updated", json!({})), 2);
        assert_eq!(hear("session.status", status("a", "idle")), 1);
        assert_eq!(hear("session.idle", json!({ "sessionID": "sub" })), 0);
    }

    #[test]
    fn keeps_the_unanswered_permission_prompts() {
        let mut top = Top::default();
        top.used(&json!({ "type": "session.created", "properties": { "info": { "id": "sub", "parentID": "a" } } }));
        let mut asking = Asking::new();
        let mut hear = |kind: &str, properties: Value| {
            top.prompts(
                &json!({ "type": kind, "properties": properties }),
                &mut asking,
            );
            let mut waits: Vec<String> = asking.values().map(|a| a.top.clone()).collect();
            waits.sort();
            waits.join(",")
        };
        let asked = |id: &str, session: &str| json!({ "id": id, "sessionID": session });
        assert_eq!(hear("permission.asked", asked("p1", "sub")), "a");
        assert_eq!(hear("permission.v2.asked", asked("p2", "b")), "a,b");
        assert_eq!(
            hear("permission.replied", json!({ "requestID": "p1" })),
            "b"
        );
        assert_eq!(hear("session.idle", json!({ "sessionID": "a" })), "b");
        assert_eq!(hear("session.idle", json!({ "sessionID": "b" })), "");
        hear("permission.asked", asked("p3", "a"));
        assert_eq!(
            hear("permission.v2.replied", json!({ "requestID": "p3" })),
            ""
        );
    }

    #[test]
    fn answers_a_prompt_once_and_never_for_always() {
        let (top, mut heard) = (Top::default(), Heard::default());
        let hear = |heard: &mut Heard, kind: &str, properties: Value| {
            let event = json!({ "type": kind, "properties": properties });
            top.prompts(&event, &mut heard.asking);
        };
        let id = |heard: &Heard| heard.asks()[0]["id"].as_str().unwrap().to_string();
        let may = json!({ "id": "per_1", "sessionID": "ses_1", "permission": "bash", "patterns": ["rm *"], "metadata": { "command": "rm x" }, "always": ["rm *"] });
        hear(&mut heard, "permission.asked", may.clone());
        let shown = heard.asks().remove(0);
        assert_eq!(
            (&shown["tool"], &shown["detail"]),
            (&json!("bash"), &json!("rm x"))
        );
        assert_eq!(heard.take(&id(&heard), &json!(2)), Err(Refused::Choice));
        assert_eq!(heard.take("per_1", &json!(0)), Err(Refused::Gone));
        let used = id(&heard);
        let sent = heard.take(&used, &json!(0)).unwrap();
        assert_eq!(
            sent,
            ("/permission/per_1/reply".into(), json!({ "reply": "once" }))
        );
        assert_eq!(heard.take(&used, &json!(0)), Err(Refused::Gone));
        // It still waits until opencode says that it was answered.
        assert!(heard.asks().is_empty() && heard.asking.len() == 1);
        hear(
            &mut heard,
            "permission.replied",
            json!({ "sessionID": "ses_1", "requestID": "per_1" }),
        );
        assert!(heard.asking.is_empty());

        let v2 = json!({ "id": "per_2", "sessionID": "ses_1", "action": "edit", "resources": ["a.txt", "b.txt"] });
        hear(&mut heard, "permission.v2.asked", v2);
        assert_eq!(heard.asks()[0]["detail"], "a.txt\nb.txt");
        let used = id(&heard);
        let sent = heard.take(&used, &json!(1)).unwrap();
        let path = "/api/session/ses_1/permission/per_2/reply";
        assert_eq!(sent, (path.into(), json!({ "reply": "reject" })));
        heard.asking.clear();

        let option = |label: &str| json!({ "label": label, "description": "" });
        let questions = json!([
            { "question": "One?", "header": "1", "options": [option("a"), option("b")] },
            { "question": "Many?", "header": "2", "options": [option("c"), option("d")], "multiple": true },
        ]);
        let asked = json!({ "id": "que_1", "sessionID": "ses_1", "questions": questions });
        hear(&mut heard, "question.asked", asked.clone());
        assert_eq!(heard.asks()[0]["questions"][1]["multiSelect"], true);
        let used = id(&heard);
        assert_eq!(
            heard.take(&used, &json!([[0, 1], [0]])),
            Err(Refused::Choice)
        );
        let sent = heard.take(&used, &json!([[1], [0, 1]])).unwrap();
        assert_eq!(
            sent,
            (
                "/question/que_1/reply".into(),
                json!({ "answers": [["b"], ["c", "d"]] })
            )
        );
        heard.asking.clear();
        // Answered in the terminal.
        hear(&mut heard, "question.asked", asked);
        let gone = id(&heard);
        hear(
            &mut heard,
            "question.rejected",
            json!({ "sessionID": "ses_1", "requestID": "que_1" }),
        );
        assert_eq!(heard.take(&gone, &json!([[1], [0]])), Err(Refused::Gone));
    }
}

use rusqlite::Connection;
use serde_json::json;

use super::*;
use crate::runs::tests::Temp;

const DAY: i64 = 24 * 60 * 60 * 1000;

/// Only the columns that opencode.rs reads.
struct Db {
    home: Temp,
    db: Connection,
    now: i64,
    next: i64,
}

impl Db {
    fn new() -> Self {
        let home = Temp::new();
        let db = Connection::open(home.0.join("opencode.db")).unwrap();
        db.execute_batch(
            "CREATE TABLE session (id text PRIMARY KEY, parent_id text, title text, directory text, time_created integer, time_updated integer, time_archived integer, tokens_input integer DEFAULT 0, tokens_output integer DEFAULT 0, tokens_reasoning integer DEFAULT 0, tokens_cache_read integer DEFAULT 0, tokens_cache_write integer DEFAULT 0);
             CREATE TABLE message (id text PRIMARY KEY, session_id text, time_created integer, data text);
             CREATE TABLE part (id text PRIMARY KEY, message_id text, session_id text, data text, time_updated integer);",
        )
        .unwrap();
        Self {
            home,
            db,
            now: js::now() as i64,
            next: 0,
        }
    }

    fn dir(&self) -> String {
        self.home.0.to_str().unwrap().into()
    }

    fn session(&self, id: &str, parent: Option<&str>, age: i64) {
        self.db
            .execute(
                "INSERT INTO session (id, parent_id, title, directory, time_created, time_updated, time_archived) VALUES (?, ?, ?, ?, ?, ?, NULL)",
                params![
                    id,
                    parent,
                    id,
                    self.dir(),
                    self.now - age - 5000,
                    self.now - age
                ],
            )
            .unwrap();
    }

    fn set(&self, id: &str, column: &str, value: impl rusqlite::ToSql) {
        let sql = format!("UPDATE session SET {column} = ? WHERE id = ?");
        self.db.execute(&sql, params![value, id]).unwrap();
    }

    /// The parts were written `age` ago.
    fn say(&mut self, session: &str, data: Value, parts: &[Value], age: i64) {
        self.next += 1;
        let id = format!("m{:04}", self.next);
        self.db
            .execute(
                "INSERT INTO message VALUES (?, ?, ?, ?)",
                params![id, session, self.next, data.to_string()],
            )
            .unwrap();
        for part in parts {
            self.next += 1;
            let part_id = format!("p{:04}", self.next);
            self.db
                .execute(
                    "INSERT INTO part VALUES (?, ?, ?, ?, ?)",
                    params![part_id, id, session, part.to_string(), self.now - age],
                )
                .unwrap();
        }
    }

    fn user(&mut self, session: &str, text: &str) {
        let parts = [
            json!({ "type": "text", "text": text }),
            json!({ "type": "text", "text": "added by a tool", "synthetic": true }),
        ];
        self.say(session, json!({ "role": "user" }), &parts, 3 * 60 * 1000);
    }

    fn answer(&mut self, session: &str, text: &str, finish: &str) {
        let data = json!({ "role": "assistant", "finish": finish, "time": { "completed": self.now - 1000 } });
        self.say(
            session,
            data,
            &[json!({ "type": "text", "text": text })],
            1000,
        );
    }

    fn unfinished(&mut self, session: &str, age: i64) {
        let part = json!({ "type": "text", "text": "working" });
        self.say(
            session,
            json!({ "role": "assistant", "time": {} }),
            &[part],
            age,
        );
    }

    fn store(&self) -> Store {
        Store::open(&self.home.0.join("opencode.db"))
            .unwrap()
            .unwrap()
    }

    fn reader(&self) -> Opencode {
        Opencode::new(self.home.0.join("opencode.db"))
    }

    fn rows(&self) -> HashMap<String, Session> {
        let rows = self.reader().sessions(self.now as f64);
        rows.into_iter().map(|s| (s.id.clone(), s)).collect()
    }
}

fn statuses(rows: &HashMap<String, Session>) -> Vec<(&str, &str)> {
    let mut found: Vec<_> = rows.values().map(|s| (&*s.id, s.status)).collect();
    found.sort();
    found
}

#[test]
fn lists_opencode_sessions_from_its_database() {
    let mut db = Db::new();
    db.session("done", None, 1000);
    db.set("done", "title", "Fix the\nbug");
    db.user("done", "first request");
    db.answer("done", "step one", "tool-calls");
    db.user("done", "second");
    db.answer("done", "the result", "stop");
    db.session("child", Some("done"), 1000);
    db.user("child", "sub task");
    db.session("parent", None, 2 * DAY);
    db.set("parent", "directory", format!("{}\\gone", db.dir()));
    db.user("parent", "go");
    db.answer("parent", "ok", "stop");
    db.session("busychild", Some("parent"), 2000);
    db.session("old", None, 2 * DAY);
    db.user("old", "go");
    db.session("archived", None, 1000);
    db.set("archived", "time_archived", db.now);
    db.user("archived", "go");
    db.session("empty", None, 1000);
    for id in ["running", "failed", "popup", "plain", "replied"] {
        db.session(id, None, 1000);
        db.user(id, "go");
    }
    db.say(
        "running",
        json!({ "role": "assistant", "time": {} }),
        &[],
        0,
    );
    let failed = json!({ "role": "assistant", "time": { "completed": db.now }, "error": { "name": "APIError" } });
    db.say("failed", failed, &[], 0);
    let call = json!({ "type": "tool", "tool": "question", "state": { "status": "running",
        "input": { "questions": [{ "question": "Which one?", "options": [{ "label": "A" }] }] } } });
    db.say(
        "popup",
        json!({ "role": "assistant", "time": {} }),
        &[call],
        1000,
    );
    db.answer("plain", "Done.\nShip it?", "stop");
    db.answer("replied", "Ship it?", "stop");
    db.user("replied", "yes");

    let rows = db.rows();
    assert_eq!(
        statuses(&rows),
        [
            ("done", "idle"),
            ("failed", "idle"),
            ("parent", "idle"),
            ("plain", "waiting"),
            ("popup", "waiting"),
            ("replied", "idle"),
            ("running", "active"),
        ]
    );
    let done = &rows["done"];
    assert_eq!(
        (&*done.title, done.source),
        ("Fix the bug", Some("opencode"))
    );
    assert_eq!(done.cwd, Some(db.dir()));
    assert_eq!(
        done.resume,
        runs::resume_command("opencode", "done", Some(&db.dir()))
    );
    let kids: Vec<_> = done.agents.iter().map(|a| (&*a.id, a.status)).collect();
    assert_eq!(kids, [("child", "running")]);
    assert_eq!(rows["parent"].cwd, None);
    assert_eq!(
        rows["parent"].resume.as_deref(),
        Some("opencode --session parent")
    );
    assert_eq!(
        rows["parent"].last_activity,
        js::iso((db.now - 2000) as f64)
    );
    assert_eq!(rows["popup"].waiting_for, "Which one?");
    assert_eq!(rows["plain"].waiting_for, "Asked a question: Ship it?");
    assert!(rows["plain"].plain_question);

    let reader = db.reader();
    let chat = |id| serde_json::to_value(reader.chat(id, db.now as f64)).unwrap();
    assert_eq!(
        chat("done"),
        json!({ "request": "first request", "result": "the result", "question": null })
    );
    assert_eq!(
        chat("popup")["question"],
        json!({ "text": "Which one?", "options": [{ "label": "A", "description": "" }] })
    );
    for id in ["child", "old", "archived", "nope", ""] {
        assert_eq!(chat(id), Value::Null, "{id}");
    }

    let missing = db.home.0.join("no.db");
    assert!(Opencode::new(missing).sessions(db.now as f64).is_empty());
    let bad = db.home.0.join("bad.db");
    std::fs::write(&bad, "not a database").unwrap();
    assert!(Opencode::new(bad).sessions(db.now as f64).is_empty());
}

#[test]
fn an_unfinished_session_is_active_only_while_it_is_written() {
    const STALE: i64 = 3 * 60 * 1000;
    let mut db = Db::new();
    for id in ["killed", "writing", "childwriting", "childfresh"] {
        db.session(id, None, STALE);
        db.user(id, "go");
        db.unfinished(id, if id == "writing" { 1000 } else { STALE });
    }
    db.session("child", Some("childwriting"), STALE);
    db.unfinished("child", 1000);
    db.session("child2", Some("childfresh"), 1000);
    assert_eq!(
        statuses(&db.rows()),
        [
            ("childfresh", "active"),
            ("childwriting", "active"),
            ("killed", "idle"),
            ("writing", "active"),
        ]
    );
}

#[test]
fn lists_sub_agents_with_their_state_and_tokens() {
    let mut db = Db::new();
    db.session("top", None, 1000);
    db.user("top", "go");
    let aborted = json!({ "role": "assistant", "error": { "name": "MessageAbortedError" }, "time": { "completed": db.now } });
    for (id, age) in [("works", 1000), ("quiet", 3 * 60 * 1000), ("halted", 1000)] {
        db.session(id, Some("top"), age);
        db.unfinished(id, age);
    }
    db.say("halted", aborted, &[], 1000);
    db.session("nested", Some("works"), 500);
    db.answer("nested", "report", "stop");
    db.set("works", "tokens_input", 7);
    db.set("works", "tokens_reasoning", 2);
    let rows = db.rows();
    let mut kids: Vec<_> = rows["top"]
        .agents
        .iter()
        .map(|a| (&*a.id, a.status))
        .collect();
    kids.sort();
    assert_eq!(
        kids,
        [
            ("halted", "stopped"),
            ("nested", "done"),
            ("quiet", "unknown"),
            ("works", "running")
        ]
    );
    let used = |id: &str| {
        rows["top"]
            .agents
            .iter()
            .find(|a| a.id == id)
            .unwrap()
            .usage
    };
    assert_eq!(used("works").map(|u| (u.input, u.output)), Some((7, 2)));
    assert_eq!(used("quiet"), None);
}

#[test]
fn gives_the_skills_and_tokens_of_a_session_and_its_sub_agent_sessions() {
    let mut db = Db::new();
    let now = db.now;
    let tokens = |input, output, reasoning, read, write| json!({ "input": input, "output": output, "reasoning": reasoning, "cache": { "read": read, "write": write } });
    let skill = |name: &str, status: &str| json!({ "type": "tool", "tool": "skill", "state": { "status": status, "input": { "name": name }, "time": { "start": now - 2000 } } });
    let answer = |tokens: Value, done: i64| json!({ "role": "assistant", "tokens": tokens, "finish": "stop", "time": { "completed": now - done } });
    db.session("top", None, 1000);
    db.user("top", "go");
    let parts = [skill("browse", "completed"), skill("nope", "error")];
    db.say("top", answer(tokens(1, 2, 3, 4, 5), 0), &parts, 1000);
    db.say("top", answer(tokens(10, 0, 0, 0, 0), 0), &[], 1000);
    db.session("kid", Some("top"), 1000);
    db.set("kid", "title", "Look");
    db.user("kid", "sub task");
    db.say(
        "kid",
        answer(tokens(7, 8, 0, 0, 0), 500),
        &[skill("ship", "completed")],
        1000,
    );

    let (got, _) = db.reader().extras("top", now as f64).unwrap();
    assert_eq!(
        got["mainUsage"],
        json!({ "input": 11, "output": 5, "cacheWrite": 5, "cacheRead": 4 })
    );
    assert_eq!(
        got["agents"],
        json!([{ "id": "kid", "description": "Look", "started": js::iso((now - 6000) as f64), "ended": js::iso((now - 500) as f64),
            "status": "done", "usage": { "input": 7, "output": 8, "cacheWrite": 0, "cacheRead": 0 } }])
    );
    assert_eq!(got["skills"][0]["skill"], "browse");
    assert_eq!(got["skills"][1]["agent"], "kid");
    assert_eq!(got["skills"].as_array().unwrap().len(), 2);
    assert!(db.reader().extras("nope", now as f64).is_none());
}

#[test]
fn gives_the_brief_and_report_of_a_sub_agent_of_that_session_only() {
    let mut db = Db::new();
    db.session("top", None, 1000);
    db.user("top", "go");
    db.session("other", None, 1000);
    db.user("other", "go");
    db.session("kid", Some("top"), 1000);
    db.user("kid", "the brief");
    db.answer("kid", "first report", "stop");
    db.answer("kid", "looking", "tool-calls");
    db.session("nested", Some("kid"), 500);
    db.user("nested", "a smaller brief");
    let reader = db.reader();
    let run = |id, session| reader.run(id, session, db.now as f64);
    let texts = |a: &str, b: &str| Some((a.to_string(), b.to_string()));
    assert_eq!(run("kid", "top"), texts("the brief", "first report"));
    assert_eq!(run("nested", "top"), texts("a smaller brief", ""));
    for (id, session) in [
        ("kid", "other"),
        ("top", "top"),
        ("kid", "nope"),
        ("", "top"),
    ] {
        assert_eq!(run(id, session), None, "{id} {session}");
    }
}

#[cfg(windows)]
#[test]
fn lists_the_files_of_opencode_by_who_wrote_or_named_them() {
    let mut db = Db::new();
    let dir = db.dir();
    let at = |file: &str| format!("{dir}\\{file}");
    for file in [
        "new.html",
        "old.txt",
        "shot.png",
        "named.png",
        "patched.txt",
    ] {
        std::fs::write(at(file), "x").unwrap();
    }
    let tool = |name: &str, input: Value, status: &str, metadata: Value| {
        json!({ "type": "tool", "tool": name,
        "state": { "status": status, "input": input, "output": "", "metadata": metadata, "time": { "start": 1000, "end": 2000 } } })
    };
    let write = |file: &str, exists: bool| {
        let input = json!({ "filePath": at(file), "content": "x" });
        tool("write", input, "completed", json!({ "exists": exists }))
    };
    let bash = |command: &str, workdir: &str, exit: Value| {
        let input = json!({ "command": command, "workdir": workdir });
        tool("bash", input, "completed", json!({ "exit": exit }))
    };
    db.session("top", None, 1000);
    db.user("top", "see C:\\asked\\by-user.txt");
    db.say(
        "top",
        json!({ "role": "assistant", "finish": "stop", "time": { "completed": 5 } }),
        &[
            write("new.html", false),
            write("old.txt", true),
            json!({ "type": "text", "text": "Open http://localhost:3000/a and named.png" }),
            json!({ "type": "text", "text": "C:\\x\\hidden.txt", "synthetic": true }),
        ],
        1000,
    );
    db.session("kid", Some("top"), 1000);
    db.user("kid", "go");
    let patch = json!({ "files": [
        { "type": "add", "filePath": at("patched.txt") },
        { "type": "move", "filePath": at("a.txt"), "movePath": at("moved.txt") },
        { "type": "delete", "filePath": at("deleted.txt") },
    ] });
    let failed = json!({ "filePath": at("failed.txt") });
    let parts = [
        tool(
            "edit",
            json!({ "filePath": at("old.txt") }),
            "completed",
            json!({}),
        ),
        tool("edit", failed, "error", json!({})),
        tool("apply_patch", json!({}), "completed", patch),
        bash("x screenshot shot.png", &dir, json!(0)),
        bash("x screenshot sub.png", "sub", json!(0)),
        bash("x screenshot bad.png", &dir, json!(1)),
        bash("x screenshot stopped.png", &dir, Value::Null),
        json!({ "type": "text", "text": "C:\\x\\on-the-way.txt" }),
    ];
    db.say("kid", json!({ "role": "assistant" }), &parts, 1000);
    db.answer("kid", "Wrote old.txt and C:\\x\\reported.txt", "stop");

    let (_, sources) = db.reader().extras("top", db.now as f64).unwrap();
    let list = crate::refs::references(&sources);
    let items = serde_json::to_value(&list.items).unwrap();
    let mut found = Vec::new();
    for item in items.as_array().unwrap() {
        for by in item["by"].as_array().unwrap() {
            let name = js::basename(item["path"].as_str().unwrap()).to_string();
            let verbs: Vec<_> = by["verbs"].as_array().unwrap().iter().collect();
            let verbs: Vec<_> = verbs.iter().filter_map(|v| v.as_str()).collect();
            let who = by["agent"].as_str().unwrap_or("main");
            found.push(format!("{who} {name} {}", verbs.join("+")));
        }
    }
    found.sort();
    assert_eq!(
        found,
        [
            "kid moved.txt edited",
            "kid old.txt edited",
            "kid patched.txt created",
            "kid reported.txt ",
            "kid shot.png captured",
            "kid sub.png captured",
            "main a ",
            "main named.png ",
            "main new.html created",
            "main old.txt edited",
        ]
    );
    let sub = items.as_array().unwrap().iter();
    let sub = sub.filter(|i| i["path"] == at("sub\\sub.png")).count();
    assert_eq!(sub, 1);
}

#[test]
fn gives_the_steps_of_a_session_newest_first() {
    use crate::history::{Ask, PAGE};
    let mut db = Db::new();
    let now = db.now;
    db.session("top", None, 1000);
    db.session("other", None, 1000);
    db.user("other", "go");
    db.session("kid", Some("top"), 1000);
    db.user("kid", "the brief");
    let call = |tool: &str, status: &str, input: Value, exit: i64| {
        json!({ "type": "tool", "tool": tool, "state": { "status": status, "input": input, "output": "out", "error": "bad",
            "metadata": { "exit": exit }, "time": { "start": now - 2000, "end": now - 1000 } } })
    };
    let first = [
        json!({ "type": "reasoning", "text": "hm" }),
        json!({ "type": "text", "text": "I look" }),
        json!({ "type": "text", "text": "hidden", "synthetic": true }),
        call("bash", "completed", json!({ "command": "ok" }), 0),
        call("bash", "completed", json!({ "command": "bad" }), 1),
        call("read", "error", json!({ "filePath": "a.txt" }), 0),
        call("bash", "running", json!({ "command": "lost" }), 0),
    ];
    db.say("kid", json!({ "role": "assistant", "finish": "tool-calls", "time": { "created": 5, "completed": 9 } }), &first, 1000);
    let open = [call("bash", "running", json!({ "command": "slow" }), 0)];
    db.say(
        "kid",
        json!({ "role": "assistant", "time": { "created": 5 } }),
        &open,
        1000,
    );
    let reader = db.reader();
    let page = |session: &str, agent: &str, before: Option<&str>, through: Option<&str>| {
        let ask = Ask {
            before: before.map(Into::into),
            through: through.map(Into::into),
        };
        reader.history(session, agent, &ask, now as f64)
    };
    let got = page("top", "kid", None, None).unwrap();
    let short: Vec<_> = got
        .steps
        .iter()
        .map(|s| {
            format!(
                "{} {} {}",
                s.tool.as_deref().unwrap_or("-"),
                s.text,
                s.status
            )
        })
        .collect();
    assert_eq!(
        short,
        [
            "bash slow running",
            "bash lost none",
            "read a.txt failed",
            "bash bad failed",
            "bash ok ok",
            "- I look "
        ]
    );
    assert!(!got.more && got.total.is_none());
    let one = reader
        .step("top", "kid", &got.steps[4].id, now as f64)
        .unwrap();
    assert_eq!((&*one.input, &*one.output), ("command: ok", "out"));
    let rest = page("top", "kid", Some(&got.steps[3].id), None).unwrap();
    assert_eq!(rest.steps, got.steps[4..]);
    // Only of that session, and nothing that the user typed.
    assert!(page("other", "kid", None, None).is_none());
    assert!(page("nope", "", None, None).is_none());
    assert!(page("top", "", Some(&got.steps[3].id), None).is_none());
    assert!(
        reader
            .step("top", "", &got.steps[4].id, now as f64)
            .is_none()
    );
    assert!(reader.step("top", "kid", "p0002", now as f64).is_none());

    for i in 0..30 {
        let part = call(
            "grep",
            "completed",
            json!({ "pattern": format!("p{i}") }),
            0,
        );
        db.say(
            "top",
            json!({ "role": "assistant", "time": { "completed": 9 } }),
            &[part],
            1000,
        );
    }
    let first = page("top", "", None, None).unwrap();
    assert_eq!((first.steps.len(), first.more), (PAGE, true));
    let next = page("top", "", Some(&first.steps[PAGE - 1].id), None).unwrap();
    assert_eq!((&*next.steps[0].text, next.more), ("p19", true));
    assert_eq!(
        page("top", "", None, Some(&next.steps[4].id))
            .unwrap()
            .steps
            .len(),
        PAGE + 5
    );
}

#[test]
fn tells_the_context_of_the_last_request() {
    let mut db = Db::new();
    let tokens = |input: u64, read: u64| {
        json!({ "role": "assistant", "providerID": "a", "modelID": "x", "time": { "completed": 9 },
        "tokens": { "input": input, "output": 50, "reasoning": 5, "cache": { "read": read, "write": 100 } } })
    };
    db.session("top", None, 1000);
    db.user("top", "go");
    db.say("top", tokens(10, 20), &[], 1000);
    db.say("top", tokens(1000, 40_000), &[], 1000);
    // An answer that is being written has no numbers yet.
    db.say(
        "top",
        json!({ "role": "assistant", "time": {}, "tokens": { "input": 0 } }),
        &[],
        1000,
    );
    let of = |db: &Db, windows: &Windows| context(&db.store(), "top", windows).unwrap().unwrap();
    let windows = Windows::from([("a/x".to_string(), 100_000)]);
    let got = of(&db, &windows);
    assert_eq!(
        (got.used, got.max, &*got.model),
        (Some(41_100), Some(100_000), "x")
    );
    let got = of(&db, &Windows::new());
    assert!(got.max.is_none() && got.note.is_some());
    let mut summary = tokens(90_000, 0);
    summary["summary"] = json!(true);
    db.say("top", summary, &[], 1000);
    assert_eq!(of(&db, &windows).used, None);
    db.session("new", None, 1000);
    db.user("new", "go");
    assert_eq!(context(&db.store(), "new", &windows).unwrap(), None);
}

/// The tables of opencode 2, beside those of opencode 1, with rows as opencode 2.6.7 writes them.
struct Db2(Db);

impl Db2 {
    fn new() -> Self {
        let db = Db::new();
        db.db
            .execute_batch(
                "CREATE TABLE session_v2 (id text PRIMARY KEY, parent_id text, title text, directory text, time_created integer, time_updated integer, time_archived integer, tokens_input integer DEFAULT 0, tokens_output integer DEFAULT 0, tokens_reasoning integer DEFAULT 0, tokens_cache_read integer DEFAULT 0, tokens_cache_write integer DEFAULT 0, time_busy integer, time_idle integer, idle_outcome text);
                 CREATE TABLE session_message (id text PRIMARY KEY, session_id text, type text, seq integer, time_created integer, time_updated integer, data text);
                 CREATE TABLE session_part (message_id text, session_id text, ordinal integer, type text, time_created integer, time_updated integer, data text, PRIMARY KEY (message_id, ordinal));
                 CREATE TABLE kv (key text PRIMARY KEY, value text, time_updated integer);",
            )
            .unwrap();
        Self(db)
    }

    fn run(&self, sql: &str, values: impl rusqlite::Params) {
        self.0.db.execute(sql, values).unwrap();
    }

    /// `turn` is the outcome of its last turn, or "" while it works.
    fn session(&self, id: &str, parent: Option<&str>, age: i64, turn: Option<&str>) {
        let (now, at) = (self.0.now, self.0.now - age);
        // The time and outcome of the turn before stay while it works.
        let (busy, idle, outcome) = match turn {
            None => (None, None, None),
            Some("") => (Some(at), Some(at - 10), Some("succeeded")),
            Some(outcome) => (Some(at - 10), Some(at), Some(outcome)),
        };
        self.run(
            "INSERT INTO session_v2 (id, parent_id, title, directory, time_created, time_updated, time_busy, time_idle, idle_outcome) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
            params![id, parent, id, self.0.dir(), now - age - 5000, at, busy, idle, outcome],
        );
    }

    fn say(&mut self, session: &str, kind: &str, data: Value, parts: &[Value], age: i64) -> String {
        self.0.next += 1;
        let (id, at) = (format!("msg_{:04}", self.0.next), self.0.now - age);
        self.run(
            "INSERT INTO session_message VALUES (?, ?, ?, ?, ?, ?, ?)",
            params![id, session, kind, self.0.next, at, at, data.to_string()],
        );
        for (ordinal, part) in parts.iter().enumerate() {
            self.run(
                "INSERT INTO session_part VALUES (?, ?, ?, ?, ?, ?, ?)",
                params![
                    id,
                    session,
                    ordinal as i64,
                    part["type"].as_str(),
                    at,
                    at,
                    part.to_string()
                ],
            );
        }
        id
    }

    fn user(&mut self, session: &str, text: &str) {
        self.say(
            session,
            "user",
            json!({ "text": text, "time": { "created": 5 } }),
            &[],
            1000,
        );
    }

    fn answer(&mut self, session: &str, finish: &str, parts: &[Value]) -> String {
        let data = json!({ "model": { "id": "m", "providerID": "fake" }, "content": [], "finish": finish, "time": { "created": self.0.now - 2000, "completed": self.0.now - 1000 },
            "tokens": { "input": 70, "output": 15, "reasoning": 5, "cache": { "read": 30, "write": 0 } } });
        self.say(session, "assistant", data, parts, 1000)
    }
}

fn text(text: &str) -> Value {
    json!({ "type": "text", "text": text })
}

fn call(name: &str, status: &str, input: Value, output: &str, metadata: Value) -> Value {
    let mut state = json!({ "status": status, "input": input, "metadata": metadata });
    if status == "error" {
        state["error"] = json!({ "type": "tool.execution", "message": output });
    } else if status == "completed" {
        state["content"] = json!([{ "type": "text", "text": output }]);
    }
    json!({ "type": "tool", "id": "call_1", "name": name, "executed": false, "state": state, "time": { "created": 1000, "ran": 2000, "completed": 3000 } })
}

#[test]
fn lists_the_sessions_of_opencode_2() {
    const STALE: i64 = 3 * 60 * 1000;
    let mut db = Db2::new();
    let ask = json!({ "questions": [{ "question": "Which one?", "header": "h", "options": [{ "label": "A", "description": "" }] }] });
    for (id, age, turn) in [
        ("asks", STALE, ""),
        ("busy", 1000, ""),
        ("helped", 1000, "succeeded"),
        ("killed", STALE, ""),
        ("plain", 1000, "succeeded"),
        ("replied", 1000, ""),
        ("stopped", 1000, "interrupted"),
    ] {
        db.session(id, None, age, Some(turn));
        db.user(id, "the request");
    }
    db.session("untouched", None, 1000, None);
    db.run("UPDATE session_v2 SET title = NULL WHERE id = 'busy'", []);
    let open = json!({ "model": { "id": "m", "providerID": "fake" }, "content": [], "time": { "created": 5 } });
    db.say(
        "asks",
        "assistant",
        open.clone(),
        &[call("question", "running", ask, "", json!({}))],
        STALE,
    );
    db.say("busy", "assistant", open.clone(), &[text("")], 1000);
    db.say("killed", "assistant", open.clone(), &[text("")], STALE);
    db.answer("helped", "stop", &[text("Started it.")]);
    db.answer("plain", "stop", &[text("Done.\nShip it?")]);
    db.say(
        "plain",
        "idle",
        json!({ "outcome": "succeeded" }),
        &[],
        1000,
    );
    db.answer("replied", "stop", &[text("Ship it?")]);
    db.user("replied", "yes");
    // Stopped between two steps.
    db.answer("stopped", "tool-calls", &[text("Ship it?")]);
    for (id, turn) in [
        ("works", ""),
        ("halted", "interrupted"),
        ("ended", "failed"),
    ] {
        db.session(id, Some("helped"), 1000, Some(turn));
        db.user(
            id,
            "You are a subagent spawned by another session.\nthe brief",
        );
    }
    db.answer("ended", "stop", &[text("the report")]);
    db.run(
        "UPDATE session_v2 SET tokens_input = 7, tokens_reasoning = 2 WHERE id = 'ended'",
        [],
    );

    let rows = db.0.rows();
    assert_eq!(
        statuses(&rows),
        [
            ("asks", "waiting"),
            ("busy", "active"),
            ("helped", "active"),
            ("killed", "idle"),
            ("plain", "waiting"),
            ("replied", "active"),
            ("stopped", "idle"),
        ]
    );
    assert_eq!(rows["asks"].waiting_for, "Which one?");
    assert_eq!(rows["plain"].waiting_for, "Asked a question: Ship it?");
    assert!(rows["plain"].plain_question && !rows["asks"].plain_question);
    assert_eq!((&*rows["busy"].title, &*rows["plain"].title), ("", "plain"));
    assert_eq!(rows["plain"].main_context.as_ref().unwrap().used, Some(100));
    let kids = rows["helped"].agents.iter().map(|a| (&*a.id, a.status));
    assert_eq!(
        kids.collect::<Vec<_>>(),
        [
            ("ended", "done"),
            ("halted", "stopped"),
            ("works", "running")
        ]
    );
    let used = rows["helped"].agents[0].usage.unwrap();
    assert_eq!((used.input, used.output), (7, 2));

    let (reader, now) = (db.0.reader(), db.0.now as f64);
    let chat = reader.chat("plain", now).unwrap();
    assert_eq!(
        (&*chat.request, &*chat.result),
        ("the request", "Done.\nShip it?")
    );
    assert_eq!(
        reader.chat("asks", now).unwrap().question.unwrap().text,
        "Which one?"
    );
    let run = reader.run("ended", "helped", now);
    assert_eq!(run, Some(("the brief".into(), "the report".into())));

    // A summary replaces the chat, and is no answer.
    let done = json!({ "status": "completed", "summary": "## Goal", "model": { "id": "m", "providerID": "fake" }, "tokens": { "input": 9 } });
    db.say("plain", "compaction", done, &[], 500);
    let rows = db.0.rows();
    assert_eq!(rows["plain"].main_context.as_ref().unwrap().used, None);
    assert_eq!(rows["plain"].status, "waiting");
    assert_eq!(reader.chat("plain", now).unwrap().result, "Done.\nShip it?");
}

#[test]
fn keeps_the_sessions_of_opencode_1_until_opencode_2_goes_on_with_them() {
    let mut db = Db2::new();
    for id in ["same", "further", "deleted", "later"] {
        db.0.session(id, None, 5000);
        db.0.user(id, "old request");
        db.0.answer(id, "old result", "stop");
    }
    // The copy holds the parts inside of the message.
    let copy = json!({ "content": [text("copied result")], "finish": "stop", "time": { "completed": 9 }, "model": { "id": "m", "providerID": "fake" } });
    for (id, age) in [("same", 5000), ("further", 1000)] {
        db.session(id, None, age, None);
        db.user(id, "copied request");
        db.say(id, "assistant", copy.clone(), &[], 5000);
    }
    let results = |db: &Db2| {
        let (reader, now) = (db.0.reader(), db.0.now as f64);
        let mut found: Vec<_> =
            db.0.rows()
                .into_keys()
                .map(|id| format!("{id}: {}", reader.chat(&id, now).unwrap().result))
                .collect();
        found.sort();
        found
    };
    // Not all are copied yet.
    let done = |db: &Db2, phase: &str| {
        let value = json!({ "phase": phase }).to_string();
        db.run(
            "INSERT OR REPLACE INTO kv VALUES ('migration.v1-v2', ?, ?)",
            params![value, db.0.now - 4000],
        );
    };
    done(&db, "sessions");
    let old = |id: &str| format!("{id}: old result");
    assert_eq!(
        results(&db),
        [
            old("deleted"),
            "further: copied result".into(),
            old("later"),
            old("same")
        ]
    );
    done(&db, "completed");
    db.0.set("later", "time_updated", db.0.now);
    assert_eq!(
        results(&db),
        ["further: copied result".into(), old("later"), old("same")]
    );
    let ask = crate::history::Ask::default();
    let (reader, now) = (db.0.reader(), db.0.now as f64);
    let page = reader.history("further", "", &ask, now).unwrap();
    assert_eq!(page.steps[0].text, "copied result");
    // Without the tables of opencode 1.
    db.0.db
        .execute_batch("DROP TABLE session; DROP TABLE message; DROP TABLE part;")
        .unwrap();
    assert_eq!(
        results(&db),
        ["further: copied result", "same: copied result"]
    );
}

#[cfg(windows)]
#[test]
fn gives_the_steps_files_and_skills_of_opencode_2() {
    use crate::history::Ask;
    let mut db = Db2::new();
    db.session("top", None, 1000, Some("succeeded"));
    db.user("top", "go");
    let dir = db.0.dir();
    for file in ["new.txt", "old.txt", "shot.png", "added.txt", "moved.txt"] {
        std::fs::write(format!("{dir}\\{file}"), "x").unwrap();
    }
    let write = |file: &str, said: &str| {
        let said = format!("{said} file successfully: {file}");
        call(
            "write",
            "completed",
            json!({ "path": file, "content": "x" }),
            &said,
            json!({ "truncated": false }),
        )
    };
    let patch = json!({ "files": [
        { "file": "added.txt", "status": "added" }, { "file": "moved.txt", "status": "modified" }, { "file": "gone.txt", "status": "deleted" },
    ] });
    let shell = |command: &str, exit: i64| {
        call(
            "shell",
            "completed",
            json!({ "command": command }),
            "out",
            json!({ "exit": exit }),
        )
    };
    let mut parts = vec![
        text("I start"),
        json!({ "type": "reasoning", "text": "hm" }),
        call(
            "skill",
            "completed",
            json!({ "id": "demo" }),
            "",
            json!({ "name": "demo" }),
        ),
        call("skill", "error", json!({ "id": "nope" }), "", json!({})),
        write("new.txt", "Created"),
        write("old.txt", "Wrote"),
        call("patch", "completed", json!({ "patchText": "p" }), "", patch),
        shell("x screenshot shot.png", 0),
        shell("bad", 3),
        call(
            "edit",
            "error",
            json!({ "path": "failed.txt" }),
            "not found",
            json!({}),
        ),
    ];
    // More than one digit, so that the ids must sort as numbers.
    parts.extend([shell("ten", 0), shell("eleven", 0)]);
    db.answer("top", "tool-calls", &parts);
    db.say(
        "top",
        "skill",
        json!({ "skill": "called", "name": "called", "text": "" }),
        &[],
        1000,
    );
    db.answer("top", "stop", &[text("See http://localhost:3000/a")]);

    let (reader, now) = (db.0.reader(), db.0.now as f64);
    let page = |before: Option<&str>| {
        let ask = Ask {
            before: before.map(Into::into),
            through: None,
        };
        reader.history("top", "", &ask, now).unwrap()
    };
    let first = page(None);
    let short = |s: &crate::history::Step| format!("{} {}", s.text, s.status);
    let shown: Vec<_> = first.steps.iter().map(short).collect();
    assert_eq!(
        shown,
        [
            "See http://localhost:3000/a ",
            "eleven ok",
            "ten ok",
            "failed.txt failed",
            "bad failed",
            "x screenshot shot.png ok",
            "p ok",
            "old.txt ok",
            "new.txt ok",
            "nope failed",
        ]
    );
    assert!(first.more);
    assert_eq!(
        first.steps[1].at.as_deref(),
        Some("1970-01-01T00:00:02.000Z")
    );
    assert_eq!(
        first.steps[1].end.as_deref(),
        Some("1970-01-01T00:00:03.000Z")
    );
    let rest = page(Some(&first.steps[9].id));
    let shown: Vec<_> = rest.steps.iter().map(short).collect();
    assert_eq!(
        (shown, rest.more),
        (vec!["demo ok".to_string(), "I start ".into()], false)
    );
    let one = reader.step("top", "", &first.steps[3].id, now).unwrap();
    assert_eq!(
        (&*one.input, &*one.output),
        ("path: failed.txt", "not found")
    );
    let one = reader.step("top", "", &first.steps[1].id, now).unwrap();
    assert_eq!(one.output, "out");
    for id in ["", ":", "msg_0001:000000", "msg_9999:000000"] {
        assert!(reader.step("top", "", id, now).is_none(), "{id}");
    }

    let (body, sources) = reader.extras("top", now).unwrap();
    let skills = body["skills"].as_array().unwrap().iter();
    let skills: Vec<_> = skills
        .map(|s| format!("{} {}", s["skill"], s["via"]))
        .collect();
    assert_eq!(skills, [r#""demo" "tool""#, r#""called" "command""#]);
    assert_eq!(
        body["mainUsage"],
        json!({ "input": 140, "output": 40, "cacheWrite": 0, "cacheRead": 60 })
    );
    let list = serde_json::to_value(&crate::refs::references(&sources).items).unwrap();
    let list = list.as_array().unwrap().iter();
    let mut found: Vec<_> = list
        .map(|i| {
            format!(
                "{} {}",
                js::basename(i["path"].as_str().unwrap()),
                i["by"][0]["verbs"]
            )
        })
        .collect();
    found.sort();
    assert_eq!(
        found,
        [
            "a []",
            r#"added.txt ["created"]"#,
            r#"moved.txt ["edited"]"#,
            r#"new.txt ["created"]"#,
            r#"old.txt ["edited"]"#,
            r#"shot.png ["captured"]"#,
        ]
    );
}

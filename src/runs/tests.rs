use std::{
    process::Command,
    time::{Duration, SystemTime},
};

use serde_json::json;

use super::*;

/// A temp folder that is removed at the end.
pub struct Temp(pub PathBuf);

impl Temp {
    pub fn new() -> Self {
        let mut raw = [0u8; 8];
        getrandom::fill(&mut raw).unwrap();
        let dir = std::env::temp_dir().join(format!("dashboard-test-{}", crate::hex(&raw)));
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    /// Writes a log in the project folder.
    fn log(&self, file: &str, lines: &[Value]) {
        let text: Vec<String> = lines.iter().map(Value::to_string).collect();
        self.raw(file, &text.join("\n"));
    }

    fn raw(&self, file: &str, text: &str) {
        let file = self.0.join("proj").join(file);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    }

    fn set_time(&self, file: &str, ms: f64) {
        let time = SystemTime::UNIX_EPOCH + Duration::from_millis(ms as u64);
        let file = fs::File::options()
            .write(true)
            .open(self.0.join("proj").join(file))
            .unwrap();
        file.set_modified(time).unwrap();
    }

    fn scan(&self, now: f64) -> Scan {
        Scanner::default().scan(&self.0, now, &Live::new())
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

const MINUTE: f64 = 60_000.0;

fn by_id(scan: &Scan) -> HashMap<&str, &Session> {
    scan.sessions.iter().map(|s| (s.id.as_str(), s)).collect()
}

fn user(at: &str, content: impl Into<Value>) -> Value {
    json!({ "type": "user", "timestamp": at, "message": { "content": content.into() } })
}

fn with(mut entry: Value, key: &str, value: Value) -> Value {
    entry[key] = value;
    entry
}

fn uses(at: &str, id: &str, name: &str, input: Value) -> Value {
    json!({ "type": "assistant", "timestamp": at, "effort": "low", "message": { "model": "m1", "stop_reason": "tool_use",
        "content": [{ "type": "tool_use", "id": id, "name": name, "input": input }] } })
}

fn says(at: &str, stop: &str, text: &str) -> Value {
    json!({ "type": "assistant", "timestamp": at, "effort": "low", "message": { "model": "m1", "stop_reason": stop,
        "content": [{ "type": "text", "text": text }] } })
}

fn result(at: &str, id: &str) -> Value {
    user(at, json!([{ "type": "tool_result", "tool_use_id": id }]))
}

#[test]
fn reads_sessions_agents_and_reports_from_the_logs() {
    let temp = Temp::new();
    let at = |s: u8| format!("2026-01-01T00:00:0{s}.000Z");
    temp.log(
        "s1.jsonl",
        &[
            user(&at(0), "<command-name>/clear</command-name>"),
            with(
                user(&at(1), "do  the\nthing"),
                "origin",
                json!({ "kind": "human" }),
            ),
            uses(&at(2), "t1", "Agent", json!({ "prompt": "the brief" })),
        ],
    );
    let lines = [
        user(&at(3), "own prompt"),
        uses(&at(4), "u1", "Skill", json!({ "skill": "x" })),
        uses(&at(5), "u2", "Skill", json!({ "skill": "x" })),
        uses(
            &at(6),
            "u3",
            "SubagentHandback",
            json!({ "message": "the report" }),
        ),
        result(&at(7), "u3"),
    ];
    let lines: Vec<String> = lines.iter().map(Value::to_string).collect();
    let partial = lines.join("\n") + "\n{\"type\":\"assistant\", partial";
    temp.raw("s1/subagents/agent-a.jsonl", &partial);
    temp.raw(
        "s1/subagents/agent-a.meta.json",
        r#"{"toolUseId":"t1","agentType":"claude","description":"A"}"#,
    );
    let b = "s1/subagents/agent-b.jsonl";
    temp.log(
        b,
        &[user(&at(8), "go"), uses(&at(9), "u4", "Bash", json!({}))],
    );

    let scan = temp.scan(js::now());
    let s = &scan.sessions[0];
    assert_eq!(s.title, "do the thing");
    assert_eq!(
        serde_json::to_value(&s.agents[0]).unwrap(),
        json!({ "id": "a", "description": "A", "agentType": "claude", "model": "m1", "effort": "low", "skills": ["x"],
            "tools": 3, "files": 0, "started": at(3), "ended": at(7), "status": "done" })
    );
    assert_eq!(s.agents[1].status, "running");
    let later = temp.scan(js::now() + 3.0 * MINUTE);
    assert_eq!(later.sessions[0].agents[1].status, "unknown");
    let detail = scan.detail("a", "").unwrap();
    assert_eq!(
        (detail.prompt(), detail.report()),
        ("the brief", "the report")
    );
    assert!(detail.files().is_empty());

    // The same scanner sees a changed file.
    let mut scanner = Scanner::default();
    scanner.scan(&temp.0, js::now(), &Live::new());
    temp.log(
        b,
        &[user(&at(8), "go"), says(&at(9), "end_turn", "all done")],
    );
    let scan = scanner.scan(&temp.0, js::now(), &Live::new());
    assert_eq!(scan.detail("b", "").unwrap().report(), "all done");
    assert_eq!(scan.sessions[0].agents[1].status, "done");
}

#[test]
fn a_scan_for_some_sessions_gives_them_as_a_full_one_does() {
    let temp = Temp::new();
    let at = "2026-01-01T00:00:00.000Z";
    temp.log("a.jsonl", &[user(at, "first")]);
    temp.log("b.jsonl", &[user(at, "second")]);
    temp.log("c.jsonl", &[user(at, "third")]);
    temp.log("b/subagents/agent-x.jsonl", &[user(at, "go")]);
    temp.log("c/subagents/agent-x.jsonl", &[user(at, "go")]);
    let now = js::now();
    let mut some = Scanner::only(["b".into(), "gone".into()].into());
    let some = some.scan(&temp.0, now, &Live::new());
    let all = temp.scan(now);
    assert_eq!((some.sessions.len(), all.sessions.len()), (1, 3));
    assert_eq!(json!(some.sessions[0]), json!(by_id(&all)["b"]));
}

#[test]
fn marks_questions_without_an_answer_as_waiting() {
    let temp = Temp::new();
    let now = js::parse_iso("2026-01-02T00:00:00.000Z");
    let ago = |minutes: f64| js::iso(now - minutes * MINUTE);
    let (at, old) = (ago(10.0), ago(25.0 * 60.0));
    let text = format!("Which\n one? {}", "x".repeat(200));
    let asks = |at: &str| {
        let input = json!({ "questions": [{ "question": text }] });
        uses(at, "q", "AskUserQuestion", input)
    };
    let go = || user(&at, "go");
    let human = json!({ "kind": "human" });
    temp.log("asks.jsonl", &[go(), asks(&at)]);
    let plan = json!({ "plan": "# Add a page\nsteps" });
    temp.log("plan.jsonl", &[go(), uses(&at, "p", "ExitPlanMode", plan)]);
    temp.log(
        "answered.jsonl",
        &[go(), asks(&at), result(&at, "q"), asks(&at)],
    );
    temp.log(
        "movedon.jsonl",
        &[
            go(),
            asks(&at),
            with(user(&at, "never mind"), "origin", human),
        ],
    );
    temp.log("slow.jsonl", &[go(), uses(&at, "b", "Bash", json!({}))]);
    temp.log("old.jsonl", &[go(), asks(&old)]);
    temp.log("s/subagents/agent-x.jsonl", &[go(), asks(&at)]);
    temp.log(
        "s2/subagents/agent-x.jsonl",
        &[user(&at, "other"), asks(&old)],
    );
    // Ten minutes after the last write: past the running window, still waiting.
    for file in ["asks", "plan", "answered", "movedon", "slow", "old"] {
        temp.set_time(&format!("{file}.jsonl"), now - 10.0 * MINUTE);
    }
    for session in ["s", "s2"] {
        let file = format!("{session}/subagents/agent-x.jsonl");
        temp.set_time(&file, now - 10.0 * MINUTE);
    }

    let scan = temp.scan(now);
    let by = by_id(&scan);
    assert_eq!(by.len(), 8);
    let expected = format!("Which one? {}", "x".repeat(109));
    assert!(by["asks"].waiting);
    assert_eq!(by["asks"].waiting_for, expected);
    assert_eq!(by["plan"].waiting_for, "Approve the plan: Add a page");
    for id in ["answered", "movedon", "slow", "old"] {
        assert_eq!((by[id].waiting, by[id].status), (false, "idle"), "{id}");
    }
    assert_eq!((by["s"].status, by["s"].waiting), ("waiting", false));
    assert_eq!(by["s"].waiting_for, "");
    assert_eq!(by["s"].agents[0].status, "waiting");
    assert_eq!(by["s"].agents[0].waiting_for.as_ref(), Some(&expected));
    assert_eq!(by["s2"].agents[0].status, "unknown");
    assert_eq!(by["s2"].agents[0].waiting_for, None);
    assert_eq!(scan.detail("x", "s").unwrap().prompt(), "go");
    assert_eq!(scan.detail("x", "s2").unwrap().prompt(), "other");
    assert!(scan.detail("x", "../nope").is_some());
    assert!(scan.exact("x", "../nope").is_none());
}

#[test]
fn takes_the_live_status_from_claude_agents_else_from_the_log() {
    let temp = Temp::new();
    let now = js::parse_iso("2026-01-10T00:00:00.000Z");
    let log = |id: &str, minutes: f64, asks: bool| {
        let at = js::iso(now - minutes * MINUTE);
        let question = json!({ "questions": [{ "question": "Which one?" }] });
        let mut lines = vec![user(&at, "go")];
        lines.extend(asks.then(|| uses(&at, "q", "AskUserQuestion", question)));
        temp.log(&format!("{id}.jsonl"), &lines);
        temp.set_time(&format!("{id}.jsonl"), now - minutes * MINUTE);
    };
    log("popup", 10.0, false);
    log("permit", 60.0 * 48.0, false); // too old to be listed, were it not waiting
    for id in ["asked", "answered", "idle", "unlisted"] {
        log(id, 10.0, true);
    }
    log("working", 10.0, false);

    let live: Live = [
        ("popup", "waiting", "input needed"),
        ("permit", "waiting", "permission prompt"),
        ("asked", "waiting", "input needed"),
        ("answered", "busy", ""),
        ("working", "busy", ""),
        ("idle", "idle", ""),
    ]
    .into_iter()
    .map(|(id, status, waiting_for)| {
        let open = Open {
            status: status.into(),
            waiting_for: waiting_for.into(),
            pids: Vec::new(),
        };
        (id.to_string(), open)
    })
    .collect();
    let scan = Scanner::default().scan(&temp.0, now, &live);
    let by = by_id(&scan);
    assert_eq!(by.len(), 7);
    for (id, status, waiting_for) in [
        ("popup", "waiting", "Waiting for your answer"),
        ("permit", "waiting", "Waiting for permission"),
        ("asked", "waiting", "Which one?"),
        ("answered", "active", ""),
        ("working", "active", ""),
        ("idle", "waiting", "Which one?"),
        ("unlisted", "waiting", "Which one?"),
    ] {
        let s = by[id];
        assert_eq!(
            (s.status, s.waiting, &*s.waiting_for),
            (status, status == "waiting", waiting_for),
            "{id}"
        );
    }
    let scan = temp.scan(now);
    let by = by_id(&scan);
    assert_eq!(by["popup"].status, "idle");
    assert!(!by.contains_key("permit"));
}

#[test]
fn lists_recent_sessions_with_a_status_newest_activity_first() {
    let temp = Temp::new();
    let now = js::parse_iso("2026-01-10T00:00:00.000Z");
    let log = |file: &str, minutes: f64, text: &str| {
        temp.log(file, &[user(&js::iso(now - 48.0 * 60.0 * MINUTE), text)]);
        temp.set_time(file, now - minutes * MINUTE);
    };
    log("fresh.jsonl", 1.0, "go");
    log("quiet.jsonl", 10.0, "go");
    log("busyagent.jsonl", 60.0, "go");
    log("busyagent/subagents/agent-a.jsonl", 0.5, "go");
    log("oldagents.jsonl", 60.0 * 48.0, "go");
    log("oldagents/subagents/agent-a.jsonl", 60.0 * 30.0, "go");
    log("stale.jsonl", 60.0 * 25.0, "go");
    log("empty.jsonl", 1.0, "<command-name>/clear</command-name>");
    log("agent-loose.jsonl", 1.0, "go");

    let scan = temp.scan(now);
    let found: Vec<_> = scan.sessions.iter().map(|s| (&*s.id, s.status)).collect();
    assert_eq!(
        found,
        [
            ("busyagent", "active"),
            ("fresh", "active"),
            ("quiet", "idle"),
            ("oldagents", "idle")
        ]
    );
    assert_eq!(scan.sessions[0].last_activity, js::iso(now - 0.5 * MINUTE));
    assert!(scan.sessions[1].agents.is_empty());
}

#[test]
fn links_a_handed_off_session_to_its_parent() {
    let temp = Temp::new();
    let at = js::iso(js::now());
    let log = |id: &str, text: &str| temp.log(&format!("{id}.jsonl"), &[user(&at, text)]);
    log(
        "typed",
        "Continued from: abc-123\r\nTopic: fix the map\nGoal: x",
    );
    log(
        "pasted",
        "<pasted_content id=\"1\">\nContinued from: abc-123\n\nTopic: pasted\n</pasted_content id=\"1\">",
    );
    log("mention", "why does it say Continued from: abc-123");
    log("self", "Continued from: self\nloop");
    let scan = temp.scan(js::now());
    let by = by_id(&scan);
    for (id, parent, title) in [
        ("typed", Some("abc-123"), "Topic: fix the map"),
        ("pasted", Some("abc-123"), "Topic: pasted"),
        ("mention", None, "why does it say Continued from: abc-123"),
        ("self", None, "loop"),
    ] {
        assert_eq!((by[id].parent.as_deref(), &*by[id].title), (parent, title));
    }
}

#[test]
fn gives_the_request_the_last_answer_and_the_open_question() {
    let temp = Temp::new();
    let at = js::iso(js::now());
    let long = format!("Which one? {}", "x".repeat(200));
    let ask = |questions: Value| {
        uses(
            &at,
            "q",
            "AskUserQuestion",
            json!({ "questions": questions }),
        )
    };
    let mut notice = says(&at, "stop_sequence", "You have hit your limit");
    notice["message"]["model"] = json!("<synthetic>");
    temp.log(
        "asks.jsonl",
        &[
            user(&at, "<pasted_content id=\"1\">\nline one\n\nline two\n</pasted_content id=\"1\">"),
            says(&at, "end_turn", "first"),
            user(&at, "more"),
            says(&at, "end_turn", "the answer"),
            notice,
            says(&at, "tool_use", "looking"),
            ask(json!([{ "question": long, "options": [{ "label": "A", "description": "the first" }, { "label": "B" }] }, { "question": "Second?" }])),
        ],
    );
    let free = ask(json!([{ "question": "Free text?" }]));
    temp.log("bare.jsonl", &[user(&at, "y".repeat(30_000)), free]);
    let plan = uses(&at, "p", "ExitPlanMode", json!({ "plan": "x" }));
    temp.log("plan.jsonl", &[user(&at, "go"), plan]);
    let done = ask(json!([{ "question": "Done?" }]));
    temp.log("answered.jsonl", &[user(&at, "go"), done, result(&at, "q")]);

    let scan = temp.scan(js::now());
    let chat = |id| serde_json::to_value(scan.chat(id)).unwrap();
    assert_eq!(
        chat("asks"),
        json!({ "request": "line one\n\nline two", "result": "the answer",
            "question": { "text": long, "options": [{ "label": "A", "description": "the first" }, { "label": "B", "description": "" }] } })
    );
    assert_eq!(chat("bare")["request"].as_str().unwrap().len(), 20_000);
    assert_eq!(
        chat("bare")["question"],
        json!({ "text": "Free text?", "options": [] })
    );
    assert_eq!(chat("plan")["question"], Value::Null);
    assert_eq!(
        chat("answered"),
        json!({ "request": "go", "result": "", "question": null })
    );
    assert_eq!(chat("nope"), Value::Null);
}

#[test]
fn marks_a_session_whose_last_answer_ends_with_a_question_as_waiting() {
    let temp = Temp::new();
    let now = js::now();
    let at = js::iso(now - 1000.0);
    let log = |id: &str, more: &[Value]| {
        let mut lines = vec![user(&at, "go")];
        lines.extend_from_slice(more);
        temp.log(&format!("{id}.jsonl"), &lines);
    };
    let end = |text: &str| says(&at, "end_turn", text);
    log("asks", &[end("Done.\n\nShall I continue?\n\n")]);
    log("marks", &[end("**(Deploy \"now\"?)**")]);
    log("wide", &[end("続けますか？」")]);
    log("earlier", &[end("Why? Because.\nAll done.")]);
    log("middle", &[end("Is it ok?\nI assumed yes")]);
    log("replied", &[end("Continue?"), user(&at, "yes")]);
    log(
        "working",
        &[end("Continue?"), says(&at, "tool_use", "looking")],
    );
    log(
        "meta",
        &[
            end("Continue?"),
            with(user(&at, "noise"), "isMeta", json!(true)),
        ],
    );
    log(
        "side",
        &[
            end("Done."),
            with(end("Which?"), "isSidechain", json!(true)),
        ],
    );

    let scan = temp.scan(now);
    let mut waiting: Vec<_> = scan
        .sessions
        .iter()
        .filter(|s| s.waiting)
        .map(|s| &*s.id)
        .collect();
    waiting.sort();
    assert_eq!(waiting, ["asks", "marks", "meta", "wide"]);
    let by = by_id(&scan);
    assert_eq!(by["asks"].status, "waiting");
    assert_eq!(
        by["asks"].waiting_for,
        "Asked a question: Shall I continue?"
    );
    assert_eq!(
        serde_json::to_value(by["asks"]).unwrap()["plainQuestion"],
        true
    );
    assert_eq!(
        serde_json::to_value(by["replied"])
            .unwrap()
            .get("plainQuestion"),
        None
    );

    let busy = Open {
        status: "busy".into(),
        waiting_for: String::new(),
        pids: Vec::new(),
    };
    let scan = Scanner::default().scan(&temp.0, now, &Live::from([("asks".into(), busy)]));
    let asks = by_id(&scan)["asks"];
    assert_eq!((asks.waiting, asks.status), (false, "active"));
    let later = temp.scan(now + 25.0 * 60.0 * MINUTE);
    assert!(!later.sessions.iter().any(|s| s.waiting));
}

#[test]
fn tells_when_the_main_chat_works_and_when_it_reads_a_report() {
    let temp = Temp::new();
    let now = js::now();
    let at = js::iso(now - 1000.0);
    let api = || json!({ "type": "api-request", "timestamp": "2099-01-01T00:00:00.000Z" });
    let from = |kind: &str| with(user(&at, "report"), "origin", json!({ "kind": kind }));
    let peer = || with(from("peer"), "isMeta", json!(true));
    let task = || from("task-notification");
    let side = |line| with(line, "isSidechain", json!(true));
    let tool = || says(&at, "tool_use", "x");
    let end = || says(&at, "end_turn", "x");
    let stop = || {
        let text = "[Request interrupted by user for tool use]";
        json!({ "type": "user", "timestamp": at, "message": { "content": [{ "type": "text", "text": text }] } })
    };
    let next = || user(&at, "next");
    let limit = json!({ "type": "assistant", "timestamp": at, "message": { "model": "<synthetic>", "stop_reason": "stop_sequence", "content": [] } });
    let popup = json!({ "type": "assistant", "timestamp": at, "message": { "stop_reason": "tool_use", "content": [{ "type": "tool_use", "id": "q", "name": "AskUserQuestion", "input": {} }] } });
    let cases = [
        ("asked", "working", vec![api()]),
        ("tools", "working", vec![api(), tool(), side(end())]),
        ("ended", "", vec![api(), end()]),
        ("limit", "", vec![api(), limit]),
        ("stopped", "", vec![api(), tool(), stop()]),
        ("popup", "", vec![api(), popup]),
        ("side", "", vec![api(), end(), side(api())]),
        (
            "peer",
            "report",
            vec![api(), end(), peer(), api(), tool(), api()],
        ),
        ("task", "report", vec![api(), end(), task(), api()]),
        // The turn was the user's.
        ("during", "working", vec![api(), peer(), api()]),
        // Starts no turn.
        ("late", "", vec![api(), end(), task()]),
        (
            "typed",
            "working",
            vec![api(), end(), task(), next(), api()],
        ),
        (
            "after",
            "working",
            vec![peer(), api(), stop(), next(), api()],
        ),
    ];
    for (id, _, more) in &cases {
        temp.log(
            &format!("{id}.jsonl"),
            &[&[user(&at, "go")], &more[..]].concat(),
        );
    }
    let state = |scan: &Scan, id: &str| {
        let s = serde_json::to_value(by_id(scan)[id]).unwrap();
        match (s.get("mainWorking"), s.get("readingReport")) {
            (Some(_), Some(_)) => "report",
            (Some(_), None) => "working",
            _ => "",
        }
    };
    let scan = temp.scan(now);
    for (id, expected, _) in &cases {
        assert_eq!(state(&scan, id), *expected, "{id}");
    }
    assert_eq!(by_id(&scan)["asked"].ended, Some(Some(at.clone())));

    // A quiet log counts only while Claude Code says the session is busy, and busy alone is not enough.
    let later = now + 3.0 * MINUTE;
    let scan = temp.scan(later);
    assert!(!scan.sessions.iter().any(|s| s.main_working));
    let busy = |id: &str| {
        let open = Open {
            status: "busy".into(),
            waiting_for: String::new(),
            pids: Vec::new(),
        };
        (id.to_string(), open)
    };
    let live = Live::from([busy("asked"), busy("ended")]);
    let scan = Scanner::default().scan(&temp.0, later, &live);
    assert_eq!(
        (state(&scan, "asked"), state(&scan, "ended")),
        ("working", "")
    );
}

#[test]
fn builds_a_resume_command_with_a_plain_id() {
    let claude = |id: &str, cwd| resume_command("claude", id, cwd);
    #[cfg(windows)]
    {
        assert_eq!(
            claude("abc-123", Some(r"C:\My Code\app")).unwrap(),
            r"Set-Location -LiteralPath 'C:\My Code\app'; claude --resume abc-123"
        );
        assert_eq!(
            resume_command("opencode", "ses_A1", Some(r"C:\a")).unwrap(),
            r"Set-Location -LiteralPath 'C:\a'; opencode --session ses_A1"
        );
    }
    assert_eq!(claude("abc", None).unwrap(), "claude --resume abc");
    for id in [
        "",
        "-x",
        "a b",
        "a'b",
        "a;b",
        "a$(b)",
        "a\n",
        &"a".repeat(129),
    ] {
        assert_eq!(claude(id, None), None, "{id:?}");
    }
}

#[cfg(unix)]
#[test]
fn the_copied_folder_stays_text_in_sh() {
    let temp = Temp::new();
    let dir = temp.0.join(r"a\'b $(echo bad); echo wrong");
    fs::create_dir(&dir).unwrap();
    let line = resume_command("opencode", "ses_1", dir.to_str()).unwrap();
    let out = Command::new("/bin/sh")
        .args(["-c", &format!("opencode() {{ pwd; echo \"$@\"; }}; {line}")])
        .output()
        .unwrap();
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8(out.stdout).unwrap(),
        format!("{}\n--session ses_1\n", dir.display())
    );
    assert_eq!(resume_command("claude", "abc", Some("/a\nb")), None);
}

#[cfg(windows)]
#[test]
fn the_copied_folder_stays_text_in_windows_powershell() {
    let dir = "C:\\a'b‘c’d‚e‛f $x `n; (g)";
    let line = resume_command("claude", "abc", Some(dir)).unwrap();
    // The two commands are replaced, so nothing changes folder or starts claude.
    let script = format!(
        "[Console]::OutputEncoding = [Text.Encoding]::UTF8; function Set-Location {{ param([string]$LiteralPath) $LiteralPath }}; function claude {{ $args -join ' ' }}; {line}"
    );
    // Windows PowerShell reads a script file as UTF-8 only with a byte order mark.
    let temp = Temp::new();
    let file = temp.0.join("line.ps1");
    fs::write(&file, format!("\u{feff}{script}")).unwrap();
    let out = Command::new("powershell.exe")
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
        .arg(&file)
        .output()
        .unwrap();
    let out = String::from_utf8(out.stdout).unwrap();
    let lines: Vec<_> = out.trim_start_matches('\u{feff}').trim().lines().collect();
    assert_eq!(lines, [dir, "--resume abc"]);
}

#[test]
fn keeps_a_line_that_was_cut_inside_a_surrogate_pair() {
    let temp = Temp::new();
    let at = js::iso(js::now());
    temp.raw(
        "s.jsonl",
        &format!(r#"{{"type":"user","timestamp":"{at}","message":{{"content":"a \\ud83d \ud83d\ude00 cut \ud83d"}}}}"#),
    );
    assert_eq!(
        temp.scan(js::now()).sessions[0].title,
        "a \\ud83d 😀 cut \u{fffd}"
    );
}

#[cfg(windows)]
#[test]
fn reads_git_bash_paths() {
    assert_eq!(native("/f/dir/x"), r"F:\dir\x");
    assert_eq!(native("/f"), r"F:\");
    assert_eq!(native("/foo/x"), r"\foo\x");
    assert!(folder(std::path::Path::new("relative").to_str().unwrap()).is_none());
}

#[test]
fn counts_tokens_once_a_message_and_lists_the_skills() {
    let temp = Temp::new();
    let at = |s: u8| format!("2026-01-01T00:00:{s:02}.000Z");
    let used = |a: u64, b: u64, c: u64, d: u64| json!({ "input_tokens": a, "output_tokens": b, "cache_creation_input_tokens": c, "cache_read_input_tokens": d });
    let answer = |s: u8, id: &str, usage: Value, block: Value| json!({ "type": "assistant", "timestamp": at(s), "message": { "id": id, "content": [block], "usage": usage } });
    let skill = |id: &str, name: &str| json!({ "type": "tool_use", "id": id, "name": "Skill", "input": { "skill": name } });
    let text = json!({ "type": "text", "text": "ok" });
    let command = |s: u8, uuid: &str, name: &str| {
        let text = format!(
            "<command-message>{name}</command-message>\n<command-name>/{name}</command-name>"
        );
        with(user(&at(s), text), "uuid", json!(uuid))
    };
    // The first message is logged on two lines, one per block, with the same usage.
    let first = [
        answer(2, "msg1", used(1, 2, 3, 4), text.clone()),
        answer(2, "msg1", used(1, 2, 3, 4), skill("t1", "dev-verify")),
    ];
    temp.log(
        "s1.jsonl",
        &[
            command(0, "c0", "clear"),
            with(user(&at(1), "go"), "origin", json!({ "kind": "human" })),
            first[0].clone(),
            first[1].clone(),
            answer(3, "msg2", used(10, 20, 30, 40), skill("t2", "dev-verify")),
            answer(3, "msg2", used(10, 20, 30, 40), skill("t3", "nope")),
            user(
                &at(4),
                json!([{ "type": "tool_result", "tool_use_id": "t3", "is_error": true }]),
            ),
            command(5, "c1", "browse"),
            with(
                user(
                    &at(5),
                    json!([{ "type": "text", "text": "Base directory for this skill: x" }]),
                ),
                "isMeta",
                json!(true),
            ),
            command(6, "c2", "compact"),
            user(
                &at(7),
                "<local-command-stdout>Compacted</local-command-stdout>",
            ),
        ],
    );
    // A forked sub-agent: it repeats the first message of the main chat.
    temp.log(
        "s1/subagents/agent-a.jsonl",
        &[
            user(&at(8), "brief"),
            first[0].clone(),
            first[1].clone(),
            answer(9, "msg3", used(5, 6, 0, 0), skill("t4", "browse")),
        ],
    );
    temp.log(
        "s1/subagents/agent-b.jsonl",
        &[
            user(&at(10), "brief"),
            says(&at(11), "end_turn", "no usage"),
        ],
    );

    let scan = temp.scan(js::now());
    let session = serde_json::to_value(&scan.sessions[0]).unwrap();
    assert_eq!(
        session["mainUsage"],
        json!({ "input": 11, "output": 22, "cacheWrite": 33, "cacheRead": 44 })
    );
    assert_eq!(
        session["agents"][0]["usage"],
        json!({ "input": 5, "output": 6, "cacheWrite": 0, "cacheRead": 0 })
    );
    assert!(session["agents"][1].get("usage").is_none());
    assert_eq!(
        serde_json::to_value(&scan.refs("s1").unwrap().skills).unwrap(),
        json!([
            { "skill": "dev-verify", "agent": null, "at": at(2), "via": "tool" },
            { "skill": "dev-verify", "agent": null, "at": at(3), "via": "tool" },
            { "skill": "browse", "agent": null, "at": at(5), "via": "command" },
            { "skill": "browse", "agent": "a", "at": at(9), "via": "tool" },
        ])
    );
}

fn holds(at: &str, id: &str, model: &str, input: u64, read: u64) -> Value {
    json!({ "type": "assistant", "timestamp": at, "message": { "id": id, "model": model, "stop_reason": "tool_use", "content": [],
        "usage": { "input_tokens": input, "cache_creation_input_tokens": 10, "cache_read_input_tokens": read, "output_tokens": 7 } } })
}

#[test]
fn tells_the_context_of_the_last_request_and_forgets_it_after_a_compaction() {
    let temp = Temp::new();
    let at = "2026-01-01T00:00:01.000Z";
    let model = "claude-opus-5-6";
    let mut lines = vec![
        with(user(at, "go"), "origin", json!({ "kind": "human" })),
        holds(at, "m1", model, 100, 50_000),
        // The same message on two lines, as Claude Code writes it.
        holds(at, "m2", model, 200, 83_790),
        holds(at, "m2", model, 200, 83_790),
        with(holds(at, "s", model, 1, 1), "isSidechain", json!(true)),
    ];
    temp.log("s1.jsonl", &lines);
    temp.log(
        "s1/subagents/agent-a.jsonl",
        &[user(at, "x"), holds(at, "k", "odd-model", 1, 0)],
    );
    let scan = temp.scan(js::now());
    let s = &scan.sessions[0];
    let context = s.main_context.clone().unwrap();
    assert_eq!((context.used, context.max), (Some(84_000), Some(1_000_000)));
    assert_eq!(
        s.main_usage.unwrap().cache_read,
        133_790,
        "the total adds up"
    );
    let other = s.agents[0].context.clone().unwrap();
    assert_eq!((other.used, other.max), (Some(11), None));
    assert!(other.note.is_some());

    lines.push(with(
        user(at, "This session is being continued"),
        "isCompactSummary",
        json!(true),
    ));
    temp.log("s1.jsonl", &lines);
    let context = temp.scan(js::now()).sessions[0]
        .main_context
        .clone()
        .unwrap();
    assert_eq!((context.used, context.max), (None, Some(1_000_000)));
    lines.push(holds(at, "m3", model, 5, 60_000));
    temp.log("s1.jsonl", &lines);
    let context = temp.scan(js::now()).sessions[0]
        .main_context
        .clone()
        .unwrap();
    assert_eq!(context.used, Some(60_015));
}

#[test]
fn gives_the_steps_of_a_log_newest_first_as_it_grows() {
    use crate::history::{Ask, PAGE};
    let temp = Temp::new();
    let at = |s: u8| format!("2026-01-01T00:00:{s:02}.000Z");
    let file = temp.0.join("proj/s1.jsonl");
    let mut lines = vec![
        user(&at(1), "typed"),
        says(&at(2), "tool_use", "I look"),
        uses(
            &at(3),
            "t1",
            "Bash",
            json!({ "command": "npm test", "description": "Run" }),
        ),
        with(
            uses(&at(3), "side", "Read", json!({})),
            "isSidechain",
            json!(true),
        ),
        user(
            &at(4),
            json!([{ "type": "tool_result", "tool_use_id": "t1", "is_error": true, "content": [{ "type": "text", "text": "<b>1 failed</b>" }, { "type": "image" }] }]),
        ),
        says(&at(2), "tool_use", "I look"),
        uses(&at(5), "t2", "Read", json!({ "file_path": "C:\\a.txt" })),
    ];
    temp.log("s1.jsonl", &lines);
    let mut logs = Histories::default();
    let mut page = |chat: &str, ask: &Ask| logs.page(&file, true, chat, ask);
    let short = |p: &crate::history::Page| -> Vec<String> {
        let of = |s: &crate::history::Step| {
            format!(
                "{} {} {}",
                s.tool.as_deref().unwrap_or("-"),
                s.text,
                s.status
            )
        };
        p.steps.iter().map(of).collect()
    };
    let now = page("running", &Ask::default()).unwrap();
    assert_eq!(
        short(&now),
        [
            "Read C:\\a.txt running",
            "Bash npm test failed",
            "- I look "
        ]
    );
    assert_eq!((now.more, now.total), (false, Some(3)));
    assert_eq!(now.steps[1].end, Some(at(4)));
    assert_eq!(
        page("done", &Ask::default()).unwrap().steps[0].status,
        "none"
    );

    // The end of the last line is not written yet.
    let text = |lines: &[Value]| lines.iter().map(|l| format!("{l}\n")).collect::<String>();
    lines.push(result(&at(6), "t2"));
    let all = text(&lines);
    temp.raw("s1.jsonl", &all[..all.len() - 9]);
    assert_eq!(
        page("running", &Ask::default()).unwrap().steps[0].status,
        "running"
    );
    temp.raw("s1.jsonl", &all);
    assert_eq!(
        page("running", &Ask::default()).unwrap().steps[0].status,
        "ok"
    );

    for i in 0..40 {
        lines.push(uses(
            &at(7),
            &format!("n{i}"),
            "Grep",
            json!({ "pattern": format!("p{i}") }),
        ));
    }
    temp.raw("s1.jsonl", &text(&lines));
    let ask = |before: Option<&str>, through: Option<&str>| Ask {
        before: before.map(Into::into),
        through: through.map(Into::into),
    };
    let first = page("", &Ask::default()).unwrap();
    assert_eq!(
        (first.steps.len(), first.more, first.total),
        (PAGE, true, Some(43))
    );
    let next = page("", &ask(Some(&first.steps[PAGE - 1].id), None)).unwrap();
    assert_eq!(next.steps[0].text, "p29");
    assert_eq!(page("", &ask(None, Some("20"))).unwrap().steps.len(), 23);
    assert!(!page("", &ask(Some("2"), None)).unwrap().more);
    assert!(page("", &ask(Some("x"), None)).is_none());

    let one = logs.detail(&file, true, "1").unwrap();
    assert_eq!(
        (&*one.input, &*one.output),
        (
            "command: npm test\ndescription: Run",
            "<b>1 failed</b>\n[image]"
        )
    );
    assert_eq!(logs.detail(&file, true, "0").unwrap().output, "I look");
    assert!(logs.detail(&file, true, "999").is_none());
    // Another, shorter log in its place.
    temp.log("s1.jsonl", &[says(&at(1), "end_turn", "new")]);
    assert_eq!(
        logs.page(&file, true, "", &Ask::default()).unwrap().total,
        Some(1)
    );

    temp.log(
        "s1/subagents/agent-a.jsonl",
        &[
            user(&at(1), "x"),
            with(
                uses(&at(2), "k", "Read", json!({})),
                "isSidechain",
                json!(true),
            ),
        ],
    );
    let scan = temp.scan(js::now());
    let log = scan.log("s1", "a").unwrap();
    assert_eq!((log.main, log.status), (false, "running"));
    assert_eq!(
        logs.page(&log.file, log.main, log.status, &Ask::default())
            .unwrap()
            .steps[0]
            .status,
        "running"
    );
    assert!(scan.log("s1", "").unwrap().main);
    assert!(scan.log("s1", "b").is_none() && scan.log("s2", "").is_none());
}

#[test]
fn lists_a_session_copied_to_two_folders_once() {
    let now = js::now();
    let at = "2026-01-01T00:00:00.000Z";
    // The folders are read by name, so each is the newer one in turn.
    for (new, old) in [(".", "../other"), ("../other", ".")] {
        let temp = Temp::new();
        for (folder, text, age) in [(new, "new", 1.0), (old, "old", 5.0)] {
            let main = format!("{folder}/s.jsonl");
            let agent = format!("{folder}/s/subagents/agent-a.jsonl");
            temp.log(&main, &[user(at, text)]);
            temp.log(&agent, &[user(at, text), says(at, "end_turn", text)]);
            temp.set_time(&main, now - age * MINUTE);
            temp.set_time(&agent, now - age * MINUTE);
        }
        let scan = temp.scan(now);
        assert_eq!(scan.sessions.len(), 1);
        assert_eq!(scan.sessions[0].title, "new");
        assert_eq!(scan.chat("s").unwrap().request, "new");
        assert_eq!(scan.detail("a", "").unwrap().report(), "new");
        assert_eq!(scan.exact("a", "s").unwrap().report(), "new");
        let file = scan.log("s", "").unwrap().file;
        assert!(!fs::read_to_string(file).unwrap().contains("old"));
    }
}

//! The skills tests of test.js, plus the endpoints and sync in temporary folders.

use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
};

use axum::{
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use serde_json::{Value, json};
use skills::{Evidence, SkillSync, areas_of, frontmatter, source_of, usage, written_by};
use tower::ServiceExt;

/// A new folder under the system temp folder, deleted on drop.
struct Temp(PathBuf);

impl Temp {
    fn new(name: &str) -> Temp {
        let dir = std::env::temp_dir().join(format!("skills-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Temp(dir)
    }
    fn put(&self, relative: &str, text: &str) -> PathBuf {
        let file = self.path(relative);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, text).unwrap();
        file
    }
    fn path(&self, relative: &str) -> PathBuf {
        let mut path = self.0.clone();
        path.extend(relative.split('/'));
        path
    }
    fn skill(&self, folder: &str, name: &str, description: &str) {
        self.put(
            &format!("{folder}/SKILL.md"),
            &format!("---\nname: {name}\ndescription: {description}\n---\n"),
        );
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn reads_inline_quoted_and_folded_descriptions() {
    let description = |text: &str| frontmatter(text).description;
    assert_eq!(
        description("---\nname: a\ndescription: Does A: well\n---"),
        "Does A: well"
    );
    assert_eq!(
        description("---\nname: a\ndescription: \"Quoted\"\n---"),
        "Quoted"
    );
    assert_eq!(
        description("---\r\ndescription: >\r\n  One\r\n  two\r\nname: b\r\n---"),
        "One two"
    );
    assert_eq!(
        description("---\ndescription:\n  Wrapped\n  text\n---"),
        "Wrapped text"
    );
    assert_eq!(frontmatter("no frontmatter").name, "");
}

#[test]
fn guesses_the_work_area() {
    assert_eq!(areas_of("animate", "Build an animation"), ["FE"]);
    assert_eq!(areas_of("x", "React Native lists"), ["Mobile"]);
    assert_eq!(
        areas_of("x", "React lists, React Native too"),
        ["FE", "Mobile"]
    );
    assert_eq!(areas_of("retro", "Weekly retrospective"), ["General"]);
}

#[test]
fn names_the_source_from_evidence_third_parties_first() {
    let evidence = Evidence {
        lock: json!({ "locked": { "source": "a/b" } })
            .as_object()
            .unwrap()
            .clone(),
        shipped: HashMap::from([("copied".into(), "plugin: p".into())]),
        written: HashSet::from(["mine".into(), "locked".into()]),
        ..Default::default()
    };
    let source = |folder: &str, text: &str| source_of(folder, "", text, &evidence);
    assert_eq!(source("mine", "own text"), "yours");
    assert_eq!(source("locked", "own text"), "a/b");
    assert_eq!(source("mine", "copied\r\n"), "plugin: p");
    assert_eq!(
        source("alias", "run ~/.claude/skills/gstack/bin/start"),
        "gstack"
    );
    assert_eq!(source("someone-elses", "own text"), "unknown");
}

#[test]
fn finds_skills_written_by_a_session() {
    let write = json!({ "file_path": "C:\\u\\.claude\\skills\\new-one\\SKILL.md" });
    assert_eq!(written_by("Write", &write), ["new-one"]);
    for end in ["\n", "\r\n"] {
        let command = format!(
            "cat > ~/.claude/skills/$1/SKILL.md <<EOF{end}---{end}name: piped{end}---{end}EOF"
        );
        assert_eq!(
            written_by("Bash", &json!({ "command": command })),
            ["piped"]
        );
    }
    assert!(
        written_by(
            "Bash",
            &json!({ "command": "cat ~/.claude/skills/x/SKILL.md" })
        )
        .is_empty()
    );
    assert!(
        written_by(
            "Edit",
            &json!({ "file_path": "/h/.claude/skills/theirs/SKILL.md" })
        )
        .is_empty()
    );
}

#[test]
fn counts_skill_calls_again_when_a_log_changes() {
    let root = Temp::new("usage");
    let call = |skill: &str| {
        let line = json!({ "type": "assistant", "message": { "content": [{ "type": "tool_use", "name": "Skill", "input": { "skill": skill } }] } });
        format!("{line}\n")
    };
    let file = root.put("a.jsonl", &call("one"));
    let one = HashMap::from([("one".to_string(), 1)]);
    assert_eq!(usage(&root.0).counts, one);
    assert_eq!(usage(&root.0).counts, one);
    fs::write(&file, call("one") + &call("two")).unwrap();
    assert_eq!(
        usage(&root.0).counts,
        HashMap::from([("one".into(), 1), ("two".into(), 1)])
    );
    // Typed commands, and a line with a cut emoji that JSON.parse accepts.
    root.put(
        "p/b.jsonl",
        concat!(
            r#"{"type":"user","message":{"content":"<command-name>/one</command-name>"}}"#,
            "\n",
            r#"{"type":"user","message":{"content":"<command-name>/one</command-name> \ud83d"}}"#,
            "\n",
            r#"{"type":"user","message":{"content":"see <command-name>/one</command-name>"}}"#,
            "\n",
        ),
    );
    assert_eq!(usage(&root.0).counts["one"], 3);
}

async fn get(app: &axum::Router, url: &str, host: &str) -> (StatusCode, String, String) {
    let request = Request::builder()
        .uri(url)
        .header("host", host)
        .body(Body::empty())
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let kind = response
        .headers()
        .get("content-type")
        .map_or("", |v| v.to_str().unwrap())
        .to_string();
    let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    (status, kind, String::from_utf8(body.to_vec()).unwrap())
}

#[tokio::test]
async fn lists_skills_and_serves_only_listed_files() {
    let home = Temp::new("server");
    home.skill(".claude/skills/dev-b", "b", "Deploy it");
    home.skill(".agents/skills/dev-a", "a", "text");
    let app = skills::router_for(home.0.clone());
    let host = "127.0.0.1:4321";

    assert_eq!(
        get(&app, "/api/skill?id=0", host).await.0,
        StatusCode::NOT_FOUND
    );
    let (status, kind, body) = get(&app, "/api/skills", host).await;
    assert_eq!(
        (status, kind.as_str()),
        (StatusCode::OK, "application/json; charset=utf-8")
    );
    assert_eq!(
        body,
        concat!(
            r#"[{"id":0,"name":"a","description":"text","source":"yours","uses":0,"areas":["General"],"tools":["Codex","Cursor","opencode"]},"#,
            r#"{"id":1,"name":"b","description":"Deploy it","source":"yours","uses":0,"areas":["Infra"],"tools":["Claude Code","Cursor","opencode"]}]"#
        )
    );
    let (status, kind, body) = get(&app, "/api/skill?id=1", "localhost:4321").await;
    assert_eq!(
        (status, kind.as_str()),
        (StatusCode::OK, "text/plain; charset=utf-8")
    );
    assert!(body.contains("name: b"));
    for id in [
        "",
        "?id=2",
        "?id=01",
        "?id=%2B1",
        "?id=-1",
        "?id=length",
        "?id=../x",
    ] {
        assert_eq!(
            get(&app, &format!("/api/skill{id}"), host).await.0,
            StatusCode::NOT_FOUND,
            "{id}"
        );
    }
    for host in [
        "evil.example",
        "evil.example:4321",
        "127.0.0.1",
        "127.0.0.1.evil.example:4321",
    ] {
        assert_eq!(
            get(&app, "/api/skills", host).await.0,
            StatusCode::FORBIDDEN,
            "{host}"
        );
    }
}

#[test]
fn previews_applies_and_removes_links_without_touching_real_folders() {
    let home = Temp::new("sync");
    home.skill(".claude/skills/one", "one", "x");
    home.skill(".agents/skills/two", "two words", "x");
    // A real copy that drifted.
    home.skill(".kiro/skills/one", "one", "changed");
    let manifest = home.path("links.json");
    let sync = SkillSync {
        home: home.0.clone(),
        manifest: manifest.clone(),
    };

    let preview = sync.preview().unwrap();
    let expected = vec![
        (".claude/skills", 1),
        (".agents/skills", 1),
        (".kiro/skills", 1),
        (".gemini/skills", 2),
    ];
    assert_eq!(preview.folders, expected);
    assert_eq!(preview.differs, [home.path(".kiro/skills/one")]);
    assert!(!manifest.exists() && !home.path(".gemini").exists());

    assert_eq!(sync.apply().unwrap().folders, expected);
    let link = home.path(".claude/skills/two-words");
    assert!(
        fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert!(link.join("SKILL.md").is_file());
    let made: Vec<String> = serde_json::from_slice(&fs::read(&manifest).unwrap()).unwrap();
    assert_eq!(made.len(), 5);
    assert!(fs::read_to_string(&manifest).unwrap().starts_with("[\n \""));
    assert!(sync.apply().unwrap().folders.iter().all(|f| f.1 == 0));

    // A real folder that took a link's place stays.
    let replaced = home.path(".gemini/skills/one");
    fs::remove_dir(&replaced).unwrap();
    home.skill(".gemini/skills/one", "one", "kept");
    // So does a real folder someone added to the list.
    let mut listed: Vec<Value> = made.iter().map(|m| json!(m)).collect();
    listed.push(json!(home.path(".claude/skills/one")));
    fs::write(&manifest, serde_json::to_vec(&listed).unwrap()).unwrap();

    assert_eq!(sync.remove().unwrap(), 6);
    assert!(replaced.join("SKILL.md").is_file());
    assert!(home.path(".claude/skills/one/SKILL.md").is_file());
    assert!(home.path(".agents/skills/two/SKILL.md").is_file());
    assert!(!Path::new(&link).exists() && fs::symlink_metadata(&link).is_err());
    assert!(!manifest.exists());
}

#[test]
fn does_not_link_over_an_existing_path_or_read_a_bad_manifest() {
    let home = Temp::new("taken");
    home.skill(".claude/skills/one", "One", "x");
    // Differs only in case, so the name looks free but the path exists.
    fs::create_dir_all(home.path(".gemini/skills/one")).unwrap();
    let sync = SkillSync {
        home: home.0.clone(),
        manifest: home.path("links.json"),
    };
    if cfg!(windows) {
        assert!(sync.apply().is_err());
        assert!(
            fs::symlink_metadata(home.path(".gemini/skills/one"))
                .unwrap()
                .is_dir()
        );
    }
    home.put("links.json", "not json");
    assert!(sync.apply().is_err() && sync.remove().is_err() && sync.preview().is_err());
}

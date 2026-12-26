//! Read-only inventory of the agent skills on this machine.

use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{LazyLock, Mutex},
    time::SystemTime,
};

use icu_collator::{Collator, options::CollatorOptions};
use regex::Regex;
use serde::Serialize;
use serde_json::{Map, Value};

/// A regular expression that is compiled once.
macro_rules! re {
    ($pattern:expr) => {{
        static RE: LazyLock<Regex> = LazyLock::new(|| Regex::new($pattern).unwrap());
        &*RE
    }};
}

/// Joins a `/`-separated relative path with the separator of this system, as `path.join` does.
pub(crate) fn join(root: &Path, relative: &str) -> PathBuf {
    let mut path = root.to_path_buf();
    path.extend(relative.split('/'));
    path
}

pub(crate) fn read(file: &Path) -> String {
    fs::read(file)
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .unwrap_or_default()
}

fn json(file: &Path) -> Value {
    serde_json::from_str(&read(file)).unwrap_or(Value::Null)
}

fn object(value: Value, key: &str) -> Map<String, Value> {
    match value {
        Value::Object(mut map) => match map.remove(key) {
            Some(Value::Object(inner)) => inner,
            _ => Map::new(),
        },
        _ => Map::new(),
    }
}

pub(crate) fn list(dir: &Path) -> Vec<String> {
    fs::read_dir(dir)
        .map(|entries| {
            entries
                .flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default()
}

/// Every entry under `root`, breadth first and through links, like Node's recursive readdir.
fn walk(root: &Path) -> Vec<PathBuf> {
    let mut queue = vec![PathBuf::new()];
    let mut found = Vec::new();
    let mut next = 0;
    while next < queue.len() {
        let dir = queue[next].clone();
        next += 1;
        for name in list(&root.join(&dir)) {
            let relative = dir.join(name);
            if fs::metadata(root.join(&relative)).is_ok_and(|m| m.is_dir()) {
                queue.push(relative.clone());
            }
            found.push(relative);
        }
    }
    found
}

/// What JavaScript's `trim` removes.
fn js_space(c: char) -> bool {
    (c.is_whitespace() && c != '\u{85}') || c == '\u{feff}'
}

fn normal(text: &str) -> String {
    text.replace("\r\n", "\n")
        .trim_matches(js_space)
        .to_string()
}

#[derive(Debug, Default, PartialEq)]
pub struct Frontmatter {
    pub name: String,
    pub description: String,
}

/// name + description from SKILL.md frontmatter (inline, quoted, folded or wrapped).
pub fn frontmatter(text: &str) -> Frontmatter {
    let block = re!(r"^---\r?\n([\s\S]*?)\r?\n---")
        .captures(text)
        .map_or("", |c| c.get(1).unwrap().as_str());
    let field = |pattern: &Regex| {
        let raw = pattern
            .captures(block)
            .map_or("", |c| c.get(1).unwrap().as_str());
        let raw = re!(r"^[\s\x{feff}]*[>|][+-]?").replace(raw, "");
        let joined = re!(r"[\s\x{feff}--\x{85}]+").replace_all(&raw, " ");
        let value = joined.trim_matches(js_space);
        let mut chars = value.chars();
        match (chars.next(), chars.next_back()) {
            (Some(a @ ('"' | '\'')), Some(b)) if a == b => chars.as_str().to_string(),
            _ => value.to_string(),
        }
    };
    Frontmatter {
        name: field(re!(r"(?mR)^name:(.*(?:\r?\n[ \t]+.*)*)")),
        description: field(re!(r"(?mR)^description:(.*(?:\r?\n[ \t]+.*)*)")),
    }
}

/// Work area, guessed from the name and description. A skill can be in several.
pub fn areas_of(name: &str, description: &str) -> Vec<&'static str> {
    let text = format!("{name} {description}");
    // "react" not followed by " native": the regex crate has no lookahead.
    let react_web = || {
        re!(r"(?i-u)\breact\b").find_iter(&text).any(|m| {
            !text.as_bytes()[m.end()..]
                .get(..7)
                .is_some_and(|next| next.eq_ignore_ascii_case(b" native"))
        })
    };
    let mut found = Vec::new();
    if re!(r"(?i-u)\bfe-|front-?end|next\.js|\bcss\b|\bUI\b|animat|motion|accessib|web page|\bdesign\b|browser")
        .is_match(&text)
        || react_web()
    {
        found.push("FE");
    }
    if re!(r"(?i-u)react native|\bexpo\b|\bios\b|android|\bswift|flutter|mobile app")
        .is_match(&text)
    {
        found.push("Mobile");
    }
    if re!(
        r"(?i-u)back-?end|\bAPIs?\b|database|\bSQL\b|\bserver\b|durable object|\bqueue|\bemail\b"
    )
    .is_match(&text)
    {
        found.push("BE");
    }
    if re!(r"(?i-u)deploy|\bCI\b|cloudflare|vercel cli|\binfra|zero trust|network|docker|wrangler")
        .is_match(&text)
    {
        found.push("Infra");
    }
    if found.is_empty() {
        found.push("General");
    }
    found
}

/// SKILL.md text -> the plugin or marketplace it ships in, to recognise hand-made copies.
fn shipped_skills(claude: &Path, plugins: &Map<String, Value>) -> HashMap<String, String> {
    let mut found = HashMap::new();
    let mut add = |root: &Path, source: &dyn Fn(&Path) -> String| {
        for relative in walk(root) {
            if relative.file_name().is_some_and(|n| n == "SKILL.md") {
                found.insert(normal(&read(&root.join(&relative))), source(&relative));
            }
        }
    };
    add(&join(claude, "plugins/marketplaces"), &|relative| {
        let first = relative.components().next().unwrap().as_os_str();
        format!("marketplace: {}", first.to_string_lossy())
    });
    for (id, installs) in plugins {
        for install in install_paths(installs) {
            add(&install, &|_| format!("plugin: {}", plugin_name(id)));
        }
    }
    found
}

fn plugin_name(id: &str) -> &str {
    id.split('@').next().unwrap_or(id)
}

fn install_paths(installs: &Value) -> impl Iterator<Item = PathBuf> {
    installs
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|i| i.get("installPath")?.as_str().map(PathBuf::from))
}

/// Skill names a session wrote on this machine: the Write tool, or a shell redirect into a SKILL.md.
pub fn written_by(tool: &str, input: &Value) -> Vec<String> {
    let text = |key: &str| input.get(key).and_then(Value::as_str).unwrap_or("");
    if tool == "Write" {
        return re!(r"[\\/]skills[\\/](?:[^\\/]+[\\/])*([^\\/]+)[\\/]SKILL\.md$")
            .captures(text("file_path"))
            .map(|c| vec![c[1].to_string()])
            .unwrap_or_default();
    }
    let command = text("command");
    if (tool != "Bash" && tool != "PowerShell")
        || !re!(r"(>|Set-Content|Out-File)[^\n]*SKILL\.md").is_match(command)
    {
        return Vec::new();
    }
    re!(r"(?mR)^name:[ \t]*([0-9A-Za-z_.-]+)[ \t]*\r?$")
        .captures_iter(command)
        .map(|c| c[1].to_string())
        .collect()
}

/// What `source_of` looks at.
#[derive(Default)]
pub struct Evidence {
    /// The home folder, for the gstack checkout and the user's projects.
    pub home: PathBuf,
    /// The `skills` object of `.agents/.skill-lock.json`.
    pub lock: Map<String, Value>,
    /// Normalised SKILL.md text -> plugin or marketplace.
    pub shipped: HashMap<String, String>,
    /// Skill names written by a session.
    pub written: HashSet<String>,
}

/// Git answers, kept for the life of the process. A new commit shows after a restart.
type GitAnswers = HashMap<(String, Vec<String>), String>;
static GIT: LazyLock<Mutex<GitAnswers>> = LazyLock::new(Default::default);

fn git(project: &str, args: &[&str]) -> String {
    let key = (
        project.to_string(),
        args.iter().map(|a| a.to_string()).collect(),
    );
    let mut answers = GIT.lock().unwrap_or_else(|e| e.into_inner());
    answers
        .entry(key)
        .or_insert_with(|| {
            crate::program("git")
                .and_then(|git| {
                    Command::new(git)
                        .arg("-C")
                        .arg(project)
                        .args(args)
                        .stdin(Stdio::null())
                        .stderr(Stdio::null())
                        .output()
                })
                .ok()
                .filter(|out| out.status.success())
                .map(|out| {
                    String::from_utf8_lossy(&out.stdout)
                        .trim_matches(js_space)
                        .to_string()
                })
                .unwrap_or_default()
        })
        .clone()
}

/// A project skill with the same text, first committed under the user's own git email.
fn committed_by_user(home: &Path, folder: &str, text: &str) -> bool {
    let projects = object(json(&home.join(".claude.json")), "projects");
    projects.keys().any(|project| {
        let file = format!(".claude/skills/{folder}/SKILL.md");
        if normal(&read(&join(Path::new(project), &file))) != text {
            return false;
        }
        let log = git(
            project,
            &["log", "--diff-filter=A", "--format=%ae", "--", &file],
        );
        let author = log.split('\n').next_back().unwrap_or("");
        !author.is_empty() && author == git(project, &["config", "user.email"])
    })
}

/// Proof of a third party wins over proof that you wrote it.
pub fn source_of(folder: &str, description: &str, text: &str, evidence: &Evidence) -> String {
    let locked = evidence
        .lock
        .get(folder)
        .and_then(|l| l.get("source")?.as_str());
    if let Some(source) = locked.filter(|s| !s.is_empty()) {
        return source.to_string();
    }
    let body = normal(text);
    if let Some(source) = evidence.shipped.get(&body) {
        return source.clone();
    }
    if folder.contains("gstack")
        || description.contains("(gstack)")
        || body.contains("skills/gstack/bin/")
        || join(&evidence.home, ".claude/skills/gstack")
            .join(folder)
            .join("SKILL.md")
            .exists()
    {
        return "gstack".into();
    }
    if evidence.written.contains(folder)
        || ["dev-", "fe-"].iter().any(|p| folder.starts_with(p))
        || committed_by_user(&evidence.home, folder, &body)
    {
        return "yours".into();
    }
    if re!(r"(?i-u)cloudflare|wrangler|durable objects|workers").is_match(description) {
        return "cloudflare (guess)".into();
    }
    "unknown".into()
}

#[derive(Clone, Default)]
struct Scan {
    calls: Vec<String>,
    written: Vec<String>,
}

/// JSON.parse accepts a lone surrogate escape (a cut emoji); serde_json does not.
fn parse_line(line: &str) -> Option<Value> {
    serde_json::from_str(line).ok().or_else(|| {
        let repaired = re!(r"\\\\|\\u[dD][89abAB][0-9a-fA-F]{2}\\u[dD][c-fC-F][0-9a-fA-F]{2}|\\u[dD][89a-fA-F][0-9a-fA-F]{2}")
            .replace_all(line, |c: &regex::Captures| {
                if c[0].len() == 6 { r"\ufffd".to_string() } else { c[0].to_string() }
            });
        serde_json::from_str(&repaired).ok()
    })
}

/// Skill calls and written skill names in one log.
fn scan(file: &Path) -> std::io::Result<Scan> {
    let mut found = Scan::default();
    crate::each_line(file, |line| {
        scan_line(&String::from_utf8_lossy(line), &mut found);
    })?;
    Ok(found)
}

fn scan_line(line: &str, found: &mut Scan) {
    if !line.contains(r#""name":"Skill""#)
        && !line.contains("<command-name>")
        && !line.contains("SKILL.md")
    {
        return;
    }
    let Some(entry) = parse_line(line) else {
        return;
    };
    let kind = entry.get("type").and_then(Value::as_str);
    match entry.get("message").and_then(|m| m.get("content")) {
        Some(Value::String(content)) if kind == Some("user") => {
            let typed = re!(
                r"^[\s\x{feff}]*(?:<command-message>[^<]*</command-message>[\s\x{feff}]*)?<command-name>/?([^<]+)</command-name>"
            );
            if let Some(m) = typed.captures(content) {
                found.calls.push(m[1].trim_matches(js_space).to_string());
            }
        }
        Some(Value::Array(content)) if kind == Some("assistant") => {
            for c in content {
                if c.get("type").and_then(Value::as_str) != Some("tool_use") {
                    continue;
                }
                let name = c.get("name").and_then(Value::as_str).unwrap_or("");
                let input = c.get("input").unwrap_or(&Value::Null);
                let skill = input.get("skill").and_then(Value::as_str);
                if let Some(skill) = skill.filter(|s| name == "Skill" && !s.is_empty()) {
                    found.calls.push(skill.to_string());
                }
                found.written.extend(written_by(name, input));
            }
        }
        _ => {}
    }
}

/// Scan results by file, reused until the file's mtime or size changes.
type Scans = HashMap<PathBuf, (Option<SystemTime>, u64, Scan)>;
static SCANS: LazyLock<Mutex<Scans>> = LazyLock::new(Default::default);

fn scanned(file: &Path) -> Option<Scan> {
    let stat = fs::metadata(file).ok()?;
    let (modified, size) = (stat.modified().ok(), stat.len());
    let mut scans = SCANS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((m, s, found)) = scans.get(file)
        && (*m, *s) == (modified, size)
    {
        return Some(found.clone());
    }
    let found = scan(file).ok()?;
    scans.insert(file.to_path_buf(), (modified, size, found.clone()));
    Some(found)
}

#[derive(Default)]
pub struct Usage {
    pub counts: HashMap<String, u64>,
    pub written: HashSet<String>,
}

/// How often each skill was called, by the model (Skill tool) or typed as /name, in the logs under `root`.
pub fn usage(root: &Path) -> Usage {
    let mut used = Usage::default();
    for relative in walk(root) {
        if !relative.to_string_lossy().ends_with(".jsonl") {
            continue;
        }
        let Some(log) = scanned(&root.join(relative)) else {
            continue;
        };
        for name in log.calls {
            *used.counts.entry(name).or_insert(0) += 1;
        }
        used.written.extend(log.written);
    }
    used
}

/// Which user-level skill folders each tool loads. Cursor and opencode also read other tools' folders.
const TOOLS: [(&str, &[&str]); 6] = [
    ("Claude Code", &[".claude/skills"]),
    ("Codex", &[".codex/skills", ".agents/skills"]),
    (
        "Cursor",
        &[
            ".cursor/skills",
            ".cursor/skills-cursor",
            ".claude/skills",
            ".codex/skills",
            ".agents/skills",
        ],
    ),
    (
        "opencode",
        &[
            ".config/opencode/skills",
            ".claude/skills",
            ".agents/skills",
        ],
    ),
    ("Kiro", &[".kiro/skills"]),
    ("Gemini", &[".gemini/skills"]),
];

fn built_in(folder: &str) -> Option<&'static str> {
    match folder {
        ".cursor/skills-cursor" => Some("Cursor built-in"),
        ".system" => Some("Codex built-in"),
        _ => None,
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Skill {
    pub name: String,
    pub description: String,
    pub source: String,
    pub uses: u64,
    pub areas: Vec<&'static str>,
    pub tools: Vec<&'static str>,
    /// Never sent to the page.
    #[serde(skip)]
    pub file: PathBuf,
}

fn find_skill_files(dir: &Path, depth: u32) -> Vec<PathBuf> {
    let file = dir.join("SKILL.md");
    if file.exists() {
        return vec![file];
    }
    if depth == 0 {
        return Vec::new();
    }
    list(dir)
        .into_iter()
        .flat_map(|d| find_skill_files(&dir.join(d), depth - 1))
        .collect()
}

struct Inventory {
    evidence: Evidence,
    counts: HashMap<String, u64>,
    skills: Vec<Skill>,
    // One entry per real file or skill name, so a linked copy is not counted twice.
    by_name: HashMap<String, usize>,
    by_file: HashMap<PathBuf, usize>,
}

impl Inventory {
    fn push(
        &mut self,
        file: PathBuf,
        tools: &[&'static str],
        source: Option<String>,
        prefix: &str,
    ) {
        let folder = file
            .parent()
            .and_then(Path::file_name)
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let text = read(&file);
        let meta = frontmatter(&text);
        let name = format!(
            "{prefix}{}",
            if meta.name.is_empty() {
                &folder
            } else {
                &meta.name
            }
        );
        let real = fs::canonicalize(&file).unwrap_or_else(|_| file.clone());
        let index = self
            .by_file
            .get(&real)
            .or_else(|| self.by_name.get(&name))
            .copied();
        let index = index.unwrap_or_else(|| {
            self.skills.push(Skill {
                source: source.unwrap_or_else(|| {
                    source_of(&folder, &meta.description, &text, &self.evidence)
                }),
                uses: self.counts.get(&name).copied().unwrap_or(0),
                areas: areas_of(&name, &meta.description),
                tools: Vec::new(),
                description: meta.description,
                name: name.clone(),
                file,
            });
            self.by_name.insert(name, self.skills.len() - 1);
            self.skills.len() - 1
        });
        for tool in tools {
            if !self.skills[index].tools.contains(tool) {
                self.skills[index].tools.push(tool);
            }
        }
        self.by_file.insert(real, index);
    }
}

/// Every skill under `home`, most used first.
pub fn inventory(home: &Path) -> Vec<Skill> {
    let claude = home.join(".claude");
    let used = usage(&claude.join("projects"));
    let plugins = object(
        json(&join(&claude, "plugins/installed_plugins.json")),
        "plugins",
    );
    let mut all = Inventory {
        evidence: Evidence {
            home: home.to_path_buf(),
            lock: object(json(&join(home, ".agents/.skill-lock.json")), "skills"),
            shipped: shipped_skills(&claude, &plugins),
            written: used.written,
        },
        counts: used.counts,
        skills: Vec::new(),
        by_name: HashMap::new(),
        by_file: HashMap::new(),
    };

    for (id, installs) in &plugins {
        let plugin = plugin_name(id);
        for install in install_paths(installs) {
            for file in find_skill_files(&install.join("skills"), 2) {
                all.push(
                    file,
                    &["Claude Code"],
                    Some(format!("plugin: {plugin}")),
                    &format!("{plugin}:"),
                );
            }
        }
    }

    // .claude first, so its copy and source win over other tools' copies.
    let mut folders = vec![".claude/skills"];
    for folder in TOOLS.iter().flat_map(|(_, f)| f.iter()) {
        if !folders.contains(folder) {
            folders.push(folder);
        }
    }
    for folder in folders {
        let tools: Vec<&'static str> = TOOLS
            .iter()
            .filter(|(_, f)| f.contains(&folder))
            .map(|(tool, _)| *tool)
            .collect();
        let root = join(home, folder);
        for dir in list(&root) {
            // claude.ai syncs these into Claude only.
            if dir == "synced" {
                for file in find_skill_files(&root.join(&dir), 4) {
                    all.push(
                        file,
                        &["Claude Code"],
                        Some("claude.ai synced".into()),
                        "anthropic-skills:",
                    );
                }
            } else if dir == ".system" {
                for file in find_skill_files(&root.join(&dir), 1) {
                    all.push(file, &tools, built_in(&dir).map(String::from), "");
                }
            } else {
                for file in find_skill_files(&root.join(&dir), 0) {
                    all.push(file, &tools, built_in(folder).map(String::from), "");
                }
            }
        }
    }

    // localeCompare: ICU root collation, not byte order.
    let collator = Collator::try_new(Default::default(), CollatorOptions::default())
        .expect("collation data is compiled in");
    all.skills.sort_by(|a, b| {
        b.uses
            .cmp(&a.uses)
            .then_with(|| collator.compare(&a.name, &b.name))
    });
    all.skills
}

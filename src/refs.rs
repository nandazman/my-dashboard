//! The References view: every file, screenshot, page and localhost address that the main chat and
//! the sub-agents of a session wrote, captured or named. Read from the logs, so every path is untrusted.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::{MAIN_SEPARATOR, Path},
    sync::{Arc, LazyLock},
};

use regex::{Captures, Regex};
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::{
    files::{self, key_of},
    js,
    meter::SkillUse,
    runs::native,
};

const WINDOWS: bool = cfg!(windows);
const MAX_TEXT: usize = 200_000;
/// Names in one log.
const MAX_SAID: usize = 2000;
/// Names without a folder in one session, as each one is looked up on the disk.
const MAX_CHECKED: usize = 2000;
const MAX_PATH: usize = 1000;
const MAX_QUOTE: usize = 300;

macro_rules! regex {
    ($re:expr) => {{
        static RE: LazyLock<Regex> = LazyLock::new(|| Regex::new($re).unwrap());
        &*RE
    }};
}

fn is_full(file: &str) -> bool {
    if WINDOWS {
        regex!(r"(?i)^[a-z]:[\\/][^:]+$").is_match(file)
    } else {
        regex!("^/[^/]").is_match(file)
    }
}

fn is_image(file: &str) -> bool {
    regex!(r"(?i)\.(png|jpe?g|gif|webp|svg)$").is_match(file)
}

fn type_of(file: &str) -> &'static str {
    if regex!(r"(?i)\.html?$").is_match(file) {
        "page"
    } else if is_image(file) {
        "image"
    } else {
        "file"
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum Kind {
    Url,
    File,
    /// A quoted path with spaces.
    Spaced,
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct Name {
    kind: Kind,
    full: bool,
    value: String,
}

/// A word that names a file with an extension. Nothing is looked up here.
fn file_name(word: &str) -> Option<Name> {
    let plain = word.encode_utf16().count() <= MAX_PATH
        && regex!(r"(?i)\.[a-z][a-z0-9]{0,9}$").is_match(word)
        && !word.contains(|c: char| c < ' ' || "\"*?<>|".contains(c));
    if !plain {
        return None;
    }
    let name = |full, value| {
        let kind = Kind::File;
        Some(Name { kind, full, value })
    };
    // The last one is on another computer. It is listed, and files.rs never touches it.
    let full = is_full(word)
        || WINDOWS
            && (regex!(r"(?i)^/[a-z]/[^:]+$").is_match(word)
                || regex!(r"^\\\\[^\\/:]+\\[^:]+$").is_match(word));
    if full {
        return name(true, native(word));
    }
    if regex!(r"^[\\/~]|[:$%]").is_match(word) {
        return None;
    }
    name(false, js::normalize(word))
}

/// Only this computer, and nothing between the host and the port, path or end, as in md.js.
fn local_url(text: &str) -> Option<String> {
    let parts = regex!(r"(?i)^(https?)://(localhost|127\.0\.0\.1)(?::([0-9]{1,5}))?([/?#].*)?$")
        .captures(text)?;
    let part = |i| parts.get(i).map_or("", |m| m.as_str());
    let port = part(3);
    if !port.is_empty() && port.parse::<u32>().ok()? > 65535 {
        return None;
    }
    let mut url = format!("{}://{}", part(1), part(2)).to_lowercase();
    if !port.is_empty() {
        url += ":";
        url += port;
    }
    Some(if part(4) == "/" { url } else { url + part(4) })
}

/// `decodeURIComponent`, or "" where that throws.
fn decoded(text: &str) -> String {
    let mut out = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let Some((&b, after)) = rest.split_first() {
        rest = after;
        if b != b'%' {
            out.push(b);
            continue;
        }
        let hex = |b: u8| (b as char).to_digit(16);
        let [high, low, ..] = *rest else {
            return String::new();
        };
        let (Some(high), Some(low)) = (hex(high), hex(low)) else {
            return String::new();
        };
        out.push((high * 16 + low) as u8);
        rest = &rest[2..];
    }
    String::from_utf8(out).unwrap_or_default()
}

/// The names in a text, each once with the first line that has it.
fn mentions(text: &str) -> Vec<(Name, String)> {
    let mut seen = HashSet::new();
    let mut found = Vec::new();
    for line in js::cut(text, MAX_TEXT).split('\n') {
        let mut add = |name: Option<Name>| {
            if let Some(name) = name
                && found.len() < MAX_SAID
                && seen.insert(name.clone())
            {
                found.push((name, line.to_string()));
            }
        };
        let rest = regex!(r#"(?i)https?://[^\s"'<>`|\\]+"#).replace_all(line, |m: &Captures| {
            let end = if m[0].contains('(') {
                ".,;:!?*]}"
            } else {
                ".,;:!?*)]}"
            };
            let url = m[0].trim_end_matches(|c| end.contains(c));
            add(local_url(url).map(|value| Name {
                kind: Kind::Url,
                full: true,
                value,
            }));
            " "
        });
        let rest = regex!(r#"(?i)file:///([^\s"'<>`|\\)]+)"#).replace_all(&rest, |m: &Captures| {
            let address = m[1].split(['?', '#']).next().unwrap_or("");
            let address = address.trim_end_matches(|c| ".,;:!*]}".contains(c));
            add(file_name(&decoded(address)).filter(|name| name.full));
            " "
        });
        // A path with spaces is only certain in quotes, and listed only if it exists.
        for m in regex!(r#"(?i)[`"]([a-z]:[\\/][^`"*?<>|:]*)[`"]"#).captures_iter(&rest) {
            if m[1].contains(' ') {
                add(file_name(&m[1]).map(|name| Name {
                    kind: Kind::Spaced,
                    ..name
                }));
            }
        }
        for word in regex!(r#"[^\s"'`<>|*?,;()\[\]{}“”‘’]+"#).find_iter(&rest) {
            // "src/a.js:10-20." and "--out=a.png"
            let word = word.as_str().trim_end_matches(['.', ':', '!']);
            let word = regex!("(?::[0-9]+(?:-[0-9]+)?)+$").replace(word, "");
            let word = regex!("#L[0-9].*$").replace(&word, "");
            add(file_name(word.rsplit('=').next().unwrap_or("")));
        }
    }
    found
}

/// The line that names a file, without Markdown marks.
fn quote(line: &str) -> String {
    let line = js::one_line(&line.replace('`', "").replace("**", ""));
    let line = regex!(r"^(?:(?:[-#>|+*]+|[0-9]+[.)])\s+)+").replace(&line, "");
    js::cut(&line, MAX_QUOTE)
}

fn joined(base: Option<&str>, name: Option<Name>) -> Option<String> {
    let name = name?;
    if name.full {
        return Some(name.value);
    }
    Some(js::normalize(&format!("{}/{}", base?, name.value)))
}

/// The images that a shell command saves with a "screenshot" command, from the folder it starts in.
pub(crate) fn captures(command: &str, cwd: Option<&str>) -> Vec<String> {
    if !regex!("(?i)screenshot").is_match(command) {
        return Vec::new();
    }
    outputs(command, cwd).0
}

/// The files that a shell command writes with `cat > file <<END`, as agents do in place of the Write tool.
/// ponytail: no other way to write from a shell is known here, so such a folder shows no previews.
fn typed_in(command: &str, cwd: Option<&str>) -> Vec<String> {
    let start = regex!(r#"<<-?\s*(?:"(\w+)"|'(\w+)'|(\w+))"#);
    if !start.is_match(command) {
        return Vec::new();
    }
    // Without the texts themselves, which can hold anything.
    let mut end: Option<&str> = None;
    let mut lines = Vec::new();
    for line in command.lines() {
        if let Some(word) = end {
            if line.trim() == word {
                end = None;
            }
            continue;
        }
        lines.push(line);
        let found = start.captures(line);
        end = found.and_then(|c| (1..4).find_map(|i| c.get(i)).map(|m| m.as_str()));
    }
    outputs(&lines.join("\n"), cwd).1
}

/// The images of "screenshot" commands, and the files of `cat > file <<END`.
/// Follows only plain NAME=value and cd; a name that still holds a variable is dropped.
fn outputs(command: &str, cwd: Option<&str>) -> (Vec<String>, Vec<String>) {
    let mut found = Vec::new();
    let mut written = Vec::new();
    let mut vars: HashMap<String, String> = HashMap::new();
    let value = |text: &str, vars: &HashMap<String, String>| {
        let text = text.strip_prefix(['"', '\'']).unwrap_or(text);
        let text = text.strip_suffix(['"', '\'']).unwrap_or(text);
        regex!(r"(?i)\$(?:\{([a-z_][a-z0-9_]*)\}|([a-z_][a-z0-9_]*))")
            .replace_all(text, |m: &Captures| {
                let name = m.get(1).or(m.get(2)).map_or("", |m| m.as_str());
                vars.get(name).cloned().unwrap_or_else(|| m[0].into())
            })
            .into_owned()
    };
    let mut base = cwd.filter(|c| !c.is_empty()).map(native);
    let steps = regex!(
        r#"(?i)(?:^|[\s;&(])([a-z_][a-z0-9_]*)=("[^"\n]*"|'[^'\n]*'|[^\s;&|]*)|(?:^|[\s;&(])cd\s+("[^"\n]*"|'[^'\n]*'|[^\s;&|]+)|screenshot([^\n;|&]*)|(?:^|[\s;&(])cat\s*(?:>>?\s*("[^"\n]*"|'[^'\n]*'|[^\s;&|<>]+)\s*<<|<<-?\s*["']?\w+["']?\s*>>?\s*("[^"\n]*"|'[^'\n]*'|[^\s;&|<>]+))"#
    );
    for step in steps.captures_iter(&js::cut(command, MAX_TEXT)) {
        if let Some(name) = step.get(1) {
            let set = &step[2];
            // The result of a command is not known.
            let set = if set.contains('(') {
                "$".into()
            } else {
                value(set, &vars)
            };
            vars.insert(name.as_str().into(), set);
        } else if let Some(dir) = step.get(3) {
            let to = value(dir.as_str(), &vars);
            base = if is_full(&to) || regex!("(?i)^/[a-z](/|$)").is_match(&to) {
                Some(native(&to))
            } else if regex!(r"^[\\/~-]|[:$%]").is_match(&to) {
                None
            } else {
                base.map(|base| js::normalize(&format!("{base}/{to}")))
            };
        } else if let Some(file) = step.get(5).or(step.get(6)) {
            let file = file_name(&value(file.as_str(), &vars));
            written.extend(joined(base.as_deref(), file).filter(|f| !f.contains('$')));
        } else if let Some(args) = step.get(4)
            // In a script, { path: folder + 'a.png' }.
            && !regex!(r#"\+\s*["']"#).is_match(args.as_str())
        {
            let words = regex!(r#""[^"]*"|'[^']*'|[^\s"'`<>|*?,;()\[\]{}]+"#);
            for word in words.find_iter(args.as_str()) {
                let word = regex!(r#"^[^"']*="#).replace(word.as_str(), "");
                let file = joined(base.as_deref(), file_name(&value(&word, &vars)));
                found.extend(file.filter(|f| {
                    is_image(f) && !f.contains('$') && !js::basename(f).starts_with('.')
                }));
            }
        }
    }
    (found, written)
}

/// A file that tool calls of one log wrote or captured.
#[derive(Debug, PartialEq)]
struct Touched {
    path: String,
    verbs: Vec<&'static str>,
    times: usize,
    at: String,
}

#[derive(Debug, PartialEq)]
struct Said {
    name: Name,
    line: String,
    at: String,
}

/// What one log says about files and addresses.
#[derive(Debug, Default)]
pub struct Refs {
    touched: Vec<Touched>,
    said: Vec<Said>,
    /// Files that shell commands wrote. Only their folders count, see List::wrote.
    typed_in: Vec<String>,
}

impl Refs {
    /// Codex replies can include commands or credentials on the same line. Keep just the name.
    pub fn public_mentions(&mut self, text: &str, at: &str, remaining: &mut usize) {
        for (name, _) in mentions(text) {
            if *remaining == 0 {
                break;
            }
            if name.kind == Kind::Url {
                if name.value.contains(['?', '#']) || name.value.ends_with("/login") {
                    continue;
                }
            } else if name.full && !files::is_local(&name.value) {
                continue;
            }
            if files::is_secret(&name.value) || crate::history::detail(&name.value) != name.value {
                continue;
            }
            self.said.push(Said {
                line: name.value.clone(),
                at: at.into(),
                name,
            });
            *remaining -= 1;
        }
    }

    pub fn record(&mut self, path: String, verb: &'static str, at: &str) {
        self.touched.push(Touched {
            path,
            verbs: vec![verb],
            times: 1,
            at: at.into(),
        });
    }
}

/// Follows a log. `files` lists each file written, once, in the order the writes succeeded.
/// That order only grows, so a file keeps its index while the agent runs.
#[derive(Default)]
pub struct Tracker {
    calls: HashMap<String, (&'static str, Vec<String>)>,
    typing: HashMap<String, Vec<String>>,
    counted: HashSet<(String, String)>,
    written: HashSet<String>,
    files: Vec<String>,
    touched_at: HashMap<String, usize>,
    said_at: HashMap<Name, usize>,
    refs: Refs,
}

impl Tracker {
    pub fn read(&mut self, blocks: &[Value], cwd: Option<&str>, at: Option<&str>) {
        for b in blocks {
            if b["type"] == "tool_use"
                && let Some(call) = Self::call(b, cwd)
            {
                self.calls.insert(js::string(&b["id"], ""), call);
            }
            if b["type"] == "tool_use"
                && let Some(command) = b["input"]["command"].as_str()
            {
                let files = typed_in(command, cwd);
                if !files.is_empty() {
                    self.typing.insert(js::string(&b["id"], ""), files);
                }
            }
            if b["type"] == "tool_result"
                && !js::truthy(&b["is_error"])
                && let Some(files) = b["tool_use_id"]
                    .as_str()
                    .and_then(|id| self.typing.remove(id))
            {
                self.refs.typed_in.extend(files);
            }
            if b["type"] == "tool_result"
                && !js::truthy(&b["is_error"])
                && let Some(id) = b["tool_use_id"].as_str()
                && let Some((verb, files)) = self.calls.get(id)
            {
                let answer = match &b["content"] {
                    Value::String(s) => s,
                    blocks => blocks[0]["text"].as_str().unwrap_or(""),
                };
                let verb = match *verb {
                    "created" if answer.contains(" has been updated") => "edited",
                    verb => verb,
                };
                for file in files {
                    let key = key_of(file);
                    if matches!(verb, "created" | "edited") && self.written.insert(key.clone()) {
                        self.files.push(file.clone());
                    }
                    // Resumed logs repeat entries.
                    if !self.counted.insert((id.into(), key.clone())) {
                        continue;
                    }
                    let place = *self.touched_at.entry(key).or_insert_with(|| {
                        self.refs.touched.push(Touched {
                            path: file.clone(),
                            verbs: Vec::new(),
                            times: 0,
                            at: String::new(),
                        });
                        self.refs.touched.len() - 1
                    });
                    let touched = &mut self.refs.touched[place];
                    if !touched.verbs.contains(&verb) {
                        touched.verbs.push(verb);
                    }
                    touched.times += 1;
                    if let Some(at) = at {
                        touched.at = at.into();
                    }
                }
            }
        }
    }

    /// The files of a tool call, and what it does to them.
    fn call(b: &Value, cwd: Option<&str>) -> Option<(&'static str, Vec<String>)> {
        let (name, input) = (b["name"].as_str().unwrap_or(""), &b["input"]);
        if name == "Read" {
            let path = input["file_path"].as_str()?;
            if path.len() > 1000 || path.contains(char::is_control) || !files::is_local(path) {
                return None;
            }
            let path = native(path);
            return (!files::is_secret(&path)).then(|| ("read", vec![path]));
        }
        if ["Edit", "Write", "NotebookEdit"].contains(&name) {
            let file = match &input["file_path"] {
                Value::Null => &input["notebook_path"],
                file => file,
            };
            let file = file.as_str().filter(|f| !f.is_empty())?;
            let verb = if name == "Write" { "created" } else { "edited" };
            return Some((verb, vec![native(file)]));
        }
        let shots = if let Some(command) = input["command"].as_str() {
            captures(command, cwd)
        } else if regex!("(?i)screenshot").is_match(name) {
            let cwd = cwd.filter(|c| !c.is_empty()).map(native);
            ["filename", "path", "filePath"]
                .iter()
                .filter_map(|key| joined(cwd.as_deref(), file_name(input[key].as_str()?)))
                .filter(|f| is_image(f))
                .collect()
        } else {
            return None;
        };
        (!shots.is_empty()).then_some(("captured", shots))
    }

    /// The last text that names a file gives its line.
    pub fn hear(&mut self, text: &str, at: Option<&str>) {
        for (name, line) in mentions(text) {
            let said = Said {
                line: quote(&line),
                at: at.unwrap_or("").into(),
                name: name.clone(),
            };
            match self.said_at.get(&name) {
                Some(place) => self.refs.said[*place] = said,
                None if self.refs.said.len() < MAX_SAID => {
                    self.said_at.insert(name, self.refs.said.len());
                    self.refs.said.push(said);
                }
                None => {}
            }
        }
    }

    pub fn done(self) -> (Vec<String>, Arc<Refs>) {
        (self.files, Arc::new(self.refs))
    }
}

/// The logs of one session: the main chat, which has no id, and its sub-agents.
#[derive(Clone, Default)]
pub struct Sources {
    pub cwd: Option<String>,
    pub logs: Vec<(Option<String>, Arc<Refs>)>,
    /// The skills that the logs show in use.
    pub skills: Vec<SkillUse>,
}

/// What one agent did with an item.
#[derive(Debug, PartialEq, Serialize)]
pub struct By {
    agent: Option<String>,
    verbs: Vec<&'static str>,
    times: usize,
    line: String,
    at: String,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct FileFacts {
    name: String,
    temporary: bool,
    state: &'static str,
    /// From the disk, only while the file is there.
    #[serde(skip_serializing_if = "Option::is_none")]
    created: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    updated: Option<String>,
    /// By a tool call. Text can name any file, so any other file is shown only from the project and the
    /// temporary folder, and an image also from a folder or git repository in which the session wrote.
    written: bool,
    preview: Option<&'static str>,
    folder: bool,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct Item {
    id: String,
    r#type: &'static str,
    pub path: String,
    /// None for an address.
    #[serde(flatten)]
    file: Option<FileFacts>,
    by: Vec<By>,
}

pub struct List {
    cwd: Option<String>,
    /// One file that the session wrote for each folder.
    wrote: Vec<String>,
    pub items: Vec<Item>,
    pub skills: Vec<SkillUse>,
}

impl List {
    /// The file at this place. `id` must match too, as the list changes order.
    pub fn file(&self, place: usize, id: &str) -> Option<&Item> {
        let item = self.items.get(place)?;
        (item.id == id && item.file.is_some()).then_some(item)
    }

    /// What may be shown of an item now. Checked again on every use.
    pub fn shown(&self, item: &Item) -> Option<files::Shown> {
        let written = item.file.as_ref()?.written;
        let roots = roots(&self.wrote);
        shown(
            &item.path,
            written,
            self.cwd.as_deref(),
            &temp_dir(),
            &roots,
        )
    }
}

fn shown(
    path: &str,
    written: bool,
    cwd: Option<&str>,
    temp: &str,
    roots: &[files::Root],
) -> Option<files::Shown> {
    if written {
        return files::previewable(path);
    }
    files::previewable_in(path, &[cwd, Some(temp)]).or_else(|| files::image_in(path, roots))
}

fn roots(wrote: &[String]) -> Vec<files::Root> {
    let roots = wrote
        .iter()
        .flat_map(|f| [files::root_of(f), files::repository_of(f)]);
    roots.flatten().collect()
}

/// `os.tmpdir()`.
fn temp_dir() -> String {
    let set = |name| std::env::var(name).ok().filter(|v| !v.is_empty());
    set("TEMP")
        .or_else(|| set("TMP"))
        .unwrap_or_else(|| std::env::temp_dir().to_string_lossy().into_owned())
}

struct Draft {
    key: String,
    r#type: &'static str,
    path: String,
    /// By the place of the log.
    by: BTreeMap<usize, By>,
}

struct Drafts<'a> {
    logs: &'a [(Option<String>, Arc<Refs>)],
    all: Vec<Draft>,
    at: HashMap<String, usize>,
}

impl Drafts<'_> {
    fn add(&mut self, r#type: &'static str, value: String) -> usize {
        let key = if r#type == "url" {
            value.clone()
        } else {
            key_of(&value)
        };
        *self.at.entry(key.clone()).or_insert_with(|| {
            self.all.push(Draft {
                key,
                r#type,
                path: value,
                by: BTreeMap::new(),
            });
            self.all.len() - 1
        })
    }

    fn by(&mut self, item: usize, log: usize) -> &mut By {
        let agent = &self.logs[log].0;
        self.all[item].by.entry(log).or_insert_with(|| By {
            agent: agent.clone(),
            verbs: Vec::new(),
            times: 0,
            line: String::new(),
            at: String::new(),
        })
    }

    fn name(&mut self, item: usize, log: usize, said: &Said) {
        let by = self.by(item, log);
        if by.line.is_empty() {
            by.line = said.line.clone();
        }
        if said.at > by.at {
            by.at = said.at.clone();
        }
    }
}

fn is_file(file: &str) -> bool {
    files::state_of(file) == "file"
}

/// One item per file or address, last named first.
pub fn references(sources: &Sources) -> List {
    let cwd = sources.cwd.as_deref();
    let temp_dir = temp_dir();
    let temp = files::local_path(&temp_dir).map(|t| key_of(&format!("{t}{MAIN_SEPARATOR}")));
    let logs = &sources.logs;
    let mut drafts = Drafts {
        logs,
        all: Vec::new(),
        at: HashMap::new(),
    };
    // C:\Users\LONGNA~1
    let long = |file: &str| {
        let real = file.contains('~').then(|| files::local_path(file));
        real.flatten().unwrap_or_else(|| file.into())
    };

    for (i, (_, log)) in logs.iter().enumerate() {
        for t in &log.touched {
            let file = long(&t.path);
            let item = drafts.add(type_of(&file), file);
            let by = drafts.by(item, i);
            for verb in &t.verbs {
                if !by.verbs.contains(verb) {
                    by.verbs.push(verb);
                }
            }
            by.times += t.times;
            if t.at > by.at {
                by.at = t.at.clone();
            }
        }
    }
    for (i, (_, log)) in logs.iter().enumerate() {
        for said in &log.said {
            let Name { kind, full, value } = &said.name;
            if *kind == Kind::Url {
                let item = drafts.add("url", value.clone());
                drafts.name(item, i, said);
            } else if *full {
                let file = long(value);
                if *kind != Kind::Spaced || drafts.at.contains_key(&key_of(&file)) || is_file(&file)
                {
                    let item = drafts.add(type_of(&file), file);
                    drafts.name(item, i, said);
                }
            }
        }
    }

    // A name without its folder: the only such file this agent wrote, else the one in the project
    // folder, else the only such file in the session. Otherwise it is left out.
    let mut by_name: HashMap<String, Vec<usize>> = HashMap::new();
    for (place, item) in drafts.all.iter().enumerate() {
        if item.r#type != "url" {
            let base = js::basename(&item.key).to_string();
            by_name.entry(base).or_default().push(place);
        }
    }
    let mut checked: HashMap<String, bool> = HashMap::new();
    for (i, (_, log)) in logs.iter().enumerate() {
        for said in &log.said {
            let Name { kind, full, value } = &said.name;
            if *kind != Kind::File || *full {
                continue;
            }
            let tail = key_of(value);
            let ending = format!("{MAIN_SEPARATOR}{tail}");
            let known = by_name
                .get(js::basename(&tail))
                .map_or(&[][..], Vec::as_slice);
            let same: Vec<usize> = known
                .iter()
                .copied()
                .filter(|p| drafts.all[*p].key.ends_with(&ending))
                .collect();
            let own: Vec<usize> = same
                .iter()
                .copied()
                .filter(|p| {
                    let by = drafts.all[*p].by.get(&i);
                    by.is_some_and(|by| !by.verbs.is_empty())
                })
                .collect();
            let mut in_project = || {
                let file = js::normalize(&format!("{}/{value}", cwd?));
                let key = key_of(&file);
                if let Some(place) = drafts.at.get(&key) {
                    return Some(*place);
                }
                let room = checked.len() < MAX_CHECKED;
                let exists = *checked.entry(key).or_insert_with(|| room && is_file(&file));
                exists.then(|| drafts.add(type_of(&file), file))
            };
            let item = match (&own[..], &same[..]) {
                ([one], _) => Some(*one),
                (_, [one]) => in_project().or(Some(*one)),
                _ => in_project(),
            };
            if let Some(item) = item {
                drafts.name(item, i, said);
            }
        }
    }

    let by_tool = |by: &By| by.verbs.iter().any(|v| matches!(*v, "created" | "edited"));
    let mut folders = HashSet::new();
    let wrote = drafts.all.iter().filter(|d| d.by.values().any(by_tool));
    let mut wrote: Vec<String> = wrote.map(|d| d.path.clone()).collect();
    // What a shell command wrote is read from its text, so the file must be there as well.
    let typed_in = logs.iter().flat_map(|(_, log)| &log.typed_in);
    wrote.extend(typed_in.filter(|f| is_file(f)).cloned());
    wrote.retain(|f| folders.insert(Path::new(&key_of(f)).parent().map(Path::to_owned)));
    let roots = roots(&wrote);

    let mut items: Vec<(String, Item)> = Vec::new();
    for draft in drafts.all {
        let mut by: Vec<By> = draft.by.into_values().collect();
        by.sort_by(|a, b| b.at.cmp(&a.at));
        let mut file = None;
        if draft.r#type != "url" {
            let path = &draft.path;
            let written = by.iter().any(by_tool);
            let state = files::state_of(path);
            if state == "folder" && !written {
                continue;
            }
            let preview = if draft.r#type == "file" || state != "file" {
                None
            } else {
                shown(path, written, cwd, &temp_dir, &roots).map(|s| s.preview)
            };
            let [created, updated] = match state {
                "file" => files::times(path),
                _ => [None, None],
            };
            file = Some(FileFacts {
                name: js::basename(path).into(),
                temporary: temp.as_ref().is_some_and(|t| key_of(path).starts_with(t)),
                state,
                created,
                updated,
                written,
                preview,
                folder: state == "file" || files::folder_of(path).is_some(),
            });
        }
        let hash = Sha256::digest(draft.key.as_bytes());
        let item = Item {
            id: hash[..8].iter().map(|b| format!("{b:02x}")).collect(),
            r#type: draft.r#type,
            path: draft.path,
            file,
            by,
        };
        items.push((key_of(&item.path), item));
    }
    items.sort_by(|(a_key, a), (b_key, b)| {
        b.by[0].at.cmp(&a.by[0].at).then_with(|| a_key.cmp(b_key))
    });
    List {
        cwd: sources.cwd.clone(),
        wrote,
        items: items.into_iter().map(|(_, item)| item).collect(),
        skills: sources.skills.clone(),
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    fn named(text: &str) -> Vec<String> {
        mentions(text).into_iter().map(|(n, _)| n.value).collect()
    }

    #[test]
    fn finds_paths_and_local_addresses_in_text() {
        for (text, found) in [
            (
                r"Changed: F:\a\b.js, src/c.rs:10-20. See `d.html:7`",
                vec![r"F:\a\b.js", r"src\c.rs", "d.html"],
            ),
            (
                "[Shot](file:///C:/my%20dir/a.png) and file:///C:/x/b.html?s=1.",
                vec![r"C:\my dir\a.png", r"C:\x\b.html"],
            ),
            (r"`C:\my dir\a b.png`", vec![r"C:\my dir\a b.png", "b.png"]),
            ("/f/x/a.png --out=b.png", vec![r"F:\x\a.png", "b.png"]),
            (r"\\server\share\a.html", vec![r"\\server\share\a.html"]),
            (
                "http://LOCALHOST:3000/ (http://127.0.0.1:80/a?b=c).",
                vec!["http://localhost:3000", "http://127.0.0.1:80/a?b=c"],
            ),
            (
                "http://localhost.evil.com/a.html http://localhost@evil.com/b.html http://localhost:99999 https://e.com/c.png",
                vec![],
            ),
            (
                "file:////server/a.html file:///%5C%5Cserver/a.html file:///C:/%zz.html file:///C:/%00.html",
                vec![],
            ),
            (r"~/a.html $HOME/b.html C:x.html C:\a.html:b.html", vec![]),
        ] {
            assert_eq!(named(text), found, "{text}");
        }
    }

    #[test]
    fn follows_a_screenshot_command() {
        for (command, found) in [
            (
                "S=/c/t; cd $S/shots && $B screenshot a.png --viewport; $B screenshot \"${S}/b.png\" >/dev/null",
                vec![r"C:\t\shots\a.png", r"C:\t\b.png"],
            ),
            (
                "cd out; x screenshot --filename=a.png",
                vec![r"F:\p\out\a.png"],
            ),
            ("page.screenshot({ path: 'a.png' })", vec![r"F:\p\a.png"]),
            ("page.screenshot({ path: out + 'a.png' })", vec![]),
            ("x screenshot $n.png; cd $(pwd); x screenshot b.png", vec![]),
            ("cp a.png b.png", vec![]),
        ] {
            assert_eq!(captures(command, Some(r"F:\p")), found, "{command}");
        }
    }

    #[test]
    fn follows_what_a_shell_command_writes() {
        for (command, found) in [
            (
                "D=/f/x/out; mkdir -p $D; cat > $D/a.js <<'E'\ncd /c/other\ncat > /c/secret/b.md <<X\nE\ncat >> \"$D/c d.md\" <<E\nE",
                vec![r"F:\x\out\a.js", r"F:\x\out\c d.md"],
            ),
            (
                "cd out && cat <<EOF > n.txt\nx\nEOF",
                vec![r"F:\p\out\n.txt"],
            ),
            ("cat > $T/a.js <<E\nE", vec![]),
            ("cat > ~/a.js <<E\nE", vec![]),
            ("cat /c/x/a.js; echo 'cat > /c/x/a.js'", vec![]),
        ] {
            assert_eq!(typed_in(command, Some(r"F:\p")), found, "{command}");
        }
    }

    #[test]
    fn quotes_a_line_without_its_marks() {
        assert_eq!(quote("  - **Shot:** `a.png`  now"), "Shot: a.png now");
        assert_eq!(quote("| a.png | b |"), "a.png | b |");
    }
}

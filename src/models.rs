//! opencode loads every provider and model of models.dev, about 265 MB in each session. It takes another
//! list from OPENCODE_MODELS_PATH, so here it gets one with only the providers that the user can use.
//!
//! opencode 1.19.5 only reads that file: it goes on to refresh the full list in its own cache, once an hour,
//! and that is what the short one is made from at each start.
//!
//! Wherever something is missing or strange there is no short list, and opencode works as without this.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fs, io,
    path::{Path, PathBuf},
    sync::Arc,
    time::SystemTime,
};

use serde::Deserialize;
use serde_json::{Value, value::RawValue};
use sha2::{Digest, Sha256};

pub const PATH: &str = "OPENCODE_MODELS_PATH";

/// Works without a login: its free models are always there.
const ALWAYS: &str = "opencode";
/// These commands are for choosing among all providers.
const NEED_ALL: [&str; 3] = ["auth", "providers", "models"];
/// Logins that opencode takes from the environment, on top of the names that the list gives.
const LOGINS: [(&str, &str); 10] = [
    ("AWS_PROFILE", "amazon-bedrock"),
    ("AWS_WEB_IDENTITY_TOKEN_FILE", "amazon-bedrock"),
    ("AWS_CONTAINER_CREDENTIALS_RELATIVE_URI", "amazon-bedrock"),
    ("AWS_CONTAINER_CREDENTIALS_FULL_URI", "amazon-bedrock"),
    ("GOOGLE_CLOUD_PROJECT", "google-vertex"),
    ("GCP_PROJECT", "google-vertex"),
    ("GCLOUD_PROJECT", "google-vertex"),
    ("GOOGLE_CLOUD_PROJECT", "google-vertex-anthropic"),
    ("GCP_PROJECT", "google-vertex-anthropic"),
    ("GCLOUD_PROJECT", "google-vertex-anthropic"),
];

type Env<'a> = &'a dyn Fn(&str) -> Option<String>;

/// The names of the variables with its key.
#[derive(Deserialize)]
struct Provider {
    env: Vec<String>,
}

/// A login in auth.json. The keys and tokens in it are not even read.
#[derive(Deserialize)]
struct Login {
    #[serde(rename = "type")]
    kind: String,
}

/// The file for an opencode that gets this environment, folder and arguments. It is put in `out`.
pub fn short_list(env: Env, cwd: &Path, args: &[String], out: &Path) -> Option<String> {
    let first = args.first().map_or("", String::as_str);
    // With another address opencode keeps the full list in another file.
    if env(PATH).is_some() || env("OPENCODE_MODELS_URL").is_some() || NEED_ALL.contains(&first) {
        return None;
    }
    let home = PathBuf::from(env(if cfg!(windows) { "USERPROFILE" } else { "HOME" })?);
    let folder = |name: &str, usual: &str| {
        let base = env(name).filter(|dir| !dir.is_empty());
        base.map_or_else(|| home.join(usual), PathBuf::from)
            .join("opencode")
    };
    let full = fs::read_to_string(folder("XDG_CACHE_HOME", ".cache").join("models.json")).ok()?;
    let mut full: BTreeMap<String, &RawValue> = serde_json::from_str(&full).ok()?;

    let mut used = BTreeSet::new();
    let logins = match env("OPENCODE_AUTH_CONTENT") {
        Some(text) => Some(text),
        None => read(&folder("XDG_DATA_HOME", ".local/share").join("auth.json"))?,
    };
    if let Some(text) = logins {
        let logins: HashMap<String, Login> = serde_json::from_str(&text).ok()?;
        // Such a login brings a config from a server, with providers that are not known here.
        if logins.values().any(|login| login.kind == "wellknown") {
            return None;
        }
        used.extend(logins.into_keys());
    }
    let config = folder("XDG_CONFIG_HOME", ".config");
    for text in configs(env, &home, &config, cwd, args)? {
        named(&serde_json::from_str(&plain(&text)).ok()?, &mut used);
    }
    let is_set = |name: &str| env(name).is_some_and(|value| !value.is_empty());
    let logged_in = LOGINS.iter().filter(|(name, _)| is_set(name));
    used.extend(logged_in.map(|(_, id)| id.to_string()));
    for (id, provider) in &full {
        let provider: Provider = serde_json::from_str(provider.get()).ok()?;
        if provider.env.iter().any(|name| is_set(name)) {
            used.insert(id.clone());
        }
    }

    // A provider that is only in the config brings its own models.
    if !used.iter().any(|id| full.contains_key(id)) {
        return None;
    }
    full.retain(|id, _| id == ALWAYS || used.contains(id));
    // A session that runs reads its file again now and then, so another choice of providers gets another file.
    // ponytail: they are never deleted; each is small, and there is one for each combination in use.
    let ids: Vec<&str> = full.keys().map(String::as_str).collect();
    let name = crate::hex(&Sha256::digest(ids.join("\n"))[..6]);
    let file = out.join(format!("opencode-models-{name}.json"));
    replace(&file, &serde_json::to_string(&full).ok()?).ok()?;
    Some(file.to_str()?.into())
}

/// The context window of each model that opencode knows, by "provider/model".
pub type Windows = HashMap<String, u64>;

/// Reads them again only when a file changed, as the full list is large.
/// ponytail: only the list and the user's own config; a maximum set in the config of a project is not seen.
pub struct WindowReader {
    files: Vec<PathBuf>,
    seen: Vec<Option<SystemTime>>,
    known: Arc<Windows>,
}

impl WindowReader {
    pub fn new(env: Env, home: &Path) -> Self {
        let set = |name: &str| env(name).filter(|value| !value.is_empty());
        let folder = |name: &str, usual: &str| {
            let base = set(name).map_or_else(|| home.join(usual), PathBuf::from);
            base.join("opencode")
        };
        let list = folder("XDG_CACHE_HOME", ".cache").join("models.json");
        let config = folder("XDG_CONFIG_HOME", ".config");
        // The later one wins.
        let configs = ["config.json", "opencode.json", "opencode.jsonc"];
        let mut files = vec![set(PATH).map_or(list, PathBuf::from)];
        files.extend(configs.map(|name| config.join(name)));
        Self {
            files,
            seen: Vec::new(),
            known: Arc::default(),
        }
    }

    pub fn read(&mut self) -> Arc<Windows> {
        let time = |file: &PathBuf| fs::metadata(file).and_then(|m| m.modified()).ok();
        let seen: Vec<_> = self.files.iter().map(time).collect();
        if seen != self.seen {
            let mut found = Windows::new();
            for (i, file) in self.files.iter().enumerate() {
                let text = fs::read_to_string(file).unwrap_or_default();
                windows_in(&if i == 0 { text } else { plain(&text) }, i > 0, &mut found);
            }
            self.known = Arc::new(found);
            self.seen = seen;
        }
        self.known.clone()
    }
}

fn windows_in(text: &str, config: bool, found: &mut Windows) {
    #[derive(Default, Deserialize)]
    #[serde(default)]
    struct Limit {
        context: f64,
    }
    #[derive(Default, Deserialize)]
    #[serde(default)]
    struct Model {
        limit: Option<Limit>,
    }
    #[derive(Default, Deserialize)]
    #[serde(default)]
    struct Maker {
        models: HashMap<String, Model>,
    }
    #[derive(Default, Deserialize)]
    #[serde(default)]
    struct Config {
        provider: HashMap<String, Maker>,
    }
    let makers = if config {
        serde_json::from_str::<Config>(text).map(|c| c.provider)
    } else {
        serde_json::from_str(text)
    };
    for (id, maker) in makers.unwrap_or_default() {
        for (model, facts) in maker.models {
            if let Some(max) = facts.limit.map(|l| l.context as u64).filter(|n| *n > 0) {
                found.insert(format!("{id}/{model}"), max);
            }
        }
    }
}

/// Some(None) if there is no such file, None if it cannot be read.
fn read(file: &Path) -> Option<Option<String>> {
    match fs::read_to_string(file) {
        Ok(text) => Some(Some(text)),
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            Some(None)
        }
        Err(_) => None,
    }
}

/// Every config that opencode may read. It stops at the root of the project, but one too many does no harm.
fn configs(
    env: Env,
    home: &Path,
    config: &Path,
    cwd: &Path,
    args: &[String],
) -> Option<Vec<String>> {
    let mut dirs = vec![config.to_path_buf(), home.join(".opencode")];
    dirs.extend(env("OPENCODE_CONFIG_DIR").map(PathBuf::from));
    dirs.extend(env("ProgramData").map(|dir| Path::new(&dir).join("opencode")));
    // An argument can be the folder to work in.
    let given = args.iter().map(|arg| cwd.join(arg));
    for start in given.filter(|dir| dir.is_dir()).chain([cwd.into()]) {
        for dir in start.ancestors() {
            dirs.extend([dir.into(), dir.join(".opencode")]);
        }
    }
    let mut files = vec![config.join("config.json")];
    files.extend(env("OPENCODE_CONFIG").map(PathBuf::from));
    for dir in dirs {
        files.extend([dir.join("opencode.json"), dir.join("opencode.jsonc")]);
    }
    let mut found = Vec::from_iter(env("OPENCODE_CONFIG_CONTENT"));
    for file in files {
        found.extend(read(&file)?);
    }
    Some(found)
}

/// The providers that a config sets up or takes a model from.
fn named(config: &Value, used: &mut BTreeSet<String>) {
    let of = |value: &Value| value.as_object().cloned().unwrap_or_default();
    used.extend(of(&config["provider"]).into_iter().map(|(id, _)| id));
    let mut models = vec![config["model"].clone(), config["small_model"].clone()];
    for kind in ["agent", "mode", "command"] {
        models.extend(of(&config[kind]).values().map(|one| one["model"].clone()));
    }
    let ids = models.iter().filter_map(|m| m.as_str()?.split_once('/'));
    used.extend(ids.map(|(id, _)| id.to_string()));
}

/// JSON with comments and trailing commas, as opencode takes it, without them.
fn plain(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.trim_start_matches('\u{feff}').chars().peekable();
    let mut quoted = false;
    while let Some(c) = chars.next() {
        match (c, chars.peek()) {
            _ if quoted => {
                out.push(c);
                match c {
                    '\\' => out.extend(chars.next()),
                    _ => quoted = c != '"',
                }
            }
            ('/', Some('/')) => while chars.next_if(|c| *c != '\n').is_some() {},
            ('/', Some('*')) => {
                chars.next();
                let mut last = ' ';
                for c in chars.by_ref() {
                    if (last, c) == ('*', '/') {
                        break;
                    }
                    last = c;
                }
            }
            _ => {
                if matches!(c, '}' | ']') && out.trim_end().ends_with(',') {
                    out.truncate(out.trim_end().len() - 1);
                }
                quoted = c == '"';
                out.push(c);
            }
        }
    }
    out
}

/// In one step, because an opencode that runs can read it at any moment.
fn replace(file: &Path, text: &str) -> io::Result<()> {
    if fs::read(file).is_ok_and(|old| old == text.as_bytes()) {
        return Ok(());
    }
    let draft = file.with_extension(format!("{}.tmp", std::process::id()));
    let done = fs::write(&draft, text).and_then(|()| fs::rename(&draft, file));
    if done.is_err() {
        let _ = fs::remove_file(&draft);
    }
    done
}

#[cfg(test)]
mod tests {
    use super::*;

    const FULL: &str = r#"{"alibaba":{"env":["ALI_KEY"],"models":{"q":{"cost":1.10}}},"openai":{"env":["OPENAI_API_KEY"]},
        "opencode":{"env":["OPENCODE_API_KEY"]},"amazon-bedrock":{"env":["AWS_REGION"]},"other":{"env":[]}}"#;

    struct Lab {
        home: PathBuf,
        vars: Vec<(&'static str, String)>,
        args: Vec<String>,
    }

    impl Lab {
        fn new(name: &str) -> Self {
            let home = std::env::temp_dir().join(format!("models-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&home);
            let lab = Self {
                vars: vec![
                    ("USERPROFILE", home.to_str().unwrap().into()),
                    ("HOME", home.to_str().unwrap().into()),
                ],
                home,
                args: Vec::new(),
            };
            lab.put(".cache/opencode/models.json", FULL);
            fs::create_dir_all(lab.home.join("out")).unwrap();
            fs::create_dir_all(lab.home.join("work/sub")).unwrap();
            lab
        }

        fn put(&self, file: &str, text: &str) {
            let file = self.home.join(file);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, text).unwrap();
        }

        fn login(&self, text: &str) {
            self.put(".local/share/opencode/auth.json", text);
        }

        fn file(&self) -> Option<String> {
            let env = |name: &str| {
                let found = self.vars.iter().find(|(key, _)| *key == name);
                found.map(|(_, value)| value.clone())
            };
            let out = self.home.join("out");
            short_list(&env, &self.home.join("work/sub"), &self.args, &out)
        }

        /// The providers in the list; "-" without one.
        fn ids(&self) -> String {
            let Some(file) = self.file() else {
                return "-".into();
            };
            let list: BTreeMap<String, Value> =
                serde_json::from_str(&fs::read_to_string(file).unwrap()).unwrap();
            list.into_keys().collect::<Vec<_>>().join(" ")
        }
    }

    impl Drop for Lab {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.home);
        }
    }

    #[test]
    fn takes_the_window_of_a_model_from_the_list_and_the_config() {
        let lab = Lab::new("windows");
        let env = |_: &str| None;
        let mut reader = WindowReader::new(&env, &lab.home);
        assert!(reader.read().is_empty(), "a list without limits");
        lab.put(
            ".cache/opencode/models.json",
            r#"{"a":{"models":{"x":{"limit":{"context":200000,"output":1}},"y":{"limit":{"context":0}},"z":{}}},"b":{"name":"no models"}}"#,
        );
        lab.put(
            ".config/opencode/opencode.jsonc",
            r#"{ // mine
              "provider": { "a": { "models": { "x": { "limit": { "context": 90000, }, } } }, "own": { "models": { "m": { "limit": { "context": 5 } } } } } }"#,
        );
        let known = reader.read();
        assert_eq!(known.get("a/x"), Some(&90_000));
        assert_eq!(known.get("own/m"), Some(&5));
        assert_eq!(known.len(), 2);
        lab.put(".config/opencode/opencode.jsonc", "broken {");
        assert_eq!(reader.read().get("a/x"), Some(&200_000));
    }

    #[test]
    fn keeps_the_providers_in_use_as_they_are() {
        let mut lab = Lab::new("use");
        assert_eq!(lab.ids(), "-", "nothing tells what is used");
        lab.login(r#"{"alibaba":{"type":"api","key":"TOP-SECRET"},"gone":{"type":"oauth"}}"#);
        assert_eq!(lab.ids(), "alibaba opencode");
        let text = fs::read_to_string(lab.file().unwrap()).unwrap();
        assert!(text.contains(r#""models":{"q":{"cost":1.10}}"#) && !text.contains("SECRET"));

        lab.put(
            ".config/opencode/opencode.jsonc",
            "\u{feff}{ // a \"comment\"\n \"provider\": { \"amazon-bedrock\": {}, /* , */ },\n \"x\": \"http://a, }\", }",
        );
        assert_eq!(lab.ids(), "alibaba amazon-bedrock opencode");
        lab.put(".config/opencode/opencode.jsonc", "{}");
        lab.put(
            "work/opencode.json",
            r#"{"agent":{"a":{"model":"openai/gpt/x"}}}"#,
        );
        assert_eq!(lab.ids(), "alibaba openai opencode", "a project above");
        fs::remove_file(lab.home.join("work/opencode.json")).unwrap();

        lab.vars.push(("OPENAI_API_KEY", "x".into()));
        lab.vars.push(("AWS_PROFILE", String::new()));
        assert_eq!(lab.ids(), "alibaba openai opencode", "a key in a variable");
        lab.vars.push(("OPENCODE_AUTH_CONTENT", "{}".into()));
        assert_eq!(lab.ids(), "openai opencode");
    }

    #[test]
    fn follows_changes_and_leaves_one_file_for_each_choice() {
        let lab = Lab::new("change");
        lab.login(r#"{"openai":{"type":"api"}}"#);
        let first = lab.file().unwrap();
        let time = || fs::metadata(&first).unwrap().modified().unwrap();
        let before = time();
        assert_eq!((lab.file().unwrap(), time()), (first.clone(), before));
        let newer = FULL.replace(
            r#"["OPENAI_API_KEY"]"#,
            r#"["OPENAI_API_KEY"],"models":{"new":{}}"#,
        );
        lab.put(".cache/opencode/models.json", &newer);
        assert_eq!(lab.file().unwrap(), first);
        assert!(fs::read_to_string(&first).unwrap().contains("new"));
        lab.login(r#"{"alibaba":{"type":"api"}}"#);
        assert_ne!(lab.file().unwrap(), first);
        assert_eq!(fs::read_dir(lab.home.join("out")).unwrap().count(), 2);
    }

    #[test]
    fn gives_none_when_the_user_chose_or_something_is_strange() {
        let mut lab = Lab::new("strange");
        let good = r#"{"openai":{"type":"api"}}"#;
        lab.login(good);
        assert_eq!(lab.ids(), "openai opencode");
        for (name, value) in [(PATH, "mine.json"), ("OPENCODE_MODELS_URL", "http://x")] {
            lab.vars.push((name, value.into()));
            assert_eq!(lab.ids(), "-", "{name}");
            lab.vars.pop();
        }
        for (args, ids) in [
            ("auth login", "-"),
            ("models", "-"),
            ("run hi", "openai opencode"),
        ] {
            lab.args = args.split(' ').map(Into::into).collect();
            assert_eq!(lab.ids(), ids, "{args}");
        }
        for text in [
            "",
            "[]",
            "{",
            r#"{"a":1}"#,
            r#"{"https://x":{"type":"wellknown"}}"#,
        ] {
            lab.login(text);
            assert_eq!(lab.ids(), "-", "login {text}");
        }
        lab.login(good);
        lab.put(".config/opencode/opencode.json", "{ nope");
        assert_eq!(lab.ids(), "-");
        lab.put(
            ".config/opencode/opencode.json",
            r#"{"provider":{"own":{}}}"#,
        );
        assert_eq!(lab.ids(), "openai opencode");
        lab.login("{}");
        assert_eq!(
            lab.ids(),
            "-",
            "only a provider that the list does not have"
        );
        lab.login(good);
        for text in ["", "[]", r#"{"openai":{}}"#, r#"{"openai":1}"#] {
            lab.put(".cache/opencode/models.json", text);
            assert_eq!(lab.ids(), "-", "list {text}");
        }
        fs::remove_file(lab.home.join(".cache/opencode/models.json")).unwrap();
        assert_eq!(lab.ids(), "-");
        lab.put(".cache/opencode/models.json", FULL);
        fs::remove_dir_all(lab.home.join("out")).unwrap();
        assert_eq!(lab.ids(), "-", "no place for it");
    }
}

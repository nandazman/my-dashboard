//! The size of the context window of each model, from the model list and the config of opencode.

use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::Arc,
    time::SystemTime,
};

use serde::Deserialize;

const PATH: &str = "OPENCODE_MODELS_PATH";

type Env<'a> = &'a dyn Fn(&str) -> Option<String>;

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

#[cfg(test)]
mod tests {
    use super::*;

    struct Lab {
        home: PathBuf,
    }

    impl Lab {
        fn new(name: &str) -> Self {
            let home = std::env::temp_dir().join(format!("models-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&home);
            Self { home }
        }

        fn put(&self, file: &str, text: &str) {
            let file = self.home.join(file);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, text).unwrap();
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
        assert!(reader.read().is_empty(), "no list");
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
}

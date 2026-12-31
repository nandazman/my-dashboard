//! How the terminals are placed: tabs, and in each a tree of split panes. A file keeps it, for every window.

use std::{
    collections::{BTreeSet, HashSet},
    fs, io,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

const MAX_TABS: usize = 32;
const MAX_PANES: usize = 64; // of all tabs
const MAX_NAME: usize = 80;

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Dir {
    /// Side by side.
    Row,
    Column,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(untagged)]
enum Node {
    Split {
        dir: Dir,
        /// The part of `a`.
        ratio: f64,
        a: Box<Node>,
        b: Box<Node>,
    },
    Pane {
        id: String,
        /// None while the user has not chosen what it shows.
        terminal: Option<String>,
    },
}

impl Node {
    /// Without the panes of terminals that are not `known`. The other half of a split takes the room.
    fn keep(self, known: &HashSet<String>) -> Option<Self> {
        match self {
            Self::Split { dir, ratio, a, b } => match (a.keep(known), b.keep(known)) {
                (Some(a), Some(b)) => Some(Self::Split {
                    dir,
                    ratio,
                    a: a.into(),
                    b: b.into(),
                }),
                (one, other) => one.or(other),
            },
            Self::Pane {
                terminal: Some(id), ..
            } if !known.contains(&id) => None,
            pane => Some(pane),
        }
    }

    /// Calls `see` with what each pane shows.
    fn each(&mut self, see: &mut impl FnMut(&mut Option<String>)) {
        match self {
            Self::Split { a, b, .. } => {
                a.each(see);
                b.each(see);
            }
            Self::Pane { terminal, .. } => see(terminal),
        }
    }

    fn shows_any(&self) -> bool {
        match self {
            Self::Split { a, b, .. } => a.shows_any() || b.shows_any(),
            Self::Pane { terminal, .. } => terminal.is_some(),
        }
    }

    /// Adds its ids and terminals. False if one is not right, or there already.
    fn check(&self, ids: &mut BTreeSet<String>, terminals: &mut BTreeSet<String>) -> bool {
        match self {
            Self::Split { ratio, a, b, .. } => {
                (0.05..=0.95).contains(ratio) && a.check(ids, terminals) && b.check(ids, terminals)
            }
            Self::Pane { id, terminal } => {
                plain(id)
                    && ids.insert(id.clone())
                    && terminal
                        .as_ref()
                        .is_none_or(|t| plain(t) && terminals.insert(t.clone()))
            }
        }
    }
}

fn plain(id: &str) -> bool {
    (1..=64).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

#[derive(Clone, Serialize, Deserialize)]
struct Tab {
    id: String,
    name: String,
    root: Node,
}

/// `rev` counts the changes, so that a window cannot undo what another one did since it read the layout.
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Layout {
    rev: u64,
    tabs: Vec<Tab>,
}

impl Layout {
    fn right(&self) -> bool {
        let (mut ids, mut terminals) = (BTreeSet::new(), BTreeSet::new());
        let name = |name: &str| {
            let length = name.chars().count();
            (1..=MAX_NAME).contains(&length) && !name.chars().any(char::is_control)
        };
        self.tabs.len() <= MAX_TABS
            && self.tabs.iter().all(|tab| {
                name(&tab.name)
                    && plain(&tab.id)
                    && ids.insert(tab.id.clone())
                    && tab.root.check(&mut ids, &mut terminals)
            })
            && ids.len() - self.tabs.len() <= MAX_PANES
    }

    /// Only the panes of `known` terminals and the empty ones. A tab that loses its last terminal goes, but
    /// one that the user made and has not filled yet stays.
    pub fn keep(mut self, known: &HashSet<String>) -> Self {
        let tabs = self.tabs.into_iter().filter_map(|tab| {
            let unfilled = !tab.root.shows_any();
            let root = tab.root.keep(known)?;
            (unfilled || root.shows_any()).then_some(Tab { root, ..tab })
        });
        self.tabs = tabs.collect();
        self
    }
}

/// Through a second file, so that a crash cannot leave half of it.
pub fn write(file: &Path, value: &impl Serialize) -> io::Result<()> {
    let draft = file.with_extension("new");
    fs::write(&draft, serde_json::to_vec(value)?)?;
    fs::rename(&draft, file)
}

pub enum Unsaved {
    /// Another window was first.
    Stale,
    Wrong,
    File(io::Error),
}

pub struct Layouts {
    file: PathBuf,
    now: Layout,
}

impl Layouts {
    /// Empty if there is no file, or not a right one.
    pub fn load(file: PathBuf) -> Self {
        let text = fs::read(&file).unwrap_or_default();
        let now = serde_json::from_slice::<Layout>(&text).ok();
        let now = now.filter(Layout::right).unwrap_or_default();
        Self { file, now }
    }

    pub fn now(&self) -> Layout {
        self.now.clone()
    }

    /// The terminals that have a pane.
    pub fn terminals(&self) -> HashSet<String> {
        let mut found = HashSet::new();
        for tab in &mut self.now().tabs {
            tab.root
                .each(&mut |terminal| found.extend(terminal.clone()));
        }
        found
    }

    /// After a restart: only the panes of `known` terminals and, as empty ones, those of `lost` terminals.
    /// Saved only if there are such: a server on another port, which has none, must not empty the shared file.
    pub fn reopened(&mut self, known: &HashSet<String>, lost: &HashSet<String>) {
        self.now = self.now().keep(&(known | lost));
        for tab in &mut self.now.tabs {
            tab.root
                .each(&mut |terminal| *terminal = terminal.take().filter(|id| !lost.contains(id)));
        }
        if !lost.is_empty() {
            // If this fails, the next change saves it.
            let _ = write(&self.file, &self.now);
        }
    }

    /// Changes nothing if it cannot be saved. `next.rev` is that of the layout which was changed.
    pub fn set(&mut self, next: Layout, known: &HashSet<String>) -> Result<(), Unsaved> {
        if next.rev != self.now.rev {
            return Err(Unsaved::Stale);
        }
        if !next.right() {
            return Err(Unsaved::Wrong);
        }
        let mut next = next.keep(known);
        next.rev += 1;
        write(&self.file, &next).map_err(Unsaved::File)?;
        self.now = next;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn layout(root: Value) -> Option<Layout> {
        let text = json!({ "rev": 0, "tabs": [{ "id": "t", "name": "my api", "root": root }] });
        serde_json::from_value(text).ok()
    }

    fn split(ratio: f64, a: Value, b: Value) -> Value {
        json!({ "dir": "row", "ratio": ratio, "a": a, "b": b })
    }

    #[test]
    fn refuses_what_is_not_a_layout() {
        let (a, b) = (
            json!({ "id": "1", "terminal": "x" }),
            json!({ "id": "2", "terminal": null }),
        );
        let right = |root| layout(root).is_some_and(|l| l.right());
        let named = |name: &str| {
            let mut tab = layout(a.clone()).unwrap();
            tab.tabs[0].name = name.into();
            tab.right()
        };
        assert!(named(&"é".repeat(MAX_NAME)) && named("<b>&\"'"));
        assert!(!named("") && !named("a\nb") && !named(&"é".repeat(MAX_NAME + 1)));
        assert!(right(split(0.5, a.clone(), b.clone())));
        for wrong in [
            json!(null),
            json!({ "id": "../1", "terminal": "x" }),
            json!({ "id": "1", "terminal": "C:\\x" }),
            split(0.0, a.clone(), b.clone()),
            split(0.5, a.clone(), a.clone()),
            split(0.5, a.clone(), json!({ "id": "2", "terminal": "x" })),
            json!({ "dir": "up", "ratio": 0.5, "a": a, "b": b }),
        ] {
            assert!(!right(wrong.clone()), "{wrong}");
        }
        let mut many = json!({ "id": "p", "terminal": null });
        for n in 0..MAX_PANES {
            many = split(0.5, json!({ "id": n.to_string(), "terminal": null }), many);
        }
        assert!(!right(many));
    }

    #[test]
    fn a_pane_whose_terminal_is_gone_leaves_its_room_to_the_other() {
        let pane = |id: &str, terminal: Value| json!({ "id": id, "terminal": terminal });
        let empty = pane("3", Value::Null);
        let right = split(0.3, pane("2", json!("y")), empty.clone());
        let all = layout(split(0.5, pane("1", json!("x")), right.clone())).unwrap();
        let known = |ids: &[&str]| ids.iter().map(|id| id.to_string()).collect();
        let kept = json!(all.clone().keep(&known(&["y"])));
        assert_eq!(kept["tabs"][0]["root"], right);
        let kept = json!(all.clone().keep(&known(&["x"])));
        assert_eq!(kept["tabs"][0]["root"]["b"], empty);
        assert_eq!(json!(all.clone().keep(&known(&[])))["tabs"], json!([]));
        let unfilled = layout(empty.clone()).unwrap().keep(&known(&[]));
        assert_eq!(json!(unfilled)["tabs"][0]["root"], empty);

        // After a restart that could not reopen "y".
        let mut layouts = Layouts {
            file: PathBuf::new(),
            now: all,
        };
        assert_eq!(layouts.terminals(), known(&["x", "y"]));
        layouts.reopened(&known(&[]), &known(&["y"]));
        let blank = split(0.3, pane("2", Value::Null), empty);
        assert_eq!(json!(layouts.now())["tabs"][0]["root"], blank);
    }
}

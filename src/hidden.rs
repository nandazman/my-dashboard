//! The sessions that the user hid, for the page and the sprite. A file keeps them: a session that is hidden
//! only leaves the lists, and nothing of it is deleted.

use std::{collections::BTreeSet, fs, io, path::PathBuf};

pub struct Hidden {
    file: PathBuf,
    ids: BTreeSet<String>,
}

impl Hidden {
    /// None are hidden if there is no file, or not a right one.
    pub fn load(file: PathBuf) -> Self {
        let text = fs::read(&file).unwrap_or_default();
        let ids = serde_json::from_slice(&text).unwrap_or_default();
        Self { file, ids }
    }

    pub fn has(&self, id: &str) -> bool {
        self.ids.contains(id)
    }

    /// Changes nothing if it cannot be saved.
    pub fn set(&mut self, sessions: Vec<String>, hidden: bool) -> io::Result<()> {
        let mut ids = self.ids.clone();
        for id in sessions {
            if hidden {
                ids.insert(id);
            } else {
                ids.remove(&id);
            }
        }
        // Through a second file, so that a crash cannot leave half of it.
        let draft = self.file.with_extension("new");
        fs::write(&draft, serde_json::to_vec(&ids)?)?;
        fs::rename(&draft, &self.file)?;
        self.ids = ids;
        Ok(())
    }
}

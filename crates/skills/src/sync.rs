//! Links every skill into the folders the tools read, so they all see the same set.

use std::{
    collections::HashSet,
    fs, io,
    path::{Path, PathBuf},
};

use crate::inventory::{Skill, frontmatter, inventory, join, list};

/// Destination folder -> the tool whose skills it completes. .agents is also read by Codex, Cursor and opencode.
const DESTINATIONS: [(&str, &str); 4] = [
    (".claude/skills", "Claude Code"),
    (".agents/skills", "Codex"),
    (".kiro/skills", "Kiro"),
    (".gemini/skills", "Gemini"),
];

pub struct SkillSync {
    /// The home folder whose skill folders are read and written.
    pub home: PathBuf,
    /// The list of links made, so they can be removed (sync-links.json).
    pub manifest: PathBuf,
}

#[derive(Debug, Default)]
pub struct SyncReport {
    /// Destination folder and the number of links it needs or got.
    pub folders: Vec<(&'static str, usize)>,
    /// Real copies that differ from the Claude version. Only filled by `preview`.
    pub differs: Vec<PathBuf>,
}

impl SkillSync {
    fn made(&self) -> io::Result<Vec<String>> {
        match fs::read(&self.manifest) {
            Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(e) => Err(e),
        }
    }

    /// Counts the links `apply` would make. Changes nothing.
    pub fn preview(&self) -> io::Result<SyncReport> {
        self.made()?;
        let mut report = self.link(None)?;
        report.differs = self.differs();
        Ok(report)
    }

    /// Creates the links and records them in the manifest.
    pub fn apply(&self) -> io::Result<SyncReport> {
        let mut made = self.made()?;
        let report = self.link(Some(&mut made))?;
        fs::write(&self.manifest, to_json(&made)?)?;
        Ok(report)
    }

    /// Deletes the recorded links. Only ever removes links, never a real folder.
    /// Returns the number of recorded links.
    pub fn remove(&self) -> io::Result<usize> {
        let made = self.made()?;
        for link in &made {
            let link = Path::new(link);
            match fs::symlink_metadata(link) {
                Ok(m) if m.file_type().is_symlink() => unlink(link)?,
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            }
        }
        match fs::remove_file(&self.manifest) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(made.len()),
        }
    }

    fn link(&self, mut made: Option<&mut Vec<String>>) -> io::Result<SyncReport> {
        // Built-ins belong to their own tool. The gstack folder is a whole repository, not one skill.
        let skills: Vec<Skill> = inventory(&self.home)
            .into_iter()
            .filter(|s| {
                !s.source.contains("built-in")
                    && s.file
                        .parent()
                        .and_then(Path::file_name)
                        .is_none_or(|n| n != "gstack")
            })
            .collect();

        let mut report = SyncReport::default();
        for (folder, tool) in DESTINATIONS {
            let root = join(&self.home, folder);
            let mut taken: HashSet<String> = list(&root).into_iter().collect();
            // Claude already has plugin skills as plugin:name, and the claude-code skill is for calling Claude from other tools.
            if tool == "Claude Code" {
                for s in skills.iter().filter(|s| s.source.starts_with("plugin:")) {
                    taken.extend(s.name.split(':').nth(1).map(String::from));
                }
                taken.insert("claude-code".into());
            }
            let mut count = 0;
            for skill in skills.iter().filter(|s| !s.tools.contains(&tool)) {
                let source = real(skill.file.parent().unwrap_or(&skill.file))?;
                let meta = frontmatter(&String::from_utf8_lossy(&fs::read(&skill.file)?));
                let name = if meta.name.is_empty() {
                    source
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned()
                } else {
                    meta.name
                };
                let dir = safe_name(&name);
                if !taken.insert(dir.clone()) {
                    continue;
                }
                count += 1;
                if let Some(made) = made.as_deref_mut() {
                    fs::create_dir_all(&root)?;
                    // A synced skill can share its name with one in .claude/skills. That one wins.
                    let own = join(&self.home, ".claude/skills").join(&dir);
                    let target = if own.join("SKILL.md").exists() {
                        real(&own)?
                    } else {
                        source
                    };
                    let link = root.join(&dir);
                    symlink(&target, &link)?;
                    made.push(link.to_string_lossy().into_owned());
                }
            }
            report.folders.push((folder, count));
        }
        Ok(report)
    }

    /// Real copies never follow the Claude version, so report the ones that drifted. Report only.
    fn differs(&self) -> Vec<PathBuf> {
        let text = |dir: &Path| {
            let bytes = fs::read(dir.join("SKILL.md")).ok()?;
            let text = String::from_utf8_lossy(&bytes).replace("\r\n", "\n");
            Some(
                text.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
                    .to_string(),
            )
        };
        let mut found = Vec::new();
        for folder in [
            ".agents/skills",
            ".codex/skills",
            ".cursor/skills",
            ".config/opencode/skills",
            ".kiro/skills",
            ".gemini/skills",
        ] {
            let root = join(&self.home, folder);
            for entry in fs::read_dir(&root).into_iter().flatten().flatten() {
                // A junction is not a directory here.
                if !entry.file_type().is_ok_and(|t| t.is_dir()) {
                    continue;
                }
                let claude = join(&self.home, ".claude/skills").join(entry.file_name());
                if let (Some(copy), Some(claude)) = (text(&entry.path()), text(&claude))
                    && copy != claude
                {
                    found.push(entry.path());
                }
            }
        }
        found
    }
}

/// `name.replace(/[^\w.-]/g, '-')`, which counts UTF-16 units.
fn safe_name(name: &str) -> String {
    let mut dir = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-') {
            dir.push(c);
        } else {
            dir.extend(std::iter::repeat_n('-', c.len_utf16()));
        }
    }
    dir
}

/// `JSON.stringify(made, null, 1)`.
fn to_json(made: &[String]) -> io::Result<Vec<u8>> {
    use serde::Serialize;
    let mut out = Vec::new();
    let format = serde_json::ser::PrettyFormatter::with_indent(b" ");
    made.serialize(&mut serde_json::Serializer::with_formatter(
        &mut out, format,
    ))?;
    Ok(out)
}

/// The real path, without the `\\?\` prefix that a junction target must not carry.
fn real(path: &Path) -> io::Result<PathBuf> {
    let full = fs::canonicalize(path)?;
    let plain = full.to_str().and_then(|s| {
        let rest = s.strip_prefix(r"\\?\")?;
        (rest.as_bytes().get(1) == Some(&b':')).then(|| PathBuf::from(rest))
    });
    Ok(plain.unwrap_or(full))
}

/// A junction needs no admin rights on Windows.
#[cfg(windows)]
fn symlink(target: &Path, link: &Path) -> io::Result<()> {
    // junction::create would reuse an existing empty folder; Node fails on any existing path.
    if fs::symlink_metadata(link).is_ok() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("already exists: {}", link.display()),
        ));
    }
    junction::create(target, link)
}

#[cfg(not(windows))]
fn symlink(target: &Path, link: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

/// Removes the link itself, never what it points to.
fn unlink(link: &Path) -> io::Result<()> {
    // A junction is removed as a folder, which fails on a real folder with content.
    fs::remove_dir(link).or_else(|_| fs::remove_file(link))
}

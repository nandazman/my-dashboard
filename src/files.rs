//! What may be done with a file that a sub-agent wrote: preview it, open it in the
//! browser, or open its folder.
//! The paths come from the logs. They are still checked here, because an agent can write anywhere.

use std::{
    fs, io,
    path::{MAIN_SEPARATOR, Path, PathBuf},
    process::Command,
    sync::LazyLock,
    time::SystemTime,
};

use regex::Regex;

use crate::{js, open_session};

const WINDOWS: bool = cfg!(windows);
const MAX_FILE: u64 = 10 * 1024 * 1024;

pub fn key_of(file: &str) -> String {
    if WINDOWS {
        file.to_lowercase()
    } else {
        file.into()
    }
}

fn type_of(file: &str) -> Option<(&'static str, &'static str)> {
    Some(match js::extension(file).as_str() {
        ".html" | ".htm" => ("html", "text/html; charset=utf-8"),
        ".png" => ("image", "image/png"),
        ".jpg" | ".jpeg" => ("image", "image/jpeg"),
        ".gif" => ("image", "image/gif"),
        ".webp" => ("image", "image/webp"),
        ".svg" => ("image", "image/svg+xml"),
        _ => return None,
    })
}

/// Folders and files that hold keys or passwords. Too strict is fine: it only costs a preview.
pub(crate) fn is_secret(file: &str) -> bool {
    static PART: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^(\.env.*|\.ssh|\.aws|\.azure|\.gnupg|\.kube|\.docker|gcloud|\.?(credentials?|secrets?))$").unwrap()
    });
    static NAME: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)credential|secret|password|tokens?([^a-z]|$)|^id_(rsa|dsa|ecdsa|ed25519)|^[._](npmrc|netrc|pypirc|pgpass|htpasswd|git-credentials)|\.(env|pem|key|crt|cer|der|p12|pfx|jks|keystore|kdbx|ppk|gpg|asc)(\.|$)").unwrap()
    });
    file.split(['\\', '/']).any(|part| PART.is_match(part)) || NAME.is_match(js::basename(file))
}

/// A full path on a drive of this computer. Not \\server\share, and no second colon, which names a hidden stream.
pub(crate) fn is_local(file: &str) -> bool {
    let b = file.as_bytes();
    if WINDOWS {
        b.len() >= 3
            && b[0].is_ascii_alphabetic()
            && b[1] == b':'
            && matches!(b[2], b'\\' | b'/')
            && !file[3..].contains(':')
    } else {
        file.starts_with('/') && !file.starts_with("//")
    }
}

/// The path without the `\\?\` that Windows puts before it.
pub(crate) fn plain(path: &Path) -> String {
    let path = path.to_string_lossy();
    match path.strip_prefix(r"\\?\UNC\") {
        Some(share) => format!(r"\\{share}"),
        None => path.strip_prefix(r"\\?\").unwrap_or(&path).into(),
    }
}

/// The path with its links followed one by one, or None. Following a link to a network path would
/// contact that computer and send it the user's name and password hash, so each target is checked first.
#[cfg(windows)]
fn followed(file: &str) -> Option<String> {
    let mut at = file.to_string();
    for _ in 0..40 {
        if !is_local(&at) {
            return None;
        }
        at = js::normalize(&at);
        let (root, rest) = at.split_at(3);
        let mut dir = PathBuf::from(root);
        let mut parts = rest.split(['/', MAIN_SEPARATOR]).filter(|p| !p.is_empty());
        let mut target = None;
        for part in parts.by_ref() {
            dir.push(part);
            if fs::symlink_metadata(&dir).ok()?.is_symlink() {
                let link = plain(&fs::read_link(&dir).ok()?);
                // A drive mounted in a folder. It has no letter, and is on this computer.
                if !link.starts_with("Volume{") {
                    target = Some(dir.parent()?.join(link));
                    break;
                }
            }
        }
        let Some(mut next) = target else {
            return Some(at);
        };
        next.extend(parts);
        at = next.to_str()?.into();
    }
    None
}

/// The real path of an existing local file or folder, or None.
pub fn local_path(file: &str) -> Option<String> {
    #[cfg(windows)]
    let real = plain(&fs::canonicalize(followed(file)?).ok()?);
    #[cfg(unix)]
    let real = {
        if !is_local(file) {
            return None;
        }
        fs::canonicalize(file)
            .ok()?
            .into_os_string()
            .into_string()
            .ok()?
    };
    is_local(&real).then_some(real)
}

pub struct Shown {
    pub real: PathBuf,
    pub preview: &'static str,
    pub content_type: &'static str,
}

/// None unless the file may be shown now. Links are followed first, so the checks see the real file.
pub fn previewable(file: &str) -> Option<Shown> {
    let allowed = |f: &str| type_of(f).filter(|_| is_local(f) && !is_secret(f));
    allowed(file)?;
    let real = local_path(file)?;
    let (preview, content_type) = allowed(&real)?;
    let info = fs::metadata(&real).ok()?;
    (info.is_file() && info.len() <= MAX_FILE).then(|| Shown {
        real: real.into(),
        preview,
        content_type,
    })
}

/// The same, for a file that is only named in a text: it must also be in one of these folders.
pub fn previewable_in(file: &str, folders: &[Option<&str>]) -> Option<Shown> {
    let found = previewable(file)?;
    let real = key_of(&found.real.to_string_lossy());
    let inside = |dir: &str| {
        let root = key_of(&local_path(dir)?);
        let rest = real.strip_prefix(root.trim_end_matches(MAIN_SEPARATOR))?;
        rest.starts_with(MAIN_SEPARATOR).then_some(())
    };
    let any = folders.iter().flatten().any(|dir| inside(dir).is_some());
    any.then_some(found)
}

/// A folder in which a session wrote a file. An image in it may be shown when a text only names it.
pub struct Root {
    /// The real path (lowercase on Windows), with a separator at the end.
    dir: String,
    /// Also what is in its subfolders.
    deep: bool,
}

/// None if the folder is gone, or is reached through a link: that can point to another place by now.
/// A drive and a folder that holds the user's profile are too broad, so they count without subfolders.
pub fn root_of(written: &str) -> Option<Root> {
    let named = folder_of(written)?;
    let real = local_path(&named)?;
    let dir = ended(&real);
    if ended(&js::normalize(&named)) != dir {
        return None;
    }
    let deep = !is_broad(Path::new(&real));
    Some(Root { dir, deep })
}

/// Lowercase on Windows, with a separator at the end.
fn ended(dir: &str) -> String {
    let dir = key_of(dir.trim_end_matches(MAIN_SEPARATOR));
    format!("{dir}{MAIN_SEPARATOR}")
}

/// A drive, or a folder that holds the user's profile. `real` must be a real path.
fn is_broad(real: &Path) -> bool {
    let profile = std::env::home_dir().and_then(|home| local_path(home.to_str()?));
    let dir = ended(&real.to_string_lossy());
    real.parent().is_none() || profile.is_none_or(|home| ended(&home).starts_with(&dir))
}

/// The git repository in which a session wrote a file: the nearest folder with a `.git`, which is a file
/// in a worktree. None under the same conditions as root_of, or if that folder is too broad.
pub fn repository_of(written: &str) -> Option<Root> {
    let folder = root_of(written)?.dir;
    // The link itself is looked at, and not followed.
    let has_git = |dir: &&Path| fs::symlink_metadata(dir.join(".git")).is_ok();
    let found = Path::new(&folder).ancestors().find(has_git)?;
    (!is_broad(found)).then(|| Root {
        dir: ended(&found.to_string_lossy()),
        deep: true,
    })
}

/// For an image that is only named in a text: it must be in one of these folders.
pub fn image_in(file: &str, roots: &[Root]) -> Option<Shown> {
    let found = previewable(file).filter(|f| f.preview == "image")?;
    let real = key_of(&found.real.to_string_lossy());
    let inside = |root: &Root| {
        let rest = real.strip_prefix(&root.dir);
        rest.is_some_and(|rest| root.deep || !rest.contains(MAIN_SEPARATOR))
    };
    roots.iter().any(inside).then_some(found)
}

/// When the file was created and last changed, as the disk tells it.
pub fn times(file: &str) -> [Option<String>; 2] {
    let info = local_path(file).and_then(|real| fs::metadata(real).ok());
    let text = |time: io::Result<SystemTime>| time.ok().map(|t| js::iso(js::ms(t)));
    info.map_or([None, None], |i| [text(i.created()), text(i.modified())])
}

/// "file", "folder" or "missing". "unchecked" for a path that is not on this computer, which is never looked up.
pub fn state_of(file: &str) -> &'static str {
    if !is_local(file) {
        return "unchecked";
    }
    match local_path(file).and_then(|real| fs::metadata(real).ok()) {
        Some(info) if info.is_dir() => "folder",
        Some(_) => "file",
        None => "missing",
    }
}

/// The existing local folder that holds the file, or None.
pub fn folder_of(file: &str) -> Option<String> {
    if !is_local(file) {
        return None;
    }
    let dir = Path::new(file).parent()?.to_str()?;
    local_folder(dir)
}

/// The folder itself if it exists on this computer, or None.
pub fn local_folder(dir: &str) -> Option<String> {
    Path::new(&local_path(dir)?).is_dir().then(|| dir.into())
}

/// The real path of a folder that the user picked for a new session, or why it cannot be used.
/// Files in the folder of a session get a preview, so a folder that holds too much is refused.
pub fn for_session(dir: &str) -> Result<String, &'static str> {
    let real = local_path(dir).filter(|real| Path::new(real).is_dir());
    let real = real.ok_or("That folder no longer exists, or is not on this computer.")?;
    if is_broad(Path::new(&real)) {
        return Err(
            "A whole drive, or a folder that holds your user profile, is too much for a session. Choose a folder inside it.",
        );
    }
    Ok(real)
}

/// Explorer runs a file it is given, so pass only a folder from folder_of().
/// OPEN_FOLDER_CMD, a JSON array, replaces Explorer in tests.
pub fn open_folder(dir: &str) -> io::Result<()> {
    let fake = open_session::command_from("OPEN_FOLDER_CMD")?;
    let mut command = match &fake {
        Some(fake) => {
            let mut command = Command::new(skills::program(&fake[0])?);
            command.args(&fake[1..]);
            command
        }
        #[cfg(windows)]
        None => Command::new(skills::program("explorer.exe")?),
        #[cfg(unix)]
        None => Command::new(skills::program("xdg-open")?),
    };
    #[cfg(windows)]
    if fake.is_none() && !dir.ends_with('\\') {
        use std::os::windows::process::CommandExt;
        // Explorer splits an unquoted path at a comma, and Rust quotes only for spaces.
        // A Windows path cannot hold a quote.
        command.raw_arg(format!("\"{dir}\""));
        return open_session::detach(command);
    }
    command.arg(dir);
    open_session::detach(command)
}

/// `C:\...\brave.exe`, `--single-argument` and the address, from the registry line
/// `"C:\...\brave.exe" --single-argument %1`.
#[cfg(any(test, windows))]
fn browser_args(line: &str, url: &str) -> Option<Vec<String>> {
    static PART: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#""([^"]*)"|(\S+)"#).unwrap());
    static PROGRAM: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)^[a-z]:\\.*\.exe$").unwrap());
    let parts: Vec<&str> = PART
        .captures_iter(line)
        .filter_map(|c| c.get(1).or_else(|| c.get(2)))
        .map(|m| m.as_str())
        .collect();
    if !PROGRAM.is_match(parts.first()?) || !parts.contains(&"%1") {
        return None;
    }
    let filled = parts.iter().map(|p| if *p == "%1" { url } else { p });
    Some(filled.map(Into::into).collect())
}

/// A text value of the registry.
#[cfg(windows)]
fn registry(
    key: &str,
    name: &str,
    root: windows_sys::Win32::System::Registry::HKEY,
) -> Option<String> {
    use windows_sys::Win32::System::Registry::{RRF_RT_REG_SZ, RegGetValueW};
    let wide = |s: &str| -> Vec<u16> { s.encode_utf16().chain([0]).collect() };
    let (key, name) = (wide(key), wide(name));
    let mut text = [0u16; 2048];
    let mut bytes = size_of_val(&text) as u32;
    // SAFETY: both strings end in 0, and `bytes` is the size of `text`.
    let failed = unsafe {
        RegGetValueW(
            root,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_SZ, // with the variables of a REG_EXPAND_SZ filled in
            std::ptr::null_mut(),
            text.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    let text = &text[..text.iter().position(|c| *c == 0)?];
    (failed == 0).then(|| String::from_utf16_lossy(text))
}

/// The program for https links. The program for .html files can be another one, such as an editor.
#[cfg(windows)]
fn default_browser(url: &str) -> Option<Vec<String>> {
    use windows_sys::Win32::System::Registry::{HKEY_CLASSES_ROOT, HKEY_CURRENT_USER};
    const CHOICE: &str =
        r"Software\Microsoft\Windows\Shell\Associations\UrlAssociations\https\UserChoice";
    let id = registry(CHOICE, "ProgId", HKEY_CURRENT_USER)?;
    let plain = |c: char| c.is_ascii_alphanumeric() || "_.-".contains(c);
    if id.is_empty() || !id.chars().all(plain) {
        return None;
    }
    let line = registry(&format!(r"{id}\shell\open\command"), "", HKEY_CLASSES_ROOT)?;
    browser_args(&line, url)
}

#[cfg(not(windows))]
fn default_browser(url: &str) -> Option<Vec<String>> {
    Some(vec!["xdg-open".into(), url.into()])
}

/// The `file:` address of a full path, in which spaces, quotes and "%" are encoded.
fn file_url(path: &str) -> String {
    let mut url = String::from("file:///");
    #[cfg(windows)]
    let path = path.replace('\\', "/");
    for b in path.trim_start_matches('/').bytes() {
        if b.is_ascii_alphanumeric() || b"-._~!$&'()*+,;=:@/[]".contains(&b) {
            url.push(b as char);
        } else {
            url += &format!("%{b:02X}");
        }
    }
    url
}

/// Runs the page's scripts, with none of the limits of the preview. Pass only `real` from
/// previewable() of an HTML file. No shell, so nothing in a path is read as a command.
/// OPEN_BROWSER_CMD, a JSON array, replaces the browser in tests.
pub fn open_in_browser(real: &Path) -> io::Result<()> {
    let url = file_url(&real.to_string_lossy());
    let command = match open_session::command_from("OPEN_BROWSER_CMD")? {
        Some(fake) => [fake, vec![url]].concat(),
        None => {
            default_browser(&url).ok_or_else(|| io::Error::other("No default browser found."))?
        }
    };
    let mut browser = Command::new(skills::program(&command[0])?);
    browser.args(&command[1..]);
    open_session::detach(browser)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fills_the_address_into_the_registered_browser_command() {
        let url = "file:///C:/a%20b.html";
        let args = |line| browser_args(line, url);
        assert_eq!(
            args(r#""C:\Program Files\B\b.exe" --single-argument %1"#).unwrap(),
            [r"C:\Program Files\B\b.exe", "--single-argument", url]
        );
        assert_eq!(
            args(r#""C:\F\f.exe" -osint -url "%1""#).unwrap(),
            [r"C:\F\f.exe", "-osint", "-url", url]
        );
        for line in ["", "b.exe %1", r#""C:\B\b.exe""#, r#""C:\B\b.cmd" "%1""#] {
            assert_eq!(args(line), None, "{line}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn preserves_unix_paths_and_case_in_preview_roots() {
        assert_eq!(file_url(r"/tmp/a\b #.html"), "file:///tmp/a%5Cb%20%23.html");
        let dir = std::env::temp_dir().join(format!("preview-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let at = |name: &str| dir.join(name).to_str().unwrap().to_owned();
        fs::create_dir(at("App")).unwrap();
        fs::create_dir(at("app")).unwrap();
        fs::write(at("app/image.png"), "x").unwrap();
        std::os::unix::fs::symlink("../app/image.png", at("App/link.png")).unwrap();
        let roots = [root_of(&at("App/file.txt")).unwrap()];
        assert!(image_in(&at("App/link.png"), &roots).is_none());
        assert!(previewable_in(&at("app/image.png"), &[Some(&at("App"))]).is_none());
        assert!(previewable_in(&at("app/image.png"), &[Some(&at("app"))]).is_some());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn encodes_a_path_as_a_file_address() {
        // Expected values printed by Node's pathToFileURL.
        for (path, url) in [
            (
                r"C:\a & calc, %PATH% #1.htm",
                "file:///C:/a%20&%20calc,%20%25PATH%25%20%231.htm",
            ),
            (r"C:\--flag.html", "file:///C:/--flag.html"),
            (
                r"C:\é漢 {y}\a.html",
                "file:///C:/%C3%A9%E6%BC%A2%20%7By%7D/a.html",
            ),
        ] {
            assert_eq!(file_url(path), url);
        }
    }

    #[cfg(windows)]
    #[test]
    fn does_not_follow_a_link_to_another_computer() {
        let dir = std::env::temp_dir().join(format!("links-{}", std::process::id()));
        fs::create_dir_all(dir.join("real")).unwrap();
        let at = |name: &str| format!("{}\\{name}", plain(&fs::canonicalize(&dir).unwrap()));
        fs::write(at("real\\a.html"), "x").unwrap();
        let link = |name: &str, to: &str| {
            let args = ["/D", "/C", "mklink", "/J", &at(name), to];
            let made = Command::new("cmd.exe").args(args).output().unwrap();
            assert!(made.status.success(), "{made:?}");
        };
        link("near", &at("real"));
        link("again", &at("near"));
        link("loop", &at("loop"));
        let shown = previewable(&at("again\\a.html")).unwrap();
        assert_eq!(shown.real, Path::new(&at("real\\a.html")));
        assert_eq!(local_folder(&at("again")), Some(at("again")));
        for bad in [
            &at("loop"),
            &at("real\\a.html"),
            r"\\server.invalid\share",
            "//server.invalid/share",
            r"\\?\UNC\server.invalid\share",
            r"\x",
            "C:x",
            "x",
            "",
        ] {
            assert_eq!(local_folder(bad), None, "{bad}");
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn a_written_file_opens_its_folder_but_not_a_drive_or_the_profile() {
        let dir = std::env::temp_dir().join(format!("roots-{}", std::process::id()));
        fs::create_dir_all(dir.join("in\\deep")).unwrap();
        fs::create_dir_all(dir.join("inside")).unwrap();
        let at = |name: &str| format!("{}\\{name}", plain(&fs::canonicalize(&dir).unwrap()));
        for image in [
            "in\\a.png",
            "in\\deep\\b.png",
            "inside\\c.png",
            "in\\page.html",
        ] {
            fs::write(at(image), "x").unwrap();
        }
        for (link, to) in [("in\\out", "inside"), ("way", "in")] {
            let args = ["/D", "/C", "mklink", "/J", &at(link), &at(to)];
            let made = Command::new("cmd.exe").args(args).output().unwrap();
            assert!(made.status.success(), "{made:?}");
        }
        // The written file itself may be gone.
        let mut roots = vec![root_of(&at("in\\gone.txt")).unwrap()];
        for (file, shown) in [
            ("in\\a.png", true),
            ("in\\deep\\b.png", true),
            ("way\\a.png", true), // the real file is in the folder
            ("inside\\c.png", false),
            ("in\\out\\c.png", false),
            ("in\\..\\inside\\c.png", false),
            ("in\\page.html", false),
        ] {
            assert_eq!(image_in(&at(file), &roots).is_some(), shown, "{file}");
        }
        roots[0].deep = false;
        assert!(image_in(&at("in\\a.png"), &roots).is_some());
        assert!(image_in(&at("in\\deep\\b.png"), &roots).is_none());

        assert!(root_of(&at("way\\x.txt")).is_none(), "through a link");
        assert!(root_of(&at("none\\x.txt")).is_none(), "no such folder");
        assert!(root_of(r"\\server.invalid\share\x.txt").is_none());
        let home = std::env::home_dir().unwrap();
        let broad = [Path::new("C:\\"), &home, home.parent().unwrap()];
        for folder in broad {
            let root = root_of(folder.join("x.txt").to_str().unwrap()).unwrap();
            assert!(!root.deep, "{folder:?}");
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn a_written_file_opens_its_repository_for_images() {
        let dir = std::env::temp_dir().join(format!("repos-{}", std::process::id()));
        for folder in [
            "repo\\.git",
            "repo\\src\\deep",
            "repo\\shots",
            "repo\\tree",
            "outside",
        ] {
            fs::create_dir_all(dir.join(folder)).unwrap();
        }
        let at = |name: &str| format!("{}\\{name}", plain(&fs::canonicalize(&dir).unwrap()));
        for file in [
            "repo\\shots\\a.png",
            "repo\\shots\\page.html",
            "repo\\shots\\secret.png",
            "repo\\tree\\b.png",
            "outside\\c.png",
            "repo\\tree\\.git", // a worktree has a file
        ] {
            fs::write(at(file), "x").unwrap();
        }
        for (link, to) in [("repo\\out", "outside"), ("way", "repo")] {
            let args = ["/D", "/C", "mklink", "/J", &at(link), &at(to)];
            let made = Command::new("cmd.exe").args(args).output().unwrap();
            assert!(made.status.success(), "{made:?}");
        }
        let shows = |written: &str, file: &str| {
            let root = repository_of(&at(written));
            root.is_some_and(|root| image_in(&at(file), &[root]).is_some())
        };
        for (file, shown) in [
            ("repo\\shots\\a.png", true),
            ("way\\shots\\a.png", true), // the real file is in the repository
            ("repo\\shots\\page.html", false),
            ("repo\\shots\\secret.png", false),
            ("outside\\c.png", false),
            ("repo\\out\\c.png", false),
            ("repo\\..\\outside\\c.png", false),
        ] {
            assert_eq!(shows("repo\\src\\deep\\x.rs", file), shown, "{file}");
        }
        // The nearest one counts.
        assert!(shows("repo\\tree\\x.rs", "repo\\tree\\b.png"));
        assert!(!shows("repo\\tree\\x.rs", "repo\\shots\\a.png"));
        assert!(
            !shows("way\\src\\x.rs", "repo\\shots\\a.png"),
            "through a link"
        );
        assert!(!shows("outside\\x.rs", "outside\\c.png"), "no repository");
        assert!(repository_of(r"\\server.invalid\share\x.txt").is_none());

        let home = std::env::home_dir().unwrap();
        for broad in [Path::new("C:\\"), &home, home.parent().unwrap()] {
            let real = plain(&fs::canonicalize(broad).unwrap());
            assert!(is_broad(Path::new(&real)), "{broad:?}");
        }
        assert!(!is_broad(Path::new(&at("repo"))));
        fs::remove_dir_all(&dir).unwrap();
    }

    /// Only reads the registry. Nothing is started.
    #[cfg(windows)]
    #[test]
    fn finds_the_default_browser_of_this_computer() {
        if let Some(command) = default_browser("file:///C:/x.html") {
            assert!(Path::new(&command[0]).is_file(), "{command:?}");
            assert!(command.contains(&"file:///C:/x.html".to_string()));
        }
    }
}

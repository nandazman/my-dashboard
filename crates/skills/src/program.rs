//! Finds a program on the PATH. Windows may also look in the folder of this program or in the
//! current one, and a project folder can hold a planted claude.exe.

use std::{
    env,
    ffi::OsStr,
    fs, io,
    path::{Path, PathBuf},
};

fn runnable(file: &Path) -> bool {
    // Not metadata(): it can fail on wt.exe, which is an app execution alias.
    #[cfg(windows)]
    let found = fs::symlink_metadata(file).is_ok_and(|info| !info.is_dir());
    #[cfg(not(windows))]
    let found = {
        use std::os::unix::fs::PermissionsExt;
        fs::metadata(file).is_ok_and(|i| i.is_file() && i.permissions().mode() & 0o111 != 0)
    };
    found
}

fn find(name: &str, path: &OsStr) -> io::Result<PathBuf> {
    if name.contains(['/', '\\']) {
        return Ok(name.into());
    }
    let mut names = Vec::new();
    if !cfg!(windows) || name.contains('.') {
        names.push(name.to_string());
    }
    if cfg!(windows) {
        names.extend([format!("{name}.com"), format!("{name}.exe")]);
    }
    env::split_paths(path)
        .filter(|dir| dir.is_absolute())
        .flat_map(|dir| names.iter().map(move |n| dir.join(n)).collect::<Vec<_>>())
        .find(|file| runnable(file))
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                format!("{name} was not found on the PATH."),
            )
        })
}

/// The full path of a bare name. Empty, "." and other relative PATH entries are skipped.
/// A name with a folder in it is used as given.
pub fn program(name: &str) -> io::Result<PathBuf> {
    find(name, &env::var_os("PATH").unwrap_or_default())
}

/// As program(), on another PATH.
pub fn program_on(name: &str, path: &OsStr) -> io::Result<PathBuf> {
    find(name, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn looks_only_in_full_folders() {
        // Tests run in the folder of the crate, so "src" is a relative entry that exists.
        let name = format!("planted-{}.exe", std::process::id());
        let planted = Path::new("src").join(&name);
        let bin = env::temp_dir().join(format!("program-{}", std::process::id()));
        fs::create_dir_all(&bin).unwrap();
        fs::write(&planted, "").unwrap();
        fs::copy(env::current_exe().unwrap(), bin.join(&name)).unwrap();
        let path = |dirs: &[&Path]| env::join_paths(dirs).unwrap();
        let relative = [Path::new(""), Path::new("."), Path::new("src")];
        let missing = find(&name, &path(&relative));
        let found = find(&name, &path(&[&relative[..], &[&bin]].concat()));
        fs::remove_file(planted).unwrap();
        fs::remove_dir_all(&bin).unwrap();
        assert_eq!(missing.unwrap_err().kind(), io::ErrorKind::NotFound);
        assert_eq!(found.unwrap(), bin.join(&name));
        assert_eq!(find("/a/b", OsStr::new("")).unwrap(), Path::new("/a/b"));
    }
}

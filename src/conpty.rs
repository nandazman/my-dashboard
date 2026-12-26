//! Loads our own ConPTY before portable-pty does.
//! portable-pty asks Windows for a bare "conpty.dll", which can come from the current folder or the
//! PATH, and a project folder can hold a planted one. A library that is already loaded wins over that
//! search, so the right one is loaded first, by its full path.

use std::{
    fs::File,
    io::{self, Read},
    os::windows::{ffi::OsStrExt, fs::OpenOptionsExt},
    path::Path,
    ptr,
    sync::Mutex,
};

use sha2::{Digest, Sha256};
use windows_sys::Win32::{
    Storage::FileSystem::FILE_SHARE_READ,
    System::LibraryLoader::{GetModuleHandleW, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
};

/// SHA-256, as in vendor/conpty/README.md. conpty.dll starts the OpenConsole.exe beside it.
const FILES: [(&str, &str); 2] = [
    (
        "OpenConsole.exe",
        "df8593637a0609b291633c5652bdf887b3d7375c2e68194f56a6593525744980",
    ),
    (
        "conpty.dll",
        "0942fb3251d93a0da10fdb14a67addd841ed884fa2e3198edebcf11a226d6a12",
    ),
];

/// The checked files. Kept open, because nobody can then change or replace them.
static CHECKED: Mutex<Option<Vec<File>>> = Mutex::new(None);

/// An error means that no terminal may be started.
pub fn load() -> io::Result<()> {
    let mut checked = CHECKED.lock().unwrap_or_else(|e| e.into_inner());
    if checked.is_none() {
        let exe = std::env::current_exe()?;
        let dir = exe
            .parent()
            .ok_or_else(|| io::Error::other("the program has no folder"))?;
        let files = FILES
            .iter()
            .map(|(name, hash)| check(&dir.join(name), hash))
            .collect::<io::Result<_>>()?;
        load_library(&dir.join("conpty.dll"))?;
        *checked = Some(files);
    }
    Ok(())
}

fn check(path: &Path, hash: &str) -> io::Result<File> {
    let failed = |why: String| io::Error::other(format!("{}: {why}", path.display()));
    let mut file = File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(path)
        .map_err(|e| failed(e.to_string()))?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    if crate::hex(&Sha256::digest(&bytes)) != hash {
        return Err(failed("this is not the file that belongs here".into()));
    }
    Ok(file)
}

fn load_library(path: &Path) -> io::Result<()> {
    let wide = |s: &std::ffi::OsStr| -> Vec<u16> { s.encode_wide().chain([0]).collect() };
    let (full, name) = (wide(path.as_os_str()), wide("conpty.dll".as_ref()));
    // SAFETY: both strings end in 0. The library is never unloaded.
    unsafe {
        let library = LoadLibraryExW(full.as_ptr(), ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
        if library.is_null() {
            return Err(io::Error::last_os_error());
        }
        // What the bare name stands for from now on.
        if GetModuleHandleW(name.as_ptr()) != library {
            return Err(io::Error::other("another conpty.dll is already loaded"));
        }
    }
    Ok(())
}

//! Puts conpty.dll and OpenConsole.exe beside the built exe, where portable-pty looks for them.

use std::{env, fs, path::Path};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=vendor/conpty");
    // The vendored files are x64 only; on other targets no terminal starts.
    if env::var("CARGO_CFG_WINDOWS").is_err()
        || env::var("CARGO_CFG_TARGET_ARCH").as_deref() != Ok("x86_64")
    {
        return;
    }
    let out = env::var("OUT_DIR").unwrap();
    let profile = Path::new(&out)
        .ancestors()
        .find(|p| p.file_name().is_some_and(|n| n == "build"))
        .and_then(Path::parent)
        .expect("OUT_DIR is inside <profile>/build");
    for name in ["conpty.dll", "OpenConsole.exe"] {
        let (from, to) = (Path::new("vendor/conpty").join(name), profile.join(name));
        // A running server locks the copy; an identical one can stay.
        if fs::read(&from).unwrap() != fs::read(&to).unwrap_or_default() {
            fs::copy(&from, &to).unwrap_or_else(|e| panic!("copy to {}: {e}", to.display()));
        }
    }
}

# Contributing

## Prerequisites

Git and the latest stable Rust toolchain with Cargo.

- **Windows x64:** Rust 1.97 or newer (MSVC) for the desktop build, Microsoft C++ Build Tools with the "Desktop development with C++" workload, and WebView2.
- **Linux:** Rust 1.88 or newer, a C compiler, a linker and `xdg-open`. The setup script needs more than 4 GiB of available RAM. The desktop app needs [more packages](app/README.md#linux).

The agent CLIs and their versions are listed in the [README](README.md#requirements).

## Layout

| Path | What it is |
| --- | --- |
| `src/`, `public/` | Server, `dash` and the dashboard pages |
| `app/` | Desktop app. It is a separate Cargo workspace |
| `crates/skills/` | Skills library, a member of the root workspace |
| `tests/` | Server tests |

## Build and run

On Windows, from the repository root:

```powershell
cargo build --release
cargo build --release --manifest-path app\Cargo.toml
.\app\target\release\agent-dashboard-app.exe
```

To run only the server, start `target\release\agent-dashboard-rs.exe` and get a login link with `--link`. `restart.ps1` ends the app, the server **and all sessions**, then builds and starts the app again.

On Linux, `./run-linux.sh` runs some of the tests and then starts the server. For the desktop app, see [app/README.md](app/README.md#linux).

## Test

```sh
cargo test --workspace                        # server, dash and crates/skills
cargo test --manifest-path app/Cargo.toml     # desktop app
```

Plain `cargo test` at the root does not test `crates/skills`. The tests in `tests/sessions.rs` run on Windows only.

Some app tests are ignored by default. One runs against a built server, without a window. In PowerShell:

```powershell
cargo build --release
$env:AGENT_DASHBOARD_SERVER = "$PWD\target\release\agent-dashboard-rs.exe"
cargo test --manifest-path app\Cargo.toml -- --ignored server
```

There is no CI, so run the tests yourself before you open a pull request.

## Platforms

The dashboard supports Windows x64 (tested on Windows 10 22H2) and Linux (setup is described for CachyOS and Arch). The cat on Linux needs X11 or XWayland.

## Vendored code

Third-party files live in two folders. Do not edit them as part of other work.

- `vendor/conpty/`: `conpty.dll` and `OpenConsole.exe` from Microsoft, unchanged. The server checks their hashes, so an update must also change the hashes in `src/conpty.rs`. See [vendor/conpty/README.md](vendor/conpty/README.md).
- `static/vendor/`: xterm.js and its fit add-on.

Both have their own MIT licenses beside them.

## Commit messages

Write a short subject in the imperative, for example "Keep terminal scrollback across reconnects and scroll by touch". Recent commits also use a `feat:` or `docs:` prefix. For larger changes, add a body that says what changes for the user and why.

## Pull requests

1. Fork [nandazman/my-dashboard](https://github.com/nandazman/my-dashboard) and make a branch.
2. Make your change and run the tests.
3. Open a pull request against `main`. Say what changed, why, and what you tested and on which platform.

## License

The project is under the [MIT License](LICENSE).

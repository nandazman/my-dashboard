# Agent Dashboard

One place for all your Claude Code, Codex and opencode sessions on Windows or Linux. See what each session does, which one waits for you, and what it wrote. Start, reply to, stop and close sessions. On Windows and Linux with X11 or XWayland, a small cat on the desktop shows when one needs you or has finished.

It has three parts. The table shows the Windows executable paths.

| Part | Program | What it does |
| --- | --- | --- |
| Desktop app | `app\target\release\agent-dashboard-app.exe` | The window, the tray icon, the cat and the notifications |
| Server | `target\release\agent-dashboard-rs.exe` | Reads the session logs and runs the terminals. The app starts it for you |
| `dash` | `target\release\dash.exe` | Starts Claude, Codex or opencode in your own terminal, but connected to the dashboard |

The server listens on `127.0.0.1`, so only this PC can open it. Your phone can get in through Tailscale after you [set that up](#from-your-phone-with-tailscale). There is no ready-made download yet: you build it once, as below.

## Requirements

Install Git and Rust with Cargo to build the dashboard. Use the latest stable Rust toolchain.

- **Linux** needs Rust 1.88 or newer, a C compiler, a linker and `xdg-open`. The setup script requires more than 4 GiB of available RAM. The optional desktop app needs [additional packages](app/README.md#linux).
- **Windows x64** needs Rust 1.97 or newer (MSVC) for the desktop build, Microsoft C++ Build Tools with the Desktop development with C++ workload, and WebView2.

To start agent sessions, install **at least one** of these command-line tools, put it on your PATH and sign in. Run the check for the tool you chose.

| Agent | Version and requirements | Check |
| --- | --- | --- |
| opencode | Requires 2.x. We recommend 2.6.7 (tested) or newer within 2.x. The dashboard can still display version 1 history. | `opencode --version` |
| Claude Code | Tested with 2.1.358 | `claude --version` |
| Codex CLI | Tested with 0.180.0. Linux requires support for `--no-daemon`. | `codex --version` |

**Tailscale** is optional. You need it only to use the dashboard [from your phone](#from-your-phone-with-tailscale). Install it on the PC and sign in.

Windows, then sign in from the Tailscale icon near the clock:

```powershell
winget install --id Tailscale.Tailscale
```

Arch or CachyOS:

```sh
sudo pacman -S tailscale
sudo systemctl enable --now tailscaled
sudo tailscale up
```

## Linux setup

For the browser dashboard on CachyOS or Arch, install the build tools and file opener if missing.

```sh
sudo pacman -S --needed git base-devel rust xdg-utils
```

If you manage Rust with rustup, omit `rust` and use the stable toolchain. Once you have the [requirements](#requirements), start the server as your normal user from the repository root.

```sh
./run-linux.sh
```

The script checks available RAM and runs the server integration tests and Codex unit tests before launch. The first run needs access to crates.io. Open the single-use login link printed in the terminal. It expires after ten minutes. For another link, run `./target/debug/agent-dashboard-rs --link` from a second terminal. Keep the link private. The server stores login data in `~/.local/state/agent-dashboard`.

To start a session from a project directory, use the full path to the built dashboard client. For example, if you cloned into `~/99/my-dashboard`, run one of these commands.

```sh
~/99/my-dashboard/target/debug/dash codex
~/99/my-dashboard/target/debug/dash claude
~/99/my-dashboard/target/debug/dash opencode
```

Avoid putting the build directory first on your PATH. Some distributions already use `dash` as a system shell. Closing a session leaves the calling shell open on Linux. Finish your sessions before stopping the server with Ctrl+C.

The integration tests use a disposable home directory and a shell in place of the agents. To restart after a successful build, run `./target/debug/agent-dashboard-rs`.

Linux terminal cleanup uses pidfds (Linux 5.3 or newer). On Linux 6.9 and newer the dashboard can signal the whole terminal process group. Programs that detach into their own session can outlive it.

For a native window, tray, cat and notifications, follow the [Linux desktop instructions](app/README.md#linux). The desktop app can start the server itself. The remaining setup instructions are for Windows.

## Codex

Sign in to `codex` once from your terminal. Choose **New session → Codex**, select a folder and leave the prompt blank for an interactive terminal, or run `dash codex` from a project folder. Use **Resume in terminal** to reopen a recorded thread. Type replies, approve actions and interrupt work directly in the Codex terminal. On Windows and Linux, open a recorded Claude Code, Codex or opencode session to see **Steps**, **Timeline**, **Canvas** and **References**. The four views also appear above a linked terminal. Outside the terminal, press **V** to cycle through them. A terminal without a recording has no tabs.

The dashboard reads the last 24 hours of unarchived CLI and VS Code threads from `$CODEX_HOME/state_5.sqlite` (default `~/.codex/state_5.sqlite`). It shows the first request and the most recent completed answer in the last 512 KiB of the session log. A long turn can push that answer out of view. Activity is an estimate based on the last two minutes. A missing or incompatible index leaves the terminal available without recorded history.

Steps and Timeline show sub-agents. For Codex the dashboard lists up to 128 recent direct children per session from the local thread index. Older indexes without thread links show the main session only. Click a child to see its brief, latest public reply, history and references when recorded. If the child lacks a distinct first message, the dashboard checks the first 8 MiB of its log for a task from the parent addressed to that child. A large inherited conversation can put the task beyond this limit. If Codex stored the brief as encrypted content, the Input section explains why the text is unavailable.

**References** shows file reads and changes, images, local links, and skills identified from reads of `SKILL.md`. It scans up to 1,000 actions across recent log tails (2 MiB per thread, 16 MiB total). Token totals and context appear when Codex records usage. Expand **History** for public messages and completed tool summaries. The reader scans up to 8 MiB per page and excludes raw commands, tool output and private reasoning. Older logs can lack these events.

For a linked Codex terminal, expand the cat’s session and choose **Message**. Sending requires an empty prompt and a matching visible draft after paste. Check the terminal if the message wraps or the screen changes. **Stop turn** requires a visible interrupt shortcut and an empty prompt. Use the terminal for slash commands and individual sub-agent interruptions.

For Codex sessions started from the dashboard or with `dash codex`, **Active now** and the cat flag interactive approval requests and questions they recognize on the terminal screen. Open the terminal to review and respond. The dashboard never approves a request automatically.

For Codex sessions started elsewhere, the dashboard flags pending questions recorded in the session log. It checks the last 512 KiB for threads updated in the past two minutes and 64 KiB for older threads, so it can miss earlier requests. Answer in the original Codex client.

On Linux the dashboard uses `codex --no-daemon` for new sessions so it can associate the terminal with its thread. Use a CLI that supports this flag, such as 0.180.0. On Windows, and on Linux without a unique writer lock, a new terminal can appear separately from the recording. Open the recorded row for its tabs.

## Set up, step by step

Type all commands in PowerShell, not in cmd. They install the app in `my-dashboard` in your user folder. If you choose another folder, change the paths.

### 1. Install what it needs

| Needed | Version | Install |
| --- | --- | --- |
| Windows, 64-bit (x64) | Tested on Windows 10 22H2 | |
| Git | Any recent one | `winget install --id Git.Git` |
| Rust | 1.97 or newer, MSVC. Tested with 1.101 | `winget install --id Rustlang.Rustup` |
| Microsoft C++ Build Tools | Tested with 2022 | The command below |
| WebView2 | Any. Part of Windows 10 (1803 and later) and 11 | [Download](https://developer.microsoft.com/microsoft-edge/webview2/), only if it is missing |
| Claude Code, Codex or opencode | See [Requirements](#requirements) | Step 2 |

The C++ Build Tools, with the "Desktop development with C++" workload. This is a large download and asks for administrator rights:

```powershell
winget install --id Microsoft.VisualStudio.2022.BuildTools --override "--wait --passive --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"
```

Close PowerShell, open it again, and check:

```powershell
git --version
rustup default stable-msvc
cargo --version
```

### 2. Install Claude Code, Codex or opencode

One of them is enough. For Codex, use the native Codex CLI executable and run `codex` once to sign in.

```powershell
irm https://claude.ai/install.ps1 | iex              # Claude Code
bun install -g --trust @opencode/cli@2.6.7           # opencode, needs Bun: https://bun.sh
```

Open a new PowerShell and check where they are:

```powershell
where.exe claude
where.exe codex
where.exe opencode
```

At least one line for each program that you use must end in `.exe`. The dashboard cannot start the `.cmd` files that npm makes.

Start the program once by itself and log in: run `claude` and follow the browser, or run `opencode auth login`.

### 3. Get the code

```powershell
cd $HOME
git clone https://github.com/nandazman/my-dashboard.git
cd my-dashboard
```

### 4. Build

```powershell
cargo build --release
cargo build --release --manifest-path app\Cargo.toml
```

The first command builds the server and `dash`, the second one the desktop app. Both must end with `Finished`. The first build downloads the libraries and takes some minutes. The build output needs about 1.6 GB of disk space.

Do not move the folder after this. If you do, run the second command again, because the app remembers where the server is.

### 5. Start the app

```powershell
.\app\target\release\agent-dashboard-app.exe
```

- The window opens and logs in by itself. The server starts in the background.
- A tray icon appears near the clock. It can be behind the `^` arrow.
- The cat appears at the bottom right of the main screen.

Closing the window keeps the app in the tray: click the icon to open it again. To start it with Windows, right-click the icon and turn on "Start at login". You can also right-click the `.exe` in Explorer and make a shortcut.

### 6. Start your first session

Start it with `dash`, in the folder of a project of yours:

```powershell
cd C:\path\to\your\project
& "$HOME\my-dashboard\target\release\dash.exe" claude
```

For Codex or opencode, replace the last word with `codex` or `opencode`. The program works in your terminal as usual, and after your first prompt the session is also in the dashboard.

After that you can start sessions in the dashboard:

1. Click "New session", or press `N`.
2. Choose Claude, Codex, opencode or Shell.
3. Choose a folder. The list has the folders of the sessions that the dashboard knows. For any other folder click "Open folder…", which opens the folder window of your desktop. A whole drive, or a folder that holds your user profile, is refused. On Linux this needs `zenity` or `kdialog`.
4. Type what it should do and click "Start".

To always connect your sessions, let `claude` and `opencode` start through `dash`. Open your PowerShell profile:

```powershell
if (-not (Test-Path $PROFILE)) { New-Item -ItemType File -Force $PROFILE }
notepad $PROFILE
```

Add these lines, save, and open a new PowerShell:

```powershell
function claude { & "$HOME\my-dashboard\target\release\dash.exe" claude @args }
function opencode { & "$HOME\my-dashboard\target\release\dash.exe" opencode @args }
```

If PowerShell then says that running scripts is disabled, run `Set-ExecutionPolicy -Scope CurrentUser RemoteSigned` once.

## Everyday use

**The page.** "Active now" on the left has the sessions that run or need you. Click one to open it: its sub-agents that work or wait unfold below it, and the arrow folds them. In a session that was started in the dashboard or with `dash` you type in the terminal, and you can stop it or close it. Other sessions are view only. "Skills" lists the skills of your agents. The "?" button shows the keys.

**The cat.**

| What you see or do | What it means |
| --- | --- |
| Sleeps | Nothing runs |
| Types | A session works |
| Raises a paw | A session needs your answer or permission |
| Is glad | A session has finished |
| The number | How many sessions are active |
| Click | The list of active sessions, see below |
| Drag | Moves it |
| Right-click | Stay on top, mute, walk around, size, hide |

In the list, a click on a session opens it in the app. The arrow of a row unfolds it:

- **Sub-agents** that work or wait. **"Stop"** beside one ends only that sub-agent.
- **"Stop main chat"** interrupts the main chat while it works; in opencode this also ends its sub-agents. **"Close session"** ends the program. Each Stop and Close needs a second click.
- **"Hide"** is on the rows without "Close session". It takes the session off this list and off the page, and deletes nothing. "Show hidden" on the page brings it back. A hidden session that needs you still tells you.
- **Questions.** Choose one or more options, or type your own answer, then click "Send answer".
- **Permissions.** Read what the tool wants to do, then click "Deny", or "Allow once" and "Confirm allow". There is no "always". A request that is too long for the list can only be allowed in the app.
- **Message.** A session in a terminal of the server has "Message" in its row: write a prompt and send it to give the session new work while it runs. Nothing is sent while a question or permission waits for that session, and a shell has none.

This works for sessions that were started in the dashboard or with `dash`. Some prompts still need the terminal: those of Claude's sub-agents and plans. "Open in the app" brings you there.

With "Walk around" on, the cat takes a short walk now and then, on the screen that it is on. It is off at first. While a program fills that screen, the cat hides and the notifications wait. A full-screen program on another screen changes nothing.

To get a hidden cat back, right-click the tray icon and choose "Show sprite". More, also about your own character: [app/README.md](app/README.md).

**In a browser.** The app logs in by itself, a browser needs a link. Get one while the server runs, and open it in that browser:

```powershell
& "$HOME\my-dashboard\target\release\agent-dashboard-rs.exe" --link
```

A link works once, for 10 minutes. After that the browser stays logged in. Do not share the link: whoever has it can use your sessions on this PC.

## From your phone, with Tailscale

This is off until you set it up. A device that is logged in can start terminals, so it can do everything that you can do on this PC. Three things must be right: the device is in your tailnet under your own Tailscale login, it uses the name of this PC, and it was logged in with a link that you made on this PC. The server still listens on `127.0.0.1` only.

Steps 2 to 6 and the commands after them are for Windows. On Linux, use [the commands below](#tailscale-on-linux) in their place.

1. Install Tailscale on this PC (see [Requirements](#requirements)) and the [app](https://tailscale.com/download) on the phone, with the same login. In the [admin console](https://login.tailscale.com/admin/dns), turn on MagicDNS and HTTPS certificates. The certificate makes the name of this PC visible in a public log.
2. Get the name of this PC and your login. The name ends in `.ts.net`. The login is on the line `Name` below `User`.

   ```powershell
   tailscale status --json | ConvertFrom-Json | ForEach-Object { $_.Self.DNSName }
   tailscale whois (tailscale ip -4)
   ```

3. Save both, with your own values:

   ```powershell
   setx AGENT_DASHBOARD_REMOTE_HOST my-pc.tail1234.ts.net
   setx AGENT_DASHBOARD_REMOTE_USER me@example.com
   ```

4. Quit the app, stop the server (this ends its sessions, see [Stop](#stop)), and start the app from a new PowerShell, so that both see the settings. `restart.ps1` in a new PowerShell does all three, and builds first. You do this once: later starts have the settings. After the restart, **Resume in terminal** continues a session.
5. Let Tailscale pass requests on to the server. This stays on after a restart of the PC.

   ```powershell
   tailscale serve --bg 4890
   ```

6. Make a login link and open it on the phone. It works once, for 10 minutes. Send it only to yourself.

   ```powershell
   & "$HOME\my-dashboard\target\release\agent-dashboard-rs.exe" --remote-link
   ```

The **Tailscale** page of the dashboard does steps 5 and 6 with a button, checks the setup, and shows which devices are connected and logged in. You can revoke a device there. Turning serve on or off and making a login link work only in a browser on this PC, not from a remote device. The dashboard never turns serve on by itself, and does not change port 443 if Tailscale already serves something else there. On Linux, Tailscale can refuse the button: then the page shows the `sudo` command to run.

Every page shows the name of the computer it comes from, also in the title of the browser tab, and `remote` if you opened it from another device.

Never use `tailscale funnel`, which opens the server to the internet, or `tailscale serve --tcp`, which does not tell the server who sends a request.

List the devices that are logged in, and revoke one by the ID at the start of its line. The server does not need a restart, and the open terminals of that device close within a second. Sessions that it started keep running.

```powershell
& "$HOME\my-dashboard\target\release\agent-dashboard-rs.exe" --remote-devices
& "$HOME\my-dashboard\target\release\agent-dashboard-rs.exe" --remote-revoke ID
```

If you lose a phone, revoke it and also remove it in the Tailscale admin console. If somebody else used it while it was logged in, revoking is not enough: treat this PC as if they had sat at it.

To turn all of this off, run these lines, then restart the app and the server as in step 4.

```powershell
tailscale serve --https=443 off
[Environment]::SetEnvironmentVariable("AGENT_DASHBOARD_REMOTE_HOST", $null, "User")
[Environment]::SetEnvironmentVariable("AGENT_DASHBOARD_REMOTE_USER", $null, "User")
```

### Open it from another computer

The other computer, for example a laptop, needs only Tailscale and a browser. It does not need this repository or the server.

1. Install Tailscale on it and sign in with the same login. On Windows, see [Requirements](#requirements). On Arch or CachyOS:

   ```sh
   sudo pacman -S tailscale
   sudo systemctl enable --now tailscaled
   sudo tailscale up
   ```

2. On the PC that runs the server, make a login link with `--remote-link`, as in step 6.
3. Open that link in the browser of the other computer within 10 minutes. After that, open `https://` and the name of the PC, with no link.

The tabs, panes and terminals are the same on every device. Each device chooses which tab it shows. A terminal that two devices show has one size: that of the last one that typed or resized.

To reach the dashboard of the laptop as well, run a server on the laptop and set it up the same way. It has its own name, links and tabs.

### Tailscale on Linux

Get the name of this PC (the first `DNSName`, without the dot at the end) and your login:

```sh
tailscale status --json | grep -m1 DNSName
tailscale whois $(tailscale ip -4)
```

Save both, with your own values. In fish, the default shell of CachyOS:

```fish
set -Ux AGENT_DASHBOARD_REMOTE_HOST my-pc.tail1234.ts.net
set -Ux AGENT_DASHBOARD_REMOTE_USER me@example.com
```

In bash, add these lines to `~/.bashrc`, then open a new terminal:

```sh
export AGENT_DASHBOARD_REMOTE_HOST=my-pc.tail1234.ts.net
export AGENT_DASHBOARD_REMOTE_USER=me@example.com
```

Stop a server that already runs (this ends its sessions), then start it from the repository root and let Tailscale pass requests on to it:

```sh
./run-linux.sh
# in a second terminal:
sudo tailscale serve --bg 4890
./target/debug/agent-dashboard-rs --remote-link
```

`--remote-link` needs the two settings too. To list and revoke devices:

```sh
./target/debug/agent-dashboard-rs --remote-devices
./target/debug/agent-dashboard-rs --remote-revoke ID
```

The logins of the devices are files in `~/.local/state/agent-dashboard/remote-devices`. To turn all of this off, run `sudo tailscale serve --https=443 off`, remove the two settings (fish: `set -e` with each name) and restart the server.

## Stop

Right-click the tray icon and choose "Quit". The server and its sessions keep running, and the next start of the app finds them again.

To stop the server too, quit the app first, because it starts the server again. **This ends every session that runs in the dashboard or in `dash`.** Their history stays.

```powershell
Stop-Process -Name agent-dashboard-rs
```

## Update

Finish your sessions first: the update stops the server, because Windows cannot replace a program that runs.

```powershell
cd "$HOME\my-dashboard"
Stop-Process -Name agent-dashboard-app, agent-dashboard-rs -ErrorAction SilentlyContinue
git pull
cargo build --release
cargo build --release --manifest-path app\Cargo.toml
.\app\target\release\agent-dashboard-app.exe
```

Run this in a normal PowerShell, not in a session of the dashboard, which would end too.

## Uninstall

1. Right-click the tray icon. Turn off "Start at login" if it is on, then choose "Quit".
2. Remove the `claude` and `opencode` lines from your PowerShell profile, if you added them.
3. Stop the server, and delete the program and its data:

```powershell
cd $HOME
Stop-Process -Name agent-dashboard-rs -ErrorAction SilentlyContinue
Remove-Item -Recurse -Force "$HOME\my-dashboard"
Remove-Item -Recurse -Force "$env:LOCALAPPDATA\agent-dashboard", "$env:LOCALAPPDATA\local.agent-dashboard.desktop" -ErrorAction SilentlyContinue
Remove-Item -Recurse "HKCU:\Software\Classes\AppUserModelId\local.agent-dashboard.desktop" -ErrorAction SilentlyContinue
```

Claude Code, Codex, opencode and their session history stay.

## If something does not work

| Problem | What to do |
| --- | --- |
| `link.exe` not found, or `linker` errors in the build | The C++ Build Tools are missing. Do step 1 again, then open a new PowerShell |
| The build says that a package needs a newer `rustc` | Run `rustup update stable` |
| The build says "Access is denied" or cannot remove an `.exe` | The app or the server still runs. Stop both, see [Stop](#stop) |
| "The dashboard server does not answer" in the window | The line under it says why. If it could not start the program, do step 4 again |
| "refused the login. Is it another program?" | Something else uses port 4890. Use another port, see below |
| A browser says "This browser is not logged in" | Make a new link with `--link`. A link from before the server started does not work |
| "claude was not found on the PATH", or the same for opencode | See step 2: it must be an `.exe`. Then stop the server and start the app again, so that they see the new PATH |
| The folder list of "New session" is empty | Click "Open folder…" and choose one |
| No terminal starts, and the message names `conpty.dll` or `OpenConsole.exe` | Both must be beside `agent-dashboard-rs.exe`, unchanged. Run `cargo clean`, then step 4 again |
| `dash` says "no dashboard answers on port 4890" | The server does not run. The program then runs without the dashboard. Start the app first |
| A session cannot be stopped or replied to | It was started outside the dashboard. Start it with `dash` next time |
| `opencode` or `claude` stops working after it was updated | The profile functions of step 6 start it through the running server. Run `opencode.cmd` or `claude.exe` to start it without the dashboard, then do [Update](#update) |
| No notifications | Right-click the cat: "Mute notifications" must be off. A program that fills the screen that the cat is on holds them back |
| `login-secret` "is damaged" | Delete `%LOCALAPPDATA%\agent-dashboard\login-secret` and start again. Browsers then need a new link |

**Another port.** The app reads `AGENT_DASHBOARD_PORT`, the server and `dash` read `PORT`. Set the first one for good, then quit the app, stop the server and start the app from a new PowerShell:

```powershell
setx AGENT_DASHBOARD_PORT 4891
```

Before you use `dash` or `--link` in a terminal, run `$env:PORT = 4891` in it.

## What it reads and keeps

- It reads the logs of Claude Code in `%USERPROFILE%\.claude` and the database of opencode in `%USERPROFILE%\.local\share\opencode`. These hold your prompts, answers and file paths.
- In the database of opencode it changes one thing: it removes the marks for unfinished work of the sessions that it runs, see [Sessions in the app](#sessions-in-the-app).
- It keeps the login secret in `%LOCALAPPDATA%\agent-dashboard`, which only your Windows user can read, and one file for each phone login in its folder `remote-devices`. On Linux that folder is `~/.local/state/agent-dashboard`. The app keeps its settings and browser data in `%LOCALAPPDATA%\local.agent-dashboard.desktop`.
- A browser needs a login link, also on this PC.

## License

MIT, see [LICENSE](LICENSE). xterm.js in `static/vendor` and Microsoft's ConPTY in `vendor/conpty` have their own MIT licenses beside them.

# Reference

## Commands for developers

    cargo build --release                       # target/release: agent-dashboard-rs.exe and dash.exe
    target/release/agent-dashboard-rs           # the server alone: http://127.0.0.1:4890, another port with PORT
    target/release/agent-dashboard-rs --link    # a new login link
    target/release/agent-dashboard-rs --remote-link    # one for a phone, see "From your phone, with Tailscale"
    cargo test

The server started like this stops with Ctrl+C. Keep `conpty.dll` and `OpenConsole.exe` (from [vendor/conpty](vendor/conpty/README.md)) beside it: the build puts them there. Without exactly those files no terminal starts. `restart.ps1` ends the app, the server and all sessions, builds both release builds, and starts the app in `app/target/release` again. The desktop app has its own commands in [app/README.md](app/README.md). The idea of a UI without a browser is on hold: [docs/native-ui.md](docs/native-ui.md).

## Sessions in the app

- "New session" starts Claude, Codex, opencode or a shell (`$SHELL` on Linux, PowerShell on Windows). The page names one of these four, and a recorded session, whose folder is used, or a folder that you picked in the folder window ("Open folder…") since the server started. The server opens that window itself and refuses every other path. The page cannot send a command line.
- "Terminal here", or `T` outside the terminal, opens a shell in the folder of the open session. The page sends only the id of that terminal or session. The shell starts in the folder where the terminal was started, not where a `cd` in it went.
- Each terminal you open gets a tab, named after its folder, in the strip above it. Double-click a tab, or press F2 on it, to rename it. "+" opens a shell in the folder of the open session or an empty tab. To group terminals, split a tab or open an empty one, then choose "A session that runs now…": the terminal moves there from its old tab. The mark of a tab is that of its most urgent session: waiting, working, idle or ended. "All sessions" shows the list, with the tabs still above it.
- Above that list, "By status" groups the sessions as waiting, active and idle. "By tab" puts them under their tab, in the order of the strip, and the others under "No tab". Each device remembers its choice.
- Closing a tab leaves Claude, Codex and opencode running, under "Active now". Its shells end, after a confirm click.
- `Alt+Shift++` splits the terminal to the right and `Alt+Shift+-` below, as in Windows Terminal, or use the buttons in its header. The new pane asks what it should show: a shell in the same folder (Enter), a new session, or a session that runs already. `Alt` with an arrow key goes to the next pane; without a pane on that side the key goes to the program. Drag the line between panes to resize them. A narrow window shows only the pane in use.
- Closing the pane of Claude, Codex or opencode only takes it out of the split: the session goes on. Closing the pane of a shell ends the shell, after a confirm click. A terminal is in one pane only, and a tab goes with its last terminal.
- `Ctrl+Shift+W` closes the pane in use, by the same rules, in the desktop app. In a normal browser window it closes that whole window: Chrome, Edge and Firefox keep the key for themselves, and a page cannot prevent it. Nothing is lost then, as the terminals and tabs are on the server.
- The tabs and panes are in `%LOCALAPPDATA%\agent-dashboard\layout.json` (Linux: `~/.local/state/agent-dashboard/layout.json`), the same for every window. If two windows change them at once, both changes are kept if they still fit. A pane goes when its terminal is gone.
- After a restart of the server the tabs and panes are back in the same places. Claude, Codex and opencode go on with their recorded session, but a turn that was cut off waits for you. A shell starts new in the same folder: its output and what ran in it are gone. What you closed, or what ended by itself, does not come back. A pane is empty if its program cannot start, if nothing was recorded yet, or if its session may still run outside the server: for Codex and opencode, that is also one that worked in the last 2 minutes or that waits for an answer. A session without a pane is not opened again: use "Resume". A browser page that was open during the restart needs a reload. For this, `terminals-4890.json` (with the port) beside `layout.json` holds the program, folder and session ID of each terminal, and no prompts, arguments or environment.
- At most 16 run at once. One that ended stays for 10 minutes. Stopping the server ends all of them.
- A terminal has one size: that of the client that typed or changed its own size last. While `dash` shows it, it keeps the size of that terminal, and pages shrink their text to fit.
- You type in the terminal itself. In a narrow window there is a reply box: Enter sends, Shift+Enter starts a new line. F6 leaves the terminal.
- For Claude Code and opencode, Stop, with one confirm click, is on the card of each running sub-agent and in the row of a session whose main chat works. opencode has an address for that; there, Stop in the row also ends the sub-agents. For Claude the server presses the keys in the terminal, and only when the screen shows its prompt and names the sub-agent. Otherwise it sends nothing and says why. A new version of Claude Code can look different: then Stop refuses, see `src/stop.rs`.
- A click on a Claude Code, Codex or opencode sub-agent opens a side panel with its brief, report, tokens and references: the files, screenshots and local addresses that it wrote or named. They are the rows of the References view, for this sub-agent only. An image opens in a dialog that fits the window.
- A preview opens for a file that the session wrote with a tool. A file that is only named in a text opens if it is in the folder of the session or the temporary folder. An image also opens if it is in a folder in which the session wrote, or in the git repository of such a file. A drive, or a folder that holds your user profile, does not open as a whole. Files with keys or passwords have no preview.
- For Claude Code and opencode the panel also has the history of the sub-agent: every tool call and message, newest first, 10 at a time, live while it runs. A click on a step shows its input and output, up to 4,000 characters each. The history of the main chat is in References, closed until you open it. Keys, passwords and login links that look like one are hidden; a secret of another form is not recognised.
- Context, on the cards, in the panel and in References, is what the last request held, against the most that the model takes. The tokens are the total of all requests. After a compaction the new size is known with the next answer. opencode only gives the size when a request is over.
- The maximum of a Claude model comes from a table in `src/meter.rs`, made from Anthropic's documentation: a new model needs a new line there, and shows "maximum unknown" until then. So do Opus 4.6 and Sonnet 4.6 up to 200k, as their log does not tell 200k from 1M. Claude Code can compact earlier than the maximum, by default near 400k for a model with 1M, and holds 200k with `CLAUDE_CODE_DISABLE_1M_CONTEXT`; the log says neither. For opencode it comes from its model list and your own config, not from the config of a project.
- For opencode the references include completed file reads, what its write, edit and patch tools wrote, screenshots of commands that ended well, and what the answers name. Files that a shell command changed in another way are not known.
- Close session, with one confirm click, ends the selected Claude, Codex or opencode terminal. "Close shell" does the same for a shell, of which nothing is recorded. The history stays: "Resume" goes on with it in a terminal of the app (it asks first if the session may still run outside the app), and "Copy resume command" copies the line for your own terminal. There is no such button for a session started outside the app or `dash`.
- opencode 2 is a server and a terminal interface. Each opencode terminal gets its own `opencode serve`, on a free port of this computer and with a password of its own, and shows it with `opencode --server`. The dashboard reads the events there. That server ends with the terminal. With `--server` or `--standalone` of your own the dashboard adds nothing, and then only shows the terminal.
- A plain `opencode`, started without the dashboard, starts a background server. That one continues every session that has a mark for unfinished work in the database of opencode, also one that still works in the dashboard. opencode has no setting against it, so the dashboard removes the mark of its own sessions when their work starts: `time_suspended` in `session_v2`, and the running rows in `job`. So a session that is cut off, for example by `restart.ps1`, waits for you and does not go on by itself. One case is left: a message that you send while a turn runs is taken over by a background server that starts before that turn ends.
- opencode 2 keeps sessions in other tables of its database than opencode 1. The dashboard reads both, and shows a session once. At its first start, opencode 2 copies the sessions of opencode 1 into its tables and deletes their old events, so copy `opencode.db*` before that if you want to keep them. A session started outside the dashboard can show as idle while one step is silent for more than 2 minutes, because opencode writes its text when the step ends.
- Under each title: the start of the session ID (click it to copy the whole ID), the program, the folder and where the session was opened: in this app, in your terminal (with `dash`) or outside the dashboard. A shell has no ID, and an opencode session gets one with its first prompt. "origin unknown" means that the server cannot be sure: it only knows the sessions it started since its own start and, of others, the Claude ones that run now. opencode does not tell that.
- The hidden sessions are in `%LOCALAPPDATA%\agent-dashboard\hidden-sessions.json`, for the page in every browser and the sprite. A list that a browser kept from an earlier version is added to it the next time that browser opens the page.
- Opening a session, in the list or under "Active now", brings it to the top of the list. It glides there after a click, and jumps after a key or if Windows is set to show no animations.

## dash: the same from your own terminal

    dash claude [arguments]
    dash codex [arguments]
    dash opencode [arguments]

The program runs in your terminal as usual, but the server owns it: the dashboard can type too, and closing the tab leaves it running. It gets your folder, environment and arguments. If the server does not run, or input or output is not a terminal (as in `claude -p "..." | more`), dash runs the program directly.

"Close session" in the dashboard also ends the shell that you typed `dash` in, with code 0, so its tab closes with everything that runs in it. Nothing else does that: not the end of the program, nor of the server. It works for PowerShell, cmd and bash that wait for commands. If a script or a `.cmd` file started dash, the tab stays open and dash says so.

To use it under the usual names, add the two functions of [step 6](#6-start-your-first-session) to your PowerShell profile. `claude.exe` still starts the original. With another port, set `PORT` for dash too. dash proves that it can read the login secret, and checks that the server can as well, before it sends anything.

Only sessions started in the app or with `dash` can be replied to or stopped.

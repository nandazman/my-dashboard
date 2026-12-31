# Agent Dashboard, the desktop app

A desktop window on the server in the parent folder, with a tray icon and notifications.

## Linux

From this directory on CachyOS or Arch with Rust installed, run

```sh
sudo pacman -S --needed base-devel python-gobject python-cairo gtk3 webkit2gtk-4.1 libayatana-appindicator librsvg libnotify desktop-file-utils
./linux.sh --install
./linux.sh
```

Skip the package command if you already have the dependencies. The installer adds **Agent Dashboard** to your application menu for your user only. It does not enable autostart. Run it again if you move the checkout. To remove the entry, delete `agent-dashboard-app.desktop` under `${XDG_DATA_HOME:-$HOME/.local/share}/applications`.

The launcher uses the native GTK 3 window in `linux.py`. Run `./linux.sh --hidden` to start in the tray. **Start at login** in the tray menu starts it this way through `$XDG_CONFIG_HOME/autostart/agent-dashboard-app.desktop`. Disable that option before moving the checkout. The launcher searches `~/.local/bin`, `~/.bun/bin` and `~/.cargo/bin` for Codex, Claude Code and opencode. It prefers system WebKitGTK. If a local WebKitGTK runtime is already extracted under `app/target/linux-deps/usr`, the launcher can use it with Bubblewrap instead.

The launcher builds the Rust server if missing. The first build can take several minutes and requires more than 4 GiB of available RAM. If memory runs low, the build stops and you can open the app again later to resume.

The GTK launcher shows Calico on X11 and XWayland. Click the cat or choose **Active sessions** from the tray. Click a session to open it. Expand its arrow for sub-agents and actions. **Message** sends a prompt to a dashboard-owned Claude Code, Codex or opencode terminal. Supported questions and permissions appear directly in the panel. Use the terminal when a prompt requires it. A session running outside the dashboard has no reply controls.

Calico uses the same popup as Windows. It checks every three seconds and announces completion after two quiet checks. The poll can miss short tasks. Click a notification to open that session. The popup requests keyboard focus only for typing. Right-click to change size, walking, mute, stay on top or visibility. Drag to move. **Show cat** in the tray restores it. Preferences live in `$XDG_CONFIG_HOME/agent-dashboard/sprite.json` (default `~/.config/agent-dashboard/sprite.json`). Place a [custom character pack](#another-character) in the neighboring `sprite/` directory and relaunch. Linux limits scaled frames to 512 pixels per side and the combined scaled strips to 16 megapixels. An invalid pack falls back to Calico.

The cat checks the active X11 window once a second. While it fills the cat's monitor, the cat hides and saves notifications that still apply when you return. XWayland cannot see native Wayland windows for this check or restore focus to them. Desktop positioning requires X11 or XWayland. The optional Linux Tauri build has no cat.

On other distributions install PyGObject with Cairo support, GTK 3, WebKit2 4.1, AyatanaAppIndicator3 and Notify bindings, plus desktop-file-utils. Use a graphical session with D-Bus and a system tray. Closing the window leaves the app in the tray. Select **Open dashboard** from its menu or launch the app again to reopen it. **Quit** leaves the server running.

Set `AGENT_DASHBOARD_SERVER` to an absolute path to override the server executable. The Tauri build uses `notify-send` from libnotify 0.8 or newer. Its notifications omit session names and prompts for privacy. On desktops supporting notification actions, click to open the session.

## Windows

    cargo build --release          # target/release/agent-dashboard-app.exe
    cargo test
    AGENT_DASHBOARD_SERVER=<path of agent-dashboard-rs.exe> cargo test -- --ignored   # with a real server, no window

To install and use it, follow the steps in [the main README](../README.md#set-up-step-by-step). To stop the server, see [Stop](../README.md#stop).

Build the server first, in the parent folder: `cargo build --release`.

- The server is a separate program. The app starts it without a console window if nothing listens on its port, and starts it again if it stops while the app runs. Quitting the app leaves it running: end `agent-dashboard-rs.exe` in Task Manager, after quitting the app.
- The server program is `agent-dashboard-rs.exe` beside the app, else `../target/release` of the folder the app was built in. `AGENT_DASHBOARD_SERVER` replaces that path and `AGENT_DASHBOARD_PORT` the port (4890). To move the app, keep `agent-dashboard-app.exe`, `agent-dashboard-rs.exe`, `conpty.dll` and `OpenConsole.exe` in one folder.
- Login: the app runs `agent-dashboard-rs --link` and opens that link, once for the window, once for its own reads and once for each stop, close, hide or answer.
- Closing the window destroys it and its WebView; the app stays in the tray. Click the icon to open it again. A second start does the same.
- Tray menu: Open dashboard, Show sprite, Start at login (off by default), Quit. Start at login writes `Agent Dashboard` in `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, with `--hidden`, which starts without a window.
- Links to other addresses open in the default browser. The pages cannot call the app.

## The Windows sprite

A calico cat on the desktop, in `src/sprite/`. It sleeps when nothing runs, types while a session works, raises a paw when one needs you, and is glad when one has finished. The number is the count of active sessions, by the same rule as "Active now" in the page.

- Notifications come out of it as toasts, up to three at a time. A finished one leaves after 8 seconds, a question stays until you click it, close it, or answer it somewhere else.
- Click: the active sessions. Right click: stay on top, mute, walk around, size, hide. A click on a toast or a row opens the app on that session. Drag it anywhere.
- The arrow of a row unfolds its sub-agents that work or wait, each with "Stop", and two buttons, by the rules of the page: "Stop main chat" interrupts the main chat while it works and does not wait for you, "Close session" ends the program. All ask a second time, and show what the server says below the list. Only a session in a terminal of the server has them. Every row without "Close session" has "Hide", which takes the session off the list and off the page. It deletes nothing, and "Show hidden" on the page brings the session back. A click within 0.6 seconds after something in the list appeared or moved does nothing.
- What a session in a terminal of the server asks can be answered in the list, where its row is open at once. A question: choose, or "Type your own answer" and write one, then "Send answer". A permission: "Deny", or "Allow once" and a second click. It shows the whole input of the tool, with hidden characters written out. If that does not fit in the list, or a part of it is out of view, it cannot be allowed there. There is no "always". The numbers of the options, or a text of the user's own, are sent, and the server takes one answer to each prompt. A toast only opens the app.
- A session in a terminal of the server also has "Message" in its row: write a prompt and "Send" to give it new work while it runs. Enter sends, Shift+Enter starts a new line, Esc closes. Nothing is sent while a question or permission waits for that session, and a shell has no message. opencode takes it as a steer; for Claude the server types it into the terminal.
- Not all prompts can be answered there: those of Claude's sub-agents and plans need the terminal, and "Open in the app" leads to it.
- Hidden, Windows shows the notifications again. Muted, nobody does, also while it is hidden.
- While a program fills the screen that the cat is on, everything hides and notifications wait. After it, those that are still true show. On another screen it changes nothing: the cat stays, and toasts open next to it. It looks once a second.
- "Walk around" is off at first. With it on, the cat walks a little in any direction (left, right, up, down or diagonal) every 15 to 60 seconds, inside the screen that it is on and off the taskbar, never to another screen. Drag it to another one and it walks there. It stays put while a session needs you, a toast, the list or the menu is open, the mouse is on it, and if Windows is set to show no animations.
- It and the toasts never take the focus, with one exception: while a composer (a text box for an answer or a message) is open, the popup takes the mouse and the keyboard, and on send or close it gives the focus back to the window that had it. Otherwise a click in a browser window would take the focus, so that window lets the mouse through, and a clear window over the cards passes the mouse on (`src/sprite/popup.rs`).
- The cat is a small window without a browser. The browser is only there while a toast, the list or the menu is open, and 5 seconds after.
- The count can differ from the page: the app does not know which sessions you opened in another browser, and forgets what had finished when it quits.
- `sprite.json` in `%LOCALAPPDATA%\local.agent-dashboard.desktop` keeps the place, on top, mute, walk, size and hidden. The place after a walk is only written with the next change of these or drag.

### Another character

Put a pack in `%LOCALAPPDATA%\local.agent-dashboard.desktop\sprite` and start the app again. If a file in it is wrong, the cat is used. `sprites/calico` is the built-in one, to copy from.

- `idle.png` is required. `sleeping.png`, `working.png`, `asking.png`, `finished.png`, `dragged.png` and `walking.png` are optional: without one, `idle.png` is shown. `walking.png` looks to the right and is mirrored for the way to the left.
- Each is a PNG with a transparent background and square frames side by side, up to 512 pixels high, 120 frames and 8 MB. One frame does not move. The first one is shown if Windows is set to show no animations.
- `pack.json` is optional: `{ "margin": 32, "ms": { "idle": [4000, 120], "working": 120 }, "loop": { "finished": 21 } }`. `margin`: pixels around the character in each frame, for what sticks out of it. `ms`: the time of each frame, or one time for all, 120 if not given. `loop`: the frame it goes on with after the last one.
- The app draws the count and the mute mark. `node designs/sprite/cat/export.js`, in the parent folder, draws the cat again.

## Notifications

The app reads `GET /api/runs` every 10 seconds (`src/watch.rs`):

- "Needs your answer" and "Needs permission": once when a session or a sub-agent starts to wait.
- "Finished": the main chat and all sub-agents stopped, in two reads in a row, so it comes 10 to 20 seconds late. For opencode: "active" became "idle". A turn that you interrupt also counts. A turn that starts and ends between two reads does not.
- It also reads at once after a stop, a close, a hide or an answer from the sprite.
- Nothing for what was already waiting or finished when the app started. Hidden sessions still notify. While the list is open, Windows shows that, because the list does not have them.

They come from the sprite, or from Windows while it is hidden. A click opens the window on that session. Windows needs a known app id for notifications, so each start writes `HKCU\Software\Classes\AppUserModelId\local.agent-dashboard.desktop`, and an icon in `%LOCALAPPDATA%\local.agent-dashboard.desktop`, where the WebView also keeps its data.

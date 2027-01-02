# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [Unreleased]

The first release, planned as 1.0.0.

### Added

#### Sessions

- One dashboard for Claude Code, Codex and opencode (1.x history and 2.x) sessions on Windows and Linux.
- "Active now" list of the sessions that run or need you, including their sub-agents.
- Start a new Claude Code, Codex, opencode or shell session, in a known folder or one picked in the folder window of your desktop.
- Resume a recorded session, or copy its resume command.
- Stop the main chat or a sub-agent, and close a session or a shell.
- Hide sessions from the list without deleting them.
- Group the session list by status or by terminal tab. The choice is remembered on each device.
- `dash` command that starts an agent in your own terminal and connects it to the dashboard.

#### Terminals

- Terminals in the browser, with tabs and split panes. The server keeps the layout, so every window shows the same one.
- "Terminal here" opens a shell in the folder of a session.
- Tabs and split panes come back after a restart of the server. Claude Code, Codex and opencode resume their session, and shells start fresh.
- Scrollback is kept across reconnects, with touch and Shift+wheel scrolling.

#### Session details

- Steps, Timeline, Canvas and References views of a recorded session.
- Side panel for a sub-agent with its brief, report, tokens, references and history.
- File and image previews. Files with keys or passwords have no preview.
- Token totals and context size where the agent records them.
- Skills page that lists the skills of your agents.

#### Workflows

- Workflows page: build a flow of steps for Claude Code, Codex and opencode on a canvas, with parallel steps, loops and conditions, and start it with a task in a folder. Needs Node.js.
- Past and running runs, with the status, prompt, output, time and tokens of each step.
- Stop button for a running run, also one started from the command line or a chat session.

#### Desktop app

- Window with a tray icon, notifications and an optional start at login.
- Cat on the desktop (Windows, and Linux with X11 or XWayland) that shows when a session needs you or has finished.
- Answer questions and permission requests, send messages, and stop or close sessions from the cat.
- Custom character packs for the cat.

#### Access and security

- The server listens on `127.0.0.1` only, and browsers log in with a single-use link.
- Optional access from your phone through Tailscale, off by default, with a list of logged-in devices that you can revoke.
- Tailscale page: a Host view and a Join view. The host sets up remote access in five numbered steps with a button or link for each, turn it on or off with no restart, make a login link, and see which devices are connected and logged in.
- The Tailscale page links to Tailscale when Serve is not enabled on the tailnet, and on Linux shows the one command that lets the button work.
- "Your computers" on the Tailscale page lists your other computers in the tailnet, with their system, whether they are online, and a link to open each.
- QR code and copy button for the login link, a confirm step before revoke or turning serve off, and a host badge in the terminal bar.
- Every page and browser tab title names the computer it comes from, with a `remote` mark on other devices.

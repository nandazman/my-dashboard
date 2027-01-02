//! One PTY owned by the server. Clients attach and detach; the child keeps running.

use std::{
    collections::VecDeque,
    ffi::OsString,
    io::{Read, Write},
    num::NonZeroU16,
    path::PathBuf,
    sync::{Arc, Mutex},
    thread,
    time::Duration,
};

#[cfg(target_os = "linux")]
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

use axum::body::Bytes;
use portable_pty::{CommandBuilder, MasterPty, PtySize, native_pty_system};
use tokio::sync::{
    broadcast::{self, error::RecvError},
    mpsc,
};

/// Output replayed to a client that attaches. Older output is dropped.
// ponytail: byte backstop for huge single lines and TUI streams with few line ends;
// REPLAY_LINES is the real retention. Raise this if 5000 ANSI-heavy lines hit it first.
pub const REPLAY_LIMIT: usize = 8 * 1024 * 1024;

/// The lines kept for a reconnect, matching the client scrollback in public/term.js.
const REPLAY_LINES: usize = 5000;

const REDRAW_PAUSE: Duration = Duration::from_millis(500);

const CURSOR_QUERY: &[u8] = b"\x1b[6n";

#[derive(Clone)]
pub enum Event {
    Output(Bytes),
    /// The size (columns, rows) of the output from here on.
    Size(u16, u16),
    /// The exit code.
    Exit(u32),
    /// An agent was started from this shell, in a terminal of its own.
    Agent,
}

/// What to run. The program is a full path, and nothing here is read by a shell.
pub struct Spec {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub cwd: String,
    /// Replaces the environment of the server.
    pub env: Option<Vec<(String, String)>>,
    /// Added to it.
    pub extra: Vec<(&'static str, String)>,
    pub cols: u16,
    pub rows: u16,
}

struct Shared {
    replay: Replay,
    exited: Option<u32>,
    /// The last output.
    active: f64,
    events: broadcast::Sender<Event>,
    /// None once the session is closed.
    master: Option<Box<dyn MasterPty + Send>>,
    /// ConPTY loses a resize sent while it starts, so until the first output only `size` is set.
    ready: bool,
    /// What the terminal shows now.
    screen: vt100::Parser,
    /// The size the clients asked for.
    size: PtySize,
    /// The size the ConPTY has.
    applied: PtySize,
}

/// What a client gets when it attaches.
pub struct Attached {
    /// Recent output with the terminal size (columns, rows) it was written for.
    pub replay: Vec<(u16, u16, Bytes)>,
    /// The start of the output is gone, so the replay may not give the whole screen.
    pub truncated: bool,
    /// The size now.
    pub size: (u16, u16),
    pub exited: Option<u32>,
    pub events: broadcast::Receiver<Event>,
}

impl Shared {
    fn apply_size(&mut self, size: PtySize) {
        if let Some(master) = &self.master {
            let _ = master.resize(size);
            self.applied = size;
            self.screen
                .screen_mut()
                .set_size(cells(size.rows), cells(size.cols));
        }
    }

    /// Keeps the screen up to date. A crash on strange output must not end the session, only the screen is lost.
    fn show(&mut self, data: &[u8]) {
        let screen = std::panic::AssertUnwindSafe(&mut self.screen);
        if std::panic::catch_unwind(move || { screen }.process(data)).is_err() {
            self.screen = blank(self.applied);
        }
    }

    /// As apply_size, for a size that stays: the clients hear of it.
    fn change_size(&mut self, size: PtySize) {
        if self.master.is_some() && self.applied != size {
            self.apply_size(size);
            let _ = self.events.send(Event::Size(size.cols, size.rows));
        }
    }
}

pub struct Session {
    shared: Arc<Mutex<Shared>>,
    input: mpsc::Sender<Bytes>,
    pub child_pid: Option<u32>,
    /// The child with everything it started.
    #[cfg(windows)]
    group: Option<crate::job::Group>,
    #[cfg(target_os = "linux")]
    pidfd: Option<OwnedFd>,
}

impl Spec {
    fn command(&self) -> CommandBuilder {
        let mut cmd = CommandBuilder::new(&self.program);
        cmd.args(&self.args);
        cmd.cwd(&self.cwd);
        match &self.env {
            Some(env) => {
                cmd.env_clear();
                for (key, value) in env {
                    cmd.env(key, value);
                }
            }
            // The port of this server is not for a dev server that is started in a session.
            None => cmd.env_remove("PORT"),
        }
        for name in crate::open_session::INHERITED {
            cmd.env_remove(name);
        }
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        for (key, value) in &self.extra {
            cmd.env(key, value);
        }
        cmd
    }

    /// The same program in the same folder and environment, but outside the terminal and without arguments.
    pub fn beside(&self) -> std::process::Command {
        let mut beside = std::process::Command::new(&self.program);
        beside
            .current_dir(&self.cwd)
            .env_clear()
            .envs(self.command().iter_full_env_as_str());
        beside
    }
}

impl Session {
    pub fn spawn(spec: Spec) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        #[cfg(windows)]
        crate::conpty::load()?;
        let start = size(spec.cols, spec.rows);
        let pair = native_pty_system().openpty(start)?;

        let mut reader = pair.master.try_clone_reader()?;
        let mut writer = pair.master.take_writer()?;
        let mut child = pair.slave.spawn_command(spec.command())?;
        let child_pid = child.process_id();
        #[cfg(windows)]
        let group = child
            .as_raw_handle()
            .and_then(|child| crate::job::Group::of(child).ok());

        // Open before the waiter can reap the child. A later close must never target a reused PID.
        #[cfg(target_os = "linux")]
        let pidfd = child_pid.and_then(|pid| {
            let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) };
            (fd >= 0).then(|| unsafe { OwnedFd::from_raw_fd(fd as i32) })
        });

        let shared = Arc::new(Mutex::new(Shared {
            replay: Replay::default(),
            exited: None,
            active: crate::js::now(),
            events: broadcast::channel(1024).0,
            master: Some(pair.master),
            ready: !cfg!(windows),
            screen: blank(start),
            size: start,
            applied: start,
        }));
        let (input, mut input_rx) = mpsc::channel::<Bytes>(64);

        thread::spawn(move || {
            while let Some(data) = input_rx.blocking_recv() {
                if writer
                    .write_all(&data)
                    .and_then(|_| writer.flush())
                    .is_err()
                {
                    break;
                }
            }
        });

        let reader_shared = shared.clone();
        let reply = input.clone();
        thread::spawn(move || {
            let mut buf = [0u8; 8192];
            let mut cursor_answered = !cfg!(windows);
            while let Ok(n @ 1..) = reader.read(&mut buf) {
                let mut data = buf[..n].to_vec();
                // portable-pty opens ConPTY with INHERIT_CURSOR: it asks for the cursor position
                // first and holds all output until answered. No client may be attached yet, so
                // answer here, and hide the question so that a replay does not ask it again.
                if !cursor_answered
                    && let Some(at) = data
                        .windows(CURSOR_QUERY.len())
                        .position(|w| w == CURSOR_QUERY)
                {
                    cursor_answered = true;
                    data.drain(at..at + CURSOR_QUERY.len());
                    let _ = reply.blocking_send(Bytes::from_static(b"\x1b[1;1R"));
                }
                if data.is_empty() {
                    continue;
                }
                let mut s = reader_shared.lock().unwrap();
                let applied = s.applied;
                s.replay.push(applied, &data, REPLAY_LIMIT, REPLAY_LINES);
                s.show(&data);
                s.active = crate::js::now();
                let _ = s.events.send(Event::Output(data.into()));
                if !s.ready {
                    s.ready = true;
                    let wanted = s.size;
                    s.change_size(wanted);
                }
            }
        });

        let exit_shared = shared.clone();
        thread::spawn(move || {
            let code = child.wait().map_or(1, |status| status.exit_code());
            let mut s = exit_shared.lock().unwrap();
            s.exited = Some(code);
            s.active = crate::js::now();
            let _ = s.events.send(Event::Exit(code));
        });

        Ok(Self {
            shared,
            input,
            child_pid,
            #[cfg(windows)]
            group,
            #[cfg(target_os = "linux")]
            pidfd,
        })
    }

    /// Snapshot and subscription are taken under one lock, so no output is lost or repeated.
    pub fn attach(&self) -> Attached {
        let s = self.shared.lock().unwrap();
        Attached {
            replay: s.replay.snapshot(s.screen.screen(), s.applied),
            truncated: s.replay.truncated,
            size: (s.applied.cols, s.applied.rows),
            exited: s.exited,
            events: s.events.subscribe(),
        }
    }

    /// The lines that the terminal shows now.
    pub fn screen(&self) -> Vec<String> {
        let s = self.shared.lock().unwrap();
        let lines = s.screen.screen().rows(0, s.applied.cols);
        lines.map(|line| line.trim_end().into()).collect()
    }

    pub fn codex_composer(&self, expected: Option<&str>) -> bool {
        let shared = self.shared.lock().unwrap();
        codex_composer(shared.screen.screen(), expected)
    }

    pub fn tell_agent(&self) {
        let _ = self.shared.lock().unwrap().events.send(Event::Agent);
    }

    pub async fn write(&self, data: Bytes) {
        let _ = self.input.send(data).await;
    }

    pub fn resize(&self, cols: u16, rows: u16) {
        let mut s = self.shared.lock().unwrap();
        s.size = size(cols, rows);
        if s.ready {
            let wanted = s.size;
            s.change_size(wanted);
        }
    }

    /// The size the clients asked for last.
    pub fn size(&self) -> (u16, u16) {
        let s = self.shared.lock().unwrap();
        (s.size.cols, s.size.rows)
    }

    /// The exit code once the child has ended, and the time of the last output.
    pub fn state(&self) -> (Option<u32>, f64) {
        let s = self.shared.lock().unwrap();
        (s.exited, s.active)
    }

    /// Makes a full-screen child draw everything again: one row less for a moment.
    pub async fn redraw(&self) {
        {
            let mut s = self.shared.lock().unwrap();
            if !s.ready {
                return;
            }
            let less = size(s.size.cols, s.size.rows - 1);
            s.apply_size(less);
        }
        // claude redraws only once the size has been stable for a moment.
        tokio::time::sleep(REDRAW_PAUSE).await;
        let mut s = self.shared.lock().unwrap();
        let wanted = s.size;
        s.apply_size(wanted);
    }

    /// Whether the child started this process, or is it. None if that cannot be told.
    pub fn has(&self, pid: u32) -> Option<bool> {
        if self.child_pid == Some(pid) {
            return Some(true);
        }
        #[cfg(windows)]
        return self.group.as_ref()?.has(pid);
        #[cfg(target_os = "linux")]
        {
            // portable-pty starts a new session. Jobs in the shell can have separate process groups.
            let sid = unsafe { libc::getsid(i32::try_from(pid).ok()?) };
            (sid > 0).then_some(sid as u32 == self.child_pid?)
        }
        #[cfg(not(any(windows, target_os = "linux")))]
        None
    }

    /// Waits for the end of the child.
    pub async fn exited(&self) {
        let (exited, mut events) = {
            let s = self.shared.lock().unwrap();
            (s.exited, s.events.subscribe())
        };
        if exited.is_none() {
            exit(&mut events).await;
        }
    }

    #[cfg(target_os = "linux")]
    fn signal(&self, signal: i32) {
        let Some(fd) = &self.pidfd else { return };
        let send = |flags: u32| unsafe {
            libc::syscall(
                libc::SYS_pidfd_send_signal,
                fd.as_raw_fd(),
                signal,
                std::ptr::null::<libc::siginfo_t>(),
                flags,
            )
        };
        const PIDFD_SIGNAL_PROCESS_GROUP: u32 = 1 << 2;
        if send(PIDFD_SIGNAL_PROCESS_GROUP) < 0 {
            // Before Linux 6.9 only the session leader can be signalled by pidfd.
            send(0);
        }
    }

    /// Closes the PTY, which tells the child to end, and gives it a moment to do so.
    pub async fn close(&self) {
        let (exited, mut events, master) = {
            let mut s = self.shared.lock().unwrap();
            (s.exited, s.events.subscribe(), s.master.take())
        };
        // Not under the lock: closing can block until the reader thread has taken the last output.
        thread::spawn(move || drop(master));
        if exited.is_none() {
            // The reader and writer still hold duplicates of the master on Linux.
            #[cfg(target_os = "linux")]
            self.signal(libc::SIGHUP);
            ended(&mut events).await;
            #[cfg(target_os = "linux")]
            if self.state().0.is_none() {
                self.signal(libc::SIGKILL);
                ended(&mut events).await;
            }
        }
    }

    /// On Windows the job also contains children started outside the terminal.
    /// False if the child still runs.
    pub async fn end(&self) -> bool {
        self.close().await;
        #[cfg(windows)]
        if let Some(group) = &self.group {
            let mut events = self.shared.lock().unwrap().events.subscribe();
            group.end();
            if self.state().0.is_none() {
                ended(&mut events).await;
            }
        }
        self.state().0.is_some()
    }
}

/// Waits a moment for the end of the child.
async fn ended(events: &mut broadcast::Receiver<Event>) {
    let _ = tokio::time::timeout(Duration::from_secs(3), exit(events)).await;
}

async fn exit(events: &mut broadcast::Receiver<Event>) {
    while !matches!(
        events.recv().await,
        Ok(Event::Exit(_)) | Err(RecvError::Closed)
    ) {}
}

fn size(cols: u16, rows: u16) -> PtySize {
    PtySize {
        cols,
        rows,
        pixel_width: 0,
        pixel_height: 0,
    }
}

fn cells(n: u16) -> NonZeroU16 {
    NonZeroU16::new(n).unwrap_or(NonZeroU16::MIN)
}

// Codex draws its placeholder dimmed, with the cursor immediately after the chevron.
// A selection menu, permission dialog or existing draft must never receive a sprite message.
fn codex_composer(screen: &vt100::Screen, expected: Option<&str>) -> bool {
    let (row, col) = screen.cursor_position();
    let (height, width) = screen.size();
    if row + 5 < height.get() || screen.hide_cursor() {
        return false;
    }
    let lines: Vec<_> = screen.rows(0, width.get()).collect();
    let Some(prompt) = lines.get(row as usize) else {
        return false;
    };
    let footer = &lines[row as usize + 1..];
    if let Some(text) = expected {
        // Codex hides the shortcut hint during editing. Leave wrapped or ambiguous pastes for review.
        return col > 2
            && prompt.strip_prefix("› ") == Some(text)
            && !footer.iter().any(|line| line.contains("Enter to"))
            && screen
                .cell(row, 2)
                .is_some_and(|c| !c.dim() && c.has_contents());
    }
    col == 2
        && prompt.starts_with("› ")
        && screen
            .cell(row, 2)
            .is_some_and(|c| c.dim() && c.has_contents())
        && footer
            .iter()
            .any(|line| line.contains("? for shortcuts") || line.contains("esc to interrupt"))
}

fn blank(size: PtySize) -> vt100::Parser {
    vt100::Parser::new(cells(size.rows), cells(size.cols), 0)
}

/// Recent output, grouped by the terminal size it was written for. The ConPTY does not repaint for a
/// new client, so output only looks right again in a terminal that goes through the same sizes.
#[derive(Default)]
struct Replay {
    parts: VecDeque<(PtySize, VecDeque<u8>)>,
    len: usize,
    lines: usize,
    truncated: bool,
}

impl Replay {
    fn snapshot(&self, screen: &vt100::Screen, current: PtySize) -> Vec<(u16, u16, Bytes)> {
        use vt100::{MouseProtocolEncoding as Encoding, MouseProtocolMode as Mode};

        let mut replay = Vec::new();
        // A long session can lose the initial mouse setup. Without it, wheel events never reach the app.
        if self.truncated {
            let mode = match screen.mouse_protocol_mode() {
                Mode::None => "",
                Mode::Press => "\x1b[?9h",
                Mode::PressRelease => "\x1b[?1000h",
                Mode::ButtonMotion => "\x1b[?1002h",
                Mode::AnyMotion => "\x1b[?1003h",
            };
            let encoding = match screen.mouse_protocol_encoding() {
                Encoding::Default => "",
                Encoding::Utf8 => "\x1b[?1005h",
                Encoding::Sgr => "\x1b[?1006h",
            };
            if !mode.is_empty() {
                let size = self.parts.front().map_or(current, |(size, _)| *size);
                replay.push((size.cols, size.rows, Bytes::from([mode, encoding].concat())));
            }
        }
        replay.extend(self.parts.iter().map(|(size, part)| {
            let (a, b) = part.as_slices();
            (size.cols, size.rows, Bytes::from([a, b].concat()))
        }));
        replay
    }

    /// Appends `data`; over `limit`, drops from the front up to the next line start so that a replay
    /// does not begin inside an escape sequence or a UTF-8 character. Keeps at most `line_limit`
    /// line ends, so a reconnect restores what the client's scrollback held.
    fn push(&mut self, size: PtySize, data: &[u8], limit: usize, line_limit: usize) {
        match self.parts.back_mut() {
            Some((last, part)) if *last == size => part.extend(data),
            _ => self.parts.push_back((size, data.iter().copied().collect())),
        }
        self.len += data.len();
        self.lines += data.iter().filter(|&&b| b == b'\n').count();
        while self.len > limit || self.lines > line_limit {
            self.truncated = true;
            let over = self.len.saturating_sub(limit);
            let (_, part) = self.parts.front_mut().unwrap();
            let cut = match part.iter().skip(over).position(|&b| b == b'\n') {
                Some(i) => over + i + 1,
                // No line end in this part: the byte cap cuts mid-line to stay bounded;
                // the line cap drops the part, its line continues in the next one.
                None if over > 0 => over.min(part.len()),
                None => part.len(),
            };
            self.lines -= part.iter().take(cut).filter(|&&b| b == b'\n').count();
            part.drain(..cut);
            self.len -= cut;
            if part.is_empty() {
                self.parts.pop_front();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn closes_a_linux_pty_while_the_reader_is_attached() {
        let session = Session::spawn(Spec {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), "exec sleep 30".into()],
            cwd: "/".into(),
            env: None,
            extra: Vec::new(),
            cols: 80,
            rows: 24,
        })
        .unwrap();
        let _attached = session.attach();
        assert_eq!(session.has(std::process::id()), Some(false));
        assert!(session.end().await);
    }

    #[test]
    fn codex_composer_rejects_drafts_and_approval_prompts() {
        let mut p = blank(size(80, 24));
        p.process(
            "\x1b[21;1H› \x1b[2mAsk Codex\x1b[0m\x1b[24;1H? for shortcuts\x1b[21;3H".as_bytes(),
        );
        assert!(codex_composer(p.screen(), None));
        assert!(!codex_composer(p.screen(), Some("draft")));
        p.process(b"\x1b[Kdraft\x1b[24;1H\x1b[K\x1b[21;8H");
        assert!(!codex_composer(p.screen(), Some("different")));
        assert!(codex_composer(p.screen(), Some("draft")));
        assert!(!codex_composer(p.screen(), None));
        p.process(b"\x1b[21;3H");
        assert!(!codex_composer(p.screen(), None));
        p.process(b"\x1b[24;1HEnter to approve\x1b[21;8H");
        assert!(!codex_composer(p.screen(), Some("draft")));
    }

    #[test]
    fn truncated_replay_restores_mouse_reporting_on_reattach() {
        let mut replay = Replay::default();
        let mut live = blank(size(80, 24));
        let setup = b"\x1b[?1002h\x1b[?1006h\n";
        live.process(setup);
        replay.push(size(80, 24), setup, 12, REPLAY_LINES);
        assert!(replay.truncated && replay.parts.is_empty());
        assert_eq!(replay.snapshot(live.screen(), size(80, 24)).len(), 1);
        replay.push(size(80, 24), b"recent\n", 12, REPLAY_LINES);
        let mut client = blank(size(80, 24));
        for (_, _, data) in replay.snapshot(live.screen(), size(80, 24)) {
            client.process(&data);
        }
        assert_eq!(
            client.screen().mouse_protocol_mode(),
            vt100::MouseProtocolMode::ButtonMotion
        );
        assert_eq!(
            client.screen().mouse_protocol_encoding(),
            vt100::MouseProtocolEncoding::Sgr
        );
    }

    #[test]
    fn replay_is_bounded_and_starts_on_a_line() {
        let mut replay = Replay::default();
        for i in 0..100 {
            // The size changes now and then, also inside what is kept at the end.
            let line = format!("line {i}\n");
            replay.push(size(80 + i / 3, 24), line.as_bytes(), 50, REPLAY_LINES);
            assert!(replay.len <= 50);
        }
        assert!(replay.truncated && replay.parts.len() > 1);
        let bytes: Vec<u8> = replay
            .parts
            .into_iter()
            .flat_map(|(_, part)| part)
            .collect();
        assert_eq!(bytes.len(), replay.len);
        let text = String::from_utf8(bytes).unwrap();
        assert!(text.starts_with("line "), "{text:?}");
        assert!(text.ends_with("line 99\n"), "{text:?}");
    }

    #[test]
    fn replay_keeps_the_scrollback_lines() {
        let mut replay = Replay::default();
        // A size change inside a line: the first part has no line end of its own.
        replay.push(size(80, 24), b"half a line", usize::MAX, 2);
        replay.push(size(100, 24), b" and a half\n", usize::MAX, 2);
        for i in 0..3 {
            let line = format!("line {i}\n");
            replay.push(size(100, 24), line.as_bytes(), usize::MAX, 2);
        }
        assert!(replay.truncated);
        assert_eq!(replay.lines, 2);
        let bytes: Vec<u8> = replay
            .parts
            .into_iter()
            .flat_map(|(_, part)| part)
            .collect();
        assert_eq!(String::from_utf8(bytes).unwrap(), "line 1\nline 2\n");

        // The byte cap still bounds one huge line without a line end.
        let mut huge = Replay::default();
        huge.push(size(80, 24), &[b'x'; 100], 50, 2);
        assert_eq!(huge.len, 50);
    }
}

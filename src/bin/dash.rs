//! `dash <claude|codex|opencode> [args]`: the program in this terminal, but owned by the
//! dashboard server (port: env PORT, default 4890). This terminal and the dashboard can both type, and
//! closing this terminal leaves the session running. If the session is closed with the button in the
//! dashboard, Windows also closes the shell tab. On Unix, control returns to the shell.
//! Without a server, or with input or output that is not a terminal, the program runs here as usual.

// Here only for the login secret.
#[allow(dead_code)]
#[path = "../auth.rs"]
mod auth;

use std::process::{Command, ExitCode};

type Error = Box<dyn std::error::Error + Send + Sync>;

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1);
    let tool = args.next().and_then(|t| t.into_string().ok());
    let Some(tool) = tool.filter(|t| matches!(t.as_str(), "claude" | "codex" | "opencode")) else {
        eprintln!("usage: dash <claude|codex|opencode> [arguments]");
        return ExitCode::from(2);
    };
    let args: Vec<_> = args.collect();
    if console::is_terminal() {
        match owned::run(&tool, &args) {
            Ok(code) => std::process::exit(code),
            Err(e) => eprintln!("dash: {e}. {tool} runs here, without the dashboard."),
        }
    }
    match run_here(&tool, &args) {
        // A Windows exit code can be larger than an ExitCode holds.
        Ok(code) => std::process::exit(code),
        Err(e) => {
            eprintln!("dash: could not start {tool}: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run_here(tool: &str, args: &[std::ffi::OsString]) -> std::io::Result<i32> {
    let mut command = Command::new(skills::program(tool)?);
    command.args(args);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        Err(command.exec())
    }
    #[cfg(windows)]
    {
        console::leave_ctrl_c_to_the_child();
        Ok(command.status()?.code().unwrap_or(1))
    }
}

mod owned {
    use std::{ffi::OsString, sync::mpsc, thread, time::Duration};

    use futures_util::{SinkExt, StreamExt};
    use serde_json::json;
    use tokio::{
        sync::mpsc::unbounded_channel,
        time::{Instant, interval, sleep_until, timeout},
    };
    use tokio_tungstenite::{
        connect_async,
        tungstenite::{Message, client::IntoClientRequest},
    };

    use crate::{
        Error,
        auth::{Access, same},
        console::{self, write},
    };

    const CONNECT_TIME: Duration = Duration::from_secs(3);
    /// The last output can come after the news that the program ended.
    const LAST_OUTPUT: Duration = Duration::from_millis(300);

    /// Whether the full-screen view is on after this output. None if the output does not change that.
    fn full_screen_after(data: &[u8]) -> Option<bool> {
        let at = data
            .windows(8)
            .rposition(|w| w.starts_with(b"\x1b[?1049"))?;
        Some(data[at + 7] == b'h')
    }

    /// Turns off what a program that was cut off can leave on: its keyboard and mouse modes, a hidden cursor and colours.
    fn reset(full_screen: bool) {
        if full_screen {
            write(b"\x1b[?1049l");
        }
        write(b"\x1b[?9001l\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1006l\x1b[?1004l\x1b[?2004l\x1b[?1l\x1b[<u\x1b[?25h\x1b[0m");
    }

    /// The exit code. An error means that nothing was started.
    #[tokio::main(flavor = "current_thread")]
    pub async fn run(tool: &str, args: &[OsString]) -> Result<i32, Error> {
        let port: u16 = match std::env::var("PORT") {
            Ok(port) => port.parse()?,
            Err(_) => 4890,
        };
        let text = |s: &OsString| s.clone().into_string().map_err(|_| "unreadable argument");
        let args = args.iter().map(text).collect::<Result<Vec<_>, _>>()?;
        let cwd = std::env::current_dir()?;
        let cwd = cwd.to_str().ok_or("the folder has an unreadable name")?;
        // Windows also keeps the folder of each drive there, under names that start with "=".
        let env: Vec<_> = std::env::vars_os()
            .filter_map(|(name, value)| Some((name.into_string().ok()?, value.into_string().ok()?)))
            .filter(|(name, _)| !name.is_empty() && !name.starts_with('='))
            .collect();

        let access = Access::load(port)?;
        let code = access.dash_code()?;
        let mut request = format!("ws://127.0.0.1:{port}/ws/dash").into_client_request()?;
        request.headers_mut().insert("x-dash-code", code.parse()?);
        let (mut socket, response) = timeout(CONNECT_TIME, connect_async(request))
            .await
            .ok()
            .and_then(Result::ok)
            .ok_or_else(|| format!("no dashboard answers on port {port}"))?;
        let proof = response.headers().get("x-dash-proof");
        let proof = proof.and_then(|p| p.to_str().ok()).unwrap_or("");
        if !same(proof, &access.dash_proof(&code)) {
            return Err(format!("another program answers on port {port}").into());
        }

        let mut size = console::size().unwrap_or((80, 24));
        let first = json!({ "tool": tool, "args": args, "cwd": cwd, "env": env, "cols": size.0, "rows": size.1, "console": console::processes() });
        #[cfg(unix)]
        let mut terminate =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
        socket.send(Message::text(first.to_string())).await?;
        let mut waiting = match socket.next().await {
            Some(Ok(Message::Text(text))) if text.starts_with("error ") => {
                return Err(text["error ".len()..].to_string().into());
            }
            Some(Ok(message)) => Some(message),
            _ => return Err("the dashboard did not start it".into()),
        };

        #[cfg(windows)]
        let shell = crate::shell::Shell::find();
        #[cfg(windows)]
        let raw = console::Raw::enter()?;
        #[cfg(unix)]
        let raw = match console::Raw::enter() {
            Ok(raw) => raw,
            Err(error) => {
                // Returning an error here would start the program again in this shell.
                eprintln!("dash: {error}. The session is running in the dashboard.");
                return Ok(1);
            }
        };
        // Its own thread and no limit: a terminal in which text is being selected takes no output for a while.
        let (output, to_write) = mpsc::channel::<axum::body::Bytes>();
        let writer = thread::spawn(move || {
            let mut full_screen = false;
            for data in to_write {
                full_screen = full_screen_after(&data).unwrap_or(full_screen);
                write(&data);
            }
            full_screen
        });
        let (typed, mut input) = unbounded_channel();
        thread::spawn(move || {
            while let Some(data) = console::read() {
                if typed.send(data).is_err() {
                    return;
                }
            }
        });

        #[cfg(unix)]
        let stop = async {
            terminate.recv().await;
        };
        #[cfg(windows)]
        let stop = std::future::pending::<()>();
        tokio::pin!(stop);
        let mut look = interval(Duration::from_millis(200));
        let mut ended: Option<(i32, Instant)> = None;
        let mut closed = false;
        loop {
            let message = match waiting.take() {
                Some(message) => message,
                None => tokio::select! {
                    message = socket.next() => match message {
                        Some(Ok(message)) => message,
                        _ => break,
                    },
                    _ = &mut stop => break,
                    Some(data) = input.recv() => {
                        if socket.send(Message::binary(data)).await.is_err() {
                            break;
                        }
                        continue;
                    }
                    _ = look.tick() => {
                        if let Some(now) = console::size().filter(|now| *now != size) {
                            size = now;
                            let resize = format!("resize {} {}", now.0, now.1);
                            if socket.send(Message::text(resize)).await.is_err() {
                                break;
                            }
                        }
                        continue;
                    }
                    _ = sleep_until(ended.map_or_else(Instant::now, |(_, at)| at)), if ended.is_some() => break,
                },
            };
            match message {
                Message::Binary(data) => {
                    let _ = output.send(data);
                }
                Message::Text(text) => {
                    closed |= *text == *"closed";
                    if let Some(code) = text.strip_prefix("exit ") {
                        // As Windows gives it: a crash is a number over i32::MAX.
                        let code = code.parse::<u32>().unwrap_or(1) as i32;
                        ended = Some((code, Instant::now() + LAST_OUTPUT));
                    }
                }
                Message::Close(_) => break,
                _ => {}
            }
        }
        drop(output);
        let full_screen = writer.join().unwrap_or(false);
        reset(full_screen);
        drop(raw);
        Ok(match ended {
            Some(_) if closed => {
                #[cfg(windows)]
                if !shell.is_some_and(|shell| shell.end()) {
                    eprintln!(
                        "\ndash: the session was closed in the dashboard. This terminal stays open, because dash was not typed in its shell."
                    );
                }
                0
            }
            Some((code, _)) => code,
            None => {
                eprintln!(
                    "\ndash: the connection ended. If the dashboard still runs, so does the session: http://127.0.0.1:{port}/"
                );
                1
            }
        })
    }
}

#[cfg(unix)]
mod console {
    use std::io::{self, IsTerminal, Read, Write};

    pub fn is_terminal() -> bool {
        io::stdin().is_terminal() && io::stdout().is_terminal()
    }

    /// The shell of this terminal: the first process of its session.
    pub fn processes() -> Vec<u32> {
        // SAFETY: takes no pointers.
        u32::try_from(unsafe { libc::getsid(0) })
            .into_iter()
            .collect()
    }

    pub struct Raw(libc::termios);

    impl Raw {
        pub fn enter() -> io::Result<Self> {
            let mut saved = std::mem::MaybeUninit::uninit();
            // SAFETY: tcgetattr initializes saved on success. The changed copy lives through tcsetattr.
            unsafe {
                if libc::tcgetattr(libc::STDIN_FILENO, saved.as_mut_ptr()) != 0 {
                    return Err(io::Error::last_os_error());
                }
                let saved = saved.assume_init();
                let mut raw = saved;
                libc::cfmakeraw(&mut raw);
                if libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &raw) != 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(Self(saved))
            }
        }
    }

    impl Drop for Raw {
        fn drop(&mut self) {
            // SAFETY: saved by tcgetattr on this terminal.
            unsafe { libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &self.0) };
        }
    }

    pub fn size() -> Option<(u16, u16)> {
        let mut size = std::mem::MaybeUninit::<libc::winsize>::uninit();
        // SAFETY: TIOCGWINSZ writes a winsize on success.
        unsafe {
            if libc::ioctl(libc::STDOUT_FILENO, libc::TIOCGWINSZ, size.as_mut_ptr()) != 0 {
                return None;
            }
            let size = size.assume_init();
            Some((size.ws_col, size.ws_row))
        }
    }

    pub fn read() -> Option<Vec<u8>> {
        let mut data = vec![0; 4096];
        let len = io::stdin().read(&mut data).ok()?;
        data.truncate(len);
        (len > 0).then_some(data)
    }

    pub fn write(data: &[u8]) {
        let mut out = io::stdout().lock();
        let _ = out.write_all(data).and_then(|_| out.flush());
    }
}

#[cfg(windows)]
mod console {
    use std::{io, ptr};

    use windows_sys::Win32::{
        Foundation::HANDLE,
        Storage::FileSystem::WriteFile,
        System::Console::{
            CONSOLE_SCREEN_BUFFER_INFO, CTRL_C_EVENT, DISABLE_NEWLINE_AUTO_RETURN,
            ENABLE_PROCESSED_OUTPUT, ENABLE_VIRTUAL_TERMINAL_INPUT,
            ENABLE_VIRTUAL_TERMINAL_PROCESSING, GetConsoleMode, GetConsoleOutputCP,
            GetConsoleProcessList, GetConsoleScreenBufferInfo, GetStdHandle, ReadConsoleW,
            STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, SetConsoleCtrlHandler, SetConsoleMode,
            SetConsoleOutputCP,
        },
    };

    const UTF8: u32 = 65001;

    /// All in this console, also the shell that dash was typed in.
    pub fn processes() -> Vec<u32> {
        let mut here = [0u32; 256];
        // SAFETY: the pointer and length are of `here`.
        let n = unsafe { GetConsoleProcessList(here.as_mut_ptr(), here.len() as u32) };
        here.get(..n as usize).unwrap_or_default().to_vec()
    }

    fn input() -> HANDLE {
        // SAFETY: takes no pointers.
        unsafe { GetStdHandle(STD_INPUT_HANDLE) }
    }

    fn output() -> HANDLE {
        // SAFETY: takes no pointers.
        unsafe { GetStdHandle(STD_OUTPUT_HANDLE) }
    }

    fn mode(handle: HANDLE) -> Option<u32> {
        let mut mode = 0;
        // SAFETY: the pointer is to a local value.
        (unsafe { GetConsoleMode(handle, &mut mode) } != 0).then_some(mode)
    }

    pub fn is_terminal() -> bool {
        mode(input()).is_some() && mode(output()).is_some()
    }

    /// Keys come as terminal sequences, output is taken as it is. Dropping it puts the console back.
    pub struct Raw {
        input: u32,
        output: u32,
        page: u32,
    }

    impl Raw {
        pub fn enter() -> io::Result<Self> {
            let failed = io::Error::last_os_error;
            let raw = Self {
                input: mode(input()).ok_or_else(failed)?,
                output: mode(output()).ok_or_else(failed)?,
                // SAFETY: takes no pointers.
                page: unsafe { GetConsoleOutputCP() },
            };
            let shown = raw.output
                | ENABLE_PROCESSED_OUTPUT
                | ENABLE_VIRTUAL_TERMINAL_PROCESSING
                | DISABLE_NEWLINE_AUTO_RETURN;
            // SAFETY: takes no pointers. On an error `raw` puts back what was changed.
            unsafe {
                if SetConsoleMode(input(), ENABLE_VIRTUAL_TERMINAL_INPUT) == 0
                    || SetConsoleMode(output(), shown) == 0
                    || SetConsoleOutputCP(UTF8) == 0
                {
                    return Err(failed());
                }
            }
            Ok(raw)
        }
    }

    impl Drop for Raw {
        fn drop(&mut self) {
            // SAFETY: takes no pointers.
            unsafe {
                SetConsoleMode(input(), self.input);
                SetConsoleMode(output(), self.output);
                SetConsoleOutputCP(self.page);
            }
        }
    }

    /// Columns and rows of the window.
    pub fn size() -> Option<(u16, u16)> {
        let mut info = CONSOLE_SCREEN_BUFFER_INFO::default();
        // SAFETY: the pointer is to a local value.
        if unsafe { GetConsoleScreenBufferInfo(output(), &mut info) } == 0 {
            return None;
        }
        let window = info.srWindow;
        let span = |from: i16, to: i16| u16::try_from(i32::from(to) - i32::from(from) + 1).ok();
        Some((
            span(window.Left, window.Right)?,
            span(window.Top, window.Bottom)?,
        ))
    }

    /// What was typed, as UTF-8. None when the console is gone.
    pub fn read() -> Option<Vec<u8>> {
        let mut buffer = [0u16; 4096];
        let mut len = 0;
        loop {
            let (mut read, free) = (0, buffer.len() - len);
            // SAFETY: `free` is what is left of `buffer` after `len`.
            let ok = unsafe {
                let at = buffer.as_mut_ptr().add(len);
                ReadConsoleW(input(), at.cast(), free as u32, &mut read, ptr::null())
            };
            if ok == 0 || read == 0 {
                return None;
            }
            len += read as usize;
            // The other half of a character comes with the next read.
            if len == buffer.len() || !matches!(buffer[len - 1], 0xD800..=0xDBFF) {
                return Some(String::from_utf16_lossy(&buffer[..len]).into_bytes());
            }
        }
    }

    pub fn write(mut data: &[u8]) {
        while !data.is_empty() {
            let mut written = 0;
            // SAFETY: the pointer and length are of `data`.
            let ok = unsafe {
                let len = data.len() as u32;
                WriteFile(output(), data.as_ptr(), len, &mut written, ptr::null_mut())
            };
            if ok == 0 || written == 0 {
                return;
            }
            data = &data[written as usize..];
        }
    }

    pub fn leave_ctrl_c_to_the_child() {
        unsafe extern "system" fn handler(event: u32) -> i32 {
            i32::from(event == CTRL_C_EVENT)
        }
        // SAFETY: the handler is a plain function that lives as long as the program.
        unsafe { SetConsoleCtrlHandler(Some(handler), 1) };
    }
}

/// The shell that dash was typed in.
#[cfg(windows)]
mod shell {
    use std::{ffi::c_void, path::Path, ptr};

    use windows_sys::{
        Wdk::System::Threading::{
            NtQueryInformationProcess, PROCESSINFOCLASS, ProcessBasicInformation,
            ProcessCommandLineInformation,
        },
        Win32::{
            Foundation::{CloseHandle, FILETIME, HANDLE},
            System::Threading::{
                GetCurrentProcess, GetProcessTimes, OpenProcess, PROCESS_BASIC_INFORMATION,
                PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE, QueryFullProcessImageNameW,
                TerminateProcess,
            },
        },
    };

    /// An open process. While it is open, Windows gives its number to no other process.
    struct Process(HANDLE);

    impl Drop for Process {
        fn drop(&mut self) {
            // SAFETY: nothing else closes this handle.
            unsafe { CloseHandle(self.0) };
        }
    }

    impl Process {
        fn query<T>(&self, class: PROCESSINFOCLASS, buffer: &mut [T]) -> bool {
            let size = size_of_val(buffer) as u32;
            let into = buffer.as_mut_ptr().cast::<c_void>();
            // SAFETY: the pointer and size are of `buffer`.
            unsafe { NtQueryInformationProcess(self.0, class, into, size, ptr::null_mut()) == 0 }
        }

        /// The process that started this one, if it still runs in this console. An older process with the
        /// number of a parent that is gone cannot pass for it: it must have started before its child.
        fn parent(&self) -> Option<Self> {
            let mut info = [PROCESS_BASIC_INFORMATION::default()];
            if !self.query(ProcessBasicInformation, &mut info) {
                return None;
            }
            let id = u32::try_from(info[0].InheritedFromUniqueProcessId).ok()?;
            let access = PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE;
            // SAFETY: takes no pointers.
            let parent = Self(unsafe { OpenProcess(access, 0, id) });
            if parent.0.is_null() || parent.started()? > self.started()? {
                return None;
            }
            crate::console::processes().contains(&id).then_some(parent)
        }

        fn started(&self) -> Option<u64> {
            let mut t = [FILETIME::default(); 4];
            let [a, b, c, d] = &mut t;
            // SAFETY: the pointers are to local values.
            let ok = unsafe { GetProcessTimes(self.0, a, b, c, d) };
            (ok != 0).then(|| u64::from(t[0].dwHighDateTime) << 32 | u64::from(t[0].dwLowDateTime))
        }

        fn program(&self) -> Option<String> {
            let mut text = [0u16; 1024];
            let mut len = text.len() as u32;
            // SAFETY: `len` is the length of `text`.
            let ok = unsafe { QueryFullProcessImageNameW(self.0, 0, text.as_mut_ptr(), &mut len) };
            (ok != 0).then(|| String::from_utf16_lossy(&text[..len as usize]))
        }

        fn command_line(&self) -> Option<String> {
            // A UNICODE_STRING (its length in bytes comes first), then the text: at most 64 KB.
            let mut buffer = vec![0u64; 9 * 1024];
            if !self.query(ProcessCommandLineInformation, &mut buffer) {
                return None;
            }
            let len = usize::from(buffer[0] as u16) / 2;
            let text = buffer[2..].iter();
            let text = text.flat_map(|n| [*n, n >> 16, n >> 32, n >> 48].map(|n| n as u16));
            Some(String::from_utf16_lossy(
                &text.take(len).collect::<Vec<_>>(),
            ))
        }
    }

    pub struct Shell(Process);

    impl Shell {
        /// Looked up at the start, so that the number of a parent that ends meanwhile is never used.
        pub fn find() -> Option<Self> {
            // SAFETY: takes no pointers. This handle needs no closing, and closing it does nothing.
            let me = Process(unsafe { GetCurrentProcess() });
            let mut shell = me.parent()?;
            let (program, line) = (shell.program()?, shell.command_line()?);
            if !waits_for_commands(&program, &line) {
                return None;
            }
            // bash starts a program from a copy of itself, which only waits. The shell is one up then.
            if name(&program) == "bash"
                && let Some(first) = shell.parent()
                && first.program().as_ref() == Some(&program)
                && first.command_line().as_ref() == Some(&line)
            {
                shell = first;
            }
            Some(Self(shell))
        }

        /// Ends it with code 0, for which Windows Terminal closes the tab.
        pub fn end(&self) -> bool {
            // SAFETY: the handle is open as long as `self`.
            unsafe { TerminateProcess(self.0.0, 0) != 0 }
        }
    }

    fn name(program: &str) -> String {
        let name = Path::new(program).file_stem().unwrap_or_default();
        name.to_string_lossy().to_lowercase()
    }

    /// True for a shell that somebody types in: not one that runs a script or a single command, as for a
    /// .cmd file. An option that is not known here counts as such a command.
    pub fn waits_for_commands(program: &str, command_line: &str) -> bool {
        let mut args = words(command_line).into_iter().skip(1);
        match &*name(program) {
            "cmd" => {
                let switches = args.filter(|a| a.starts_with('/'));
                let switches = switches.flat_map(|a| {
                    let parts = a[1..].split('/');
                    parts.filter_map(|s| s.chars().next()).collect::<Vec<_>>()
                });
                let mut runs = switches.filter(|s| "ckr".contains(*s));
                runs.next().is_none_or(|s| s == 'k')
            }
            "powershell" | "pwsh" => {
                while let Some(arg) = args.next() {
                    let Some(option) = arg.strip_prefix(['-', '/']) else {
                        return false;
                    };
                    // Any shorter form that is still clear is allowed.
                    let is = |full: &str, least: &str| {
                        option.starts_with(least) && full.starts_with(option)
                    };
                    if is("noexit", "noe") {
                        return true;
                    }
                    let alone = is("nologo", "nol")
                        || is("noprofile", "nop")
                        || is("login", "l")
                        || ["sta", "mta", "i", "interactive"].contains(&option);
                    let valued = is("executionpolicy", "ex")
                        || is("windowstyle", "w")
                        || is("workingdirectory", "wo")
                        || ["ep", "wd"].contains(&option);
                    if valued {
                        args.next();
                    } else if !alone {
                        return false;
                    }
                }
                true
            }
            "bash" => args.all(|a| {
                let letters = a.strip_prefix('-').unwrap_or("");
                ["--login", "--norc", "--noprofile"].contains(&&*a)
                    || !letters.is_empty() && letters.chars().all(|c| "il".contains(c))
            }),
            _ => false,
        }
    }

    /// The words of a command line in lower case, without quotes.
    fn words(line: &str) -> Vec<String> {
        let mut words = vec![String::new()];
        let mut quoted = false;
        for c in line.trim().chars() {
            match c {
                '"' => quoted = !quoted,
                ' ' | '\t' if !quoted => words.push(String::new()),
                c => words.last_mut().unwrap().extend(c.to_lowercase()),
            }
        }
        words.retain(|w| !w.is_empty());
        words
    }

    #[cfg(test)]
    mod tests {
        use super::waits_for_commands;

        #[test]
        fn tells_a_shell_that_is_typed_in_from_one_that_runs_a_command() {
            let ps = r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe";
            let (pwsh, cmd) = (r"C:\Program Files\PowerShell\7\pwsh.exe", r"C:\W\cmd.exe");
            let bash = r"C:\Program Files\Git\usr\bin\bash.exe";
            for (program, line) in [
                (ps, "powershell"),
                (
                    ps,
                    r#""C:\Program Files\x\powershell.exe" -NoLogo -ep Bypass"#,
                ),
                (ps, r"powershell -NoExit -Command claude"),
                (
                    pwsh,
                    "pwsh.exe -nop -WorkingDirectory \"C:\\a b\" -noe -c x",
                ),
                (cmd, r"C:\W\cmd.exe"),
                (cmd, "cmd /D /K claude.cmd"),
                (cmd, "cmd /s /k dash /c"),
                (bash, r#""C:\Program Files\Git\bin\bash.exe" --login -i"#),
                (bash, "bash -il"),
            ] {
                assert!(waits_for_commands(program, line), "{line}");
            }
            for (program, line) in [
                (ps, "powershell -Command claude"),
                (ps, r"powershell -NoProfile -File C:\x.ps1 -NoExit"),
                (ps, "powershell claude"),
                (pwsh, "pwsh -e AAAA"),
                (cmd, r#"C:\W\cmd.exe /c ""C:\x\claude.cmd" /k""#),
                (cmd, "cmd /d/c x"),
                (cmd, "cmd /R x"),
                (bash, "bash -c claude"),
                (bash, "bash -lc claude"),
                (bash, "bash start.sh"),
                (r"C:\x\node.exe", "node"),
                (r"C:\x\WindowsTerminal.exe", "wt"),
                (r"C:\x\explorer.exe", "explorer"),
            ] {
                assert!(!waits_for_commands(program, line), "{line}");
            }
        }
    }
}

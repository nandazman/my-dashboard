//! How other programs are started: test commands, prompts as arguments, and programs that outlive the server.

use std::{
    env, io,
    process::{Command, Stdio},
};

/// Set by Claude Code or Codex for its own children. If the dashboard was started from a session, the new one must not inherit them.
pub const INHERITED: [&str; 16] = [
    "CODEX_SESSION_ID",
    "CODEX_THREAD_ID",
    "CODEX_TOOL_CALL_ID",
    "CLAUDECODE",
    "AI_AGENT",
    "CLAUDE_PID",
    "CLAUDE_EFFORT",
    "CLAUDE_CODE_CHILD_SESSION",
    "CLAUDE_CODE_CHILD_NOTES_DIR",
    "CLAUDE_CODE_SESSION_ID",
    "CLAUDE_CODE_SESSION_ATTENDED",
    "CLAUDE_CODE_MESSAGING_SOCKET",
    "CLAUDE_CODE_MESSAGING_TOKEN",
    "CLAUDE_CODE_STARTER_READS_FOLDER_SETTINGS",
    "CLAUDE_CODE_ENTRYPOINT",
    "CLAUDE_CODE_EXECPATH",
];

/// A command from an environment variable that holds a JSON array. None if it is not set.
pub fn command_from(name: &str) -> io::Result<Option<Vec<String>>> {
    let Some(text) = env::var(name).ok().filter(|t| !t.is_empty()) else {
        return Ok(None);
    };
    let command: Vec<String> = serde_json::from_str(&text)?;
    if command.is_empty() {
        return Err(io::Error::other(format!("{name} is empty")));
    }
    Ok(Some(command))
}

/// Starts a program that lives on after the server.
pub fn detach(mut command: Command) -> io::Result<()> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED: u32 = 0x8 | 0x200; // no console, own process group
        const BREAKAWAY: u32 = 0x0100_0000;
        // The job of job.rs ends everything in it with the server, so this program must leave it.
        command.creation_flags(DETACHED | BREAKAWAY);
        match command.spawn() {
            // The server itself runs in a job that nothing may leave.
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                command.creation_flags(DETACHED);
            }
            result => return result.map(drop),
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let mut child = command.process_group(0).spawn()?;
        std::thread::spawn(move || child.wait());
        Ok(())
    }
    #[cfg(not(unix))]
    command.spawn().map(drop)
}

/// "--" ends the options. A single word such as "update" would still run that claude subcommand,
/// so it gets a leading space, as does a leading "-". Slash commands are left as they are.
pub fn args_for(prompt: &str) -> [String; 2] {
    let word =
        !prompt.is_empty() && !prompt.starts_with('/') && !prompt.contains(crate::js::is_space);
    let space = if word || prompt.starts_with('-') {
        " "
    } else {
        ""
    };
    ["--".into(), format!("{space}{prompt}")]
}

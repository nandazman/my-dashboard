# ConPTY from Microsoft

`conpty.dll` and `OpenConsole.exe` (x64), unchanged. `build.rs` copies both beside the built exe, and `src/conpty.rs` loads them from there by full path, before portable-pty looks for them. It checks both hashes first. If a file is missing or different, no terminal starts. After an update of the files, change the hashes there too. Ship them with the exe.

- Source: NuGet package `Microsoft.Windows.Console.ConPTY` 1.25.261218001,
  https://api.nuget.org/v3-flatcontainer/microsoft.windows.console.conpty/1.25.261218001/microsoft.windows.console.conpty.1.25.261218001.nupkg
- Files in it: `runtimes/win-x64/native/conpty.dll`, `build/native/runtimes/x64/OpenConsole.exe`
- Checked on 2026-12-25: Authenticode status `Valid`, signer `CN=Microsoft Corporation, O=Microsoft Corporation, L=Redmond, S=Washington, C=US`
- License: MIT, see `LICENSE` (from https://github.com/microsoft/terminal)

SHA-256:

```
86e2d70f26646b6d717471d31d3c66651de9c2d96fd3e893a798e1682c9054ed  the .nupkg
0942fb3251d93a0da10fdb14a67addd841ed884fa2e3198edebcf11a226d6a12  conpty.dll
df8593637a0609b291633c5652bdf887b3d7375c2e68194f56a6593525744980  OpenConsole.exe
```

Why: the ConPTY built into Windows 10 (19045) gives the character 0x0F a cell of its own. Claude Code sends 0x0F with its first output after a pause, so the cursor was one cell off and the space typed at that moment was not drawn.

Unlike the Windows 10 one, this ConPTY does not repaint after a resize. The browser terminal must reflow (`buildNumber` in `public/term.js`), and a replay must go through the same sizes (`Replay` in `src/session.rs`).

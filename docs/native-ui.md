# Native Rust UI (on hold)

Status: on hold since 26 December 2026. Nothing is built.

## Idea

Drop the browser and the webview. One native Rust desktop app, no web pages.

- Keep: the Rust server, the answer support, the cat's drawing and walking.
- Replace: the dashboard pages, the cat's list and the toasts.
- Toolkit to try first: GPUI (also possible: egui, Slint, iced).

## Expected gain

Probably less memory and a faster start. Probably little change in everyday use,
because the screens still wait for the server's data (25 to 360 ms in one check of
`/api/runs`, `/api/session`, `/api/refs` and `/api/history` on 26 December 2026).
The app's memory and startup time have not been measured.

## Before the full rewrite

1. Measure the current app's memory and startup time.
2. Build one screen in GPUI and compare. Test the terminal view early: it is the riskiest part.

## Open points

- Previews of HTML pages still need something that renders HTML.
- Phone pairing is designed but not built. Without a browser, it would need a mobile
  app.

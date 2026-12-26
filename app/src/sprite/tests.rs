//! The windows of the sprite. No test here may show a window on the user's desktop: `draws_every_mood` only
//! makes pictures in memory, and `works_on_a_desktop_of_its_own` refuses to run on the normal desktop.
//! test-evidence/sprite/run-hidden.ps1 makes one that is never shown.

use std::{
    fs,
    io::Write as _,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

use super::*;
use crate::{
    server::{Choice, Pick},
    watch::{Close, Kind, Sub},
};
use tauri::Manager;

/// In place of the real mouse: x, y and whether the button is down.
pub static MOUSE: Mutex<Option<(i32, i32, bool)>> = Mutex::new(None);
/// In place of a real full-screen program: where its window is.
pub static GAME: Mutex<Option<Area>> = Mutex::new(None);

/// Pictures drawn, for the cost of a mood.
pub static DRAWN: AtomicUsize = AtomicUsize::new(0);

fn out() -> Option<PathBuf> {
    std::env::var_os("SPRITE_OUT").map(PathBuf::from)
}

/// Blue, green, red, alpha, premultiplied, on a colour or, without one, as it is.
fn save(name: &str, pixels: &[u8], width: usize, back: Option<[u8; 3]>) {
    let Some(folder) = out() else { return };
    let rgba: Vec<u8> = pixels
        .chunks_exact(4)
        .flat_map(|p| match back {
            Some(b) => {
                let over =
                    |c: u8, b: u8| c.saturating_add((b as u32 * (255 - p[3]) as u32 / 255) as u8);
                [over(p[2], b[0]), over(p[1], b[1]), over(p[0], b[2]), 255]
            }
            None => [p[2], p[1], p[0], 255],
        })
        .collect();
    let file = fs::File::create(folder.join(name)).unwrap();
    let mut encoder = png::Encoder::new(file, width as u32, (rgba.len() / width / 4) as u32);
    encoder.set_color(png::ColorType::Rgba);
    encoder
        .write_header()
        .unwrap()
        .write_image_data(&rgba)
        .unwrap();
}

/// Pictures side by side.
fn join(all: &[Vec<u8>], side: usize) -> Vec<u8> {
    (0..side)
        .flat_map(|y| {
            all.iter()
                .flat_map(move |p| p[y * side * 4..][..side * 4].to_vec())
        })
        .collect()
}

#[test]
fn draws_every_mood() {
    paint::start();
    let cat = Pack::calico();
    let moods = [
        Mood::Idle,
        Mood::Sleeping,
        Mood::Working,
        Mood::Asking,
        Mood::Finished,
        Mood::Dragged,
        Mood::Walking,
    ];
    for (size, zoom) in [(96, 1.0), (64, 1.0), (96, 2.0)] {
        for (theme, back) in [("light", [217, 223, 220]), ("dark", [20, 30, 36])] {
            let mut canvas = Canvas::new(size, zoom).unwrap();
            let mut all = Vec::new();
            for (i, mood) in moods.into_iter().enumerate() {
                let strip = cat.strip(mood, (size as f32 * zoom) as u32).unwrap();
                let marks = Marks {
                    count: [3, 0, 12, 4, 1, 120, 2][i],
                    asks: mood == Mood::Asking,
                    muted: i == 2 || i == 3,
                    dark: theme == "dark",
                };
                let lean = if mood == Mood::Dragged { 14.0 } else { 0.0 };
                let look = Look {
                    lean,
                    ..Look::default()
                };
                canvas.draw(&strip, strip.ms.len() / 2, &look, &marks);
                // The corners let the mouse through, the middle does not.
                let (pixels, side) = (canvas.pixels(), canvas.side as usize);
                assert_eq!(pixels[3], 0, "{mood:?}");
                let middle = pixels[(side * (side * 3 / 5) + side / 2) * 4 + 3];
                assert!(middle > 0, "{mood:?}");
                // Premultiplied: no colour is brighter than its alpha.
                assert!(
                    pixels
                        .chunks_exact(4)
                        .all(|p| p[..3].iter().all(|c| *c <= p[3]))
                );
                all.push(pixels.to_vec());
            }
            let side = canvas.side as usize;
            save(
                &format!("native-{size}-{}-{theme}.png", zoom * 100.0),
                &join(&all, side),
                side * all.len(),
                Some(back),
            );
        }
    }
}

/// Everything together, with real windows on a desktop that nobody sees.
#[test]
#[ignore = "needs a desktop of its own: test-evidence/sprite/run-hidden.ps1"]
fn works_on_a_desktop_of_its_own() {
    use windows_sys::Win32::System::{StationsAndDesktops::*, Threading::GetCurrentThreadId};
    let mut name = [0u16; 64];
    // SAFETY: the buffer is as long as said.
    unsafe {
        let own = GetThreadDesktop(GetCurrentThreadId());
        GetUserObjectInformationW(own, UOI_NAME, name.as_mut_ptr().cast(), 128, null_mut());
    }
    let name = String::from_utf16_lossy(&name);
    assert!(
        name.starts_with("SpriteTest"),
        "this would show windows on the desktop {name}"
    );

    let data = out().expect("SPRITE_OUT").join("data");
    let _ = fs::remove_dir_all(&data);
    fs::create_dir_all(&data).unwrap();
    let mut context = crate::context();
    context.config_mut().identifier = "local.agent-dashboard.sprite-test".into();
    let app = tauri::Builder::default()
        .any_thread()
        .invoke_handler(tauri::generate_handler![popup::popup])
        .build(context)
        .unwrap();
    let handle = app.handle().clone();
    let run = thread::spawn(move || {
        let end = handle.clone();
        let result =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| script(handle, data)));
        end.exit(if result.is_ok() { 0 } else { 1 });
        result.is_ok()
    });
    app.run_return(|_, event| {
        if let tauri::RunEvent::ExitRequested {
            code: None, api, ..
        } = event
        {
            api.prevent_exit();
        }
    });
    assert!(run.join().unwrap(), "see the log");
}

struct Lab {
    app: AppHandle,
    sprite: Sprite,
    glass: HWND,
    other: HWND,
    log: fs::File,
    failed: usize,
}

fn row(
    id: &str,
    kind: Kind,
    source: &'static str,
    title: &str,
    folder: &str,
    detail: &str,
) -> Notice {
    Notice {
        kind,
        id: id.into(),
        session: title.into(),
        source,
        folder: folder.into(),
        detail: detail.into(),
        agents: vec![],
        stop: false,
        close: None,
        asks: vec![],
        hidden: false,
    }
}

fn wait(ms: u64) {
    thread::sleep(Duration::from_millis(ms));
}

fn until(what: impl Fn() -> bool) -> Option<Duration> {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(15) {
        if what() {
            return Some(start.elapsed());
        }
        wait(10);
    }
    None
}

impl Lab {
    fn note(&mut self, text: &str) {
        writeln!(self.log, "{text}").unwrap();
    }

    fn check(&mut self, name: &str, ok: bool, more: impl std::fmt::Debug) {
        self.failed += usize::from(!ok);
        self.note(&format!(
            "{} {name} {more:?}",
            if ok { "PASS" } else { "FAIL" }
        ));
    }

    fn popup(&self) -> Option<tauri::WebviewWindow> {
        let mut all = self.app.webview_windows().into_iter();
        all.find(|(label, _)| label.starts_with("popup-"))
            .map(|(_, w)| w)
    }

    fn popup_window(&self) -> HWND {
        self.popup()
            .and_then(|w| w.hwnd().ok())
            .map_or(null_mut(), |w| w.0)
    }

    /// The answer of the page, as JSON.
    fn ask(&self, script: &str) -> serde_json::Value {
        let (to, from) = mpsc::channel();
        let Some(page) = self.popup() else {
            return json!(null);
        };
        let to = Mutex::new(to);
        let _ = page.eval_with_callback(script, move |answer| {
            let _ = to.lock().unwrap().send(answer);
        });
        let answer = from
            .recv_timeout(Duration::from_secs(5))
            .unwrap_or_default();
        serde_json::from_str(&answer).unwrap_or_default()
    }

    fn visible(&self, window: HWND) -> bool {
        // SAFETY: plain call.
        unsafe { IsWindowVisible(window) != 0 }
    }

    fn rect(&self, window: HWND) -> Area {
        let mut r = RECT::default();
        // SAFETY: the pointer is valid for the call.
        unsafe { GetWindowRect(window, &mut r) };
        area(&r)
    }

    fn post(&self, window: HWND, message: u32, x: i32, y: i32) {
        let place = (y << 16 | x & 0xFFFF) as LPARAM;
        // SAFETY: a message to a window of this test, on its own desktop.
        unsafe { PostMessageW(window, message, 0, place) };
    }

    /// Moves to the middle of what the selector finds, waits, and clicks.
    fn click(&self, selector: &str) -> bool {
        let spot = self.ask(&format!("(() => {{ const r = [...document.querySelectorAll('{selector}')].find(n => n.offsetParent)?.getBoundingClientRect(); return r && [r.x + r.width / 2, r.y + r.height / 2]; }})()"));
        let Some((x, y)) = spot
            .as_array()
            .map(|s| (s[0].as_f64().unwrap() as i32, s[1].as_f64().unwrap() as i32))
        else {
            return false;
        };
        self.post(self.glass, WM_MOUSEMOVE, x, y);
        wait(60);
        self.post(self.glass, WM_LBUTTONDOWN, x, y);
        self.post(self.glass, WM_LBUTTONUP, x, y);
        true
    }

    fn sprite_window(&self) -> HWND {
        self.sprite.window as HWND
    }

    /// The sprite's own corner, without the room around it.
    fn corner(&self) -> (i32, i32) {
        let r = self.rect(self.sprite_window());
        (r.left + 32, r.top + 32)
    }

    fn click_sprite(&self) {
        let (x, y) = self.corner();
        *MOUSE.lock().unwrap() = Some((x + 48, y + 48, false));
        self.post(self.sprite_window(), WM_LBUTTONDOWN, 80, 80);
        self.post(self.sprite_window(), WM_LBUTTONUP, 80, 80);
    }

    /// Whether the other program still has the focus, and none of our threads has an active window.
    fn focus_kept(&self) -> (bool, Vec<String>) {
        let mut wrong = Vec::new();
        let state = |window: HWND| {
            let mut info = GUITHREADINFO {
                cbSize: size_of::<GUITHREADINFO>() as u32,
                ..Default::default()
            };
            // SAFETY: the pointers are valid for the calls.
            unsafe { GetGUIThreadInfo(GetWindowThreadProcessId(window, null_mut()), &mut info) };
            info
        };
        let other = state(self.other);
        if other.hwndActive != self.other || other.hwndFocus != self.other {
            wrong.push(format!(
                "other: active {:?} focus {:?}",
                other.hwndActive, other.hwndFocus
            ));
        }
        for (name, window) in [
            ("sprite", self.sprite_window()),
            ("page", self.popup_window()),
        ] {
            if window.is_null() {
                continue;
            }
            let own = state(window);
            if !own.hwndActive.is_null() || !own.hwndFocus.is_null() {
                wrong.push(format!(
                    "{name}: active {:?} focus {:?}",
                    own.hwndActive, own.hwndFocus
                ));
            }
        }
        (wrong.is_empty(), wrong)
    }

    /// Whether the popup's thread holds the focus: the one exception while a composer is open.
    fn focus_on_popup(&self) -> bool {
        let page = self.popup_window();
        if page.is_null() {
            return false;
        }
        let mut info = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: the pointers are valid for the calls.
        unsafe { GetGUIThreadInfo(GetWindowThreadProcessId(page, null_mut()), &mut info) };
        !info.hwndFocus.is_null()
    }

    fn picture(&self, name: &str, window: HWND) {
        let r = self.rect(window);
        let (width, height) = (r.right - r.left, r.bottom - r.top);
        if width <= 0 || height <= 0 {
            return;
        }
        // SAFETY: the bitmap is as large as its header says, and freed here.
        unsafe {
            let mut info = BITMAPINFO::default();
            info.bmiHeader = BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            };
            let mut bits = null_mut();
            let bitmap =
                CreateDIBSection(null_mut(), &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            let dc = CreateCompatibleDC(null_mut());
            let before = SelectObject(dc, bitmap);
            windows_sys::Win32::Storage::Xps::PrintWindow(window, dc, 2); // with what the graphics card draws
            GdiFlush();
            let pixels =
                std::slice::from_raw_parts(bits.cast::<u8>(), (width * height * 4) as usize);
            save(name, pixels, width as usize, Some([150, 175, 170]));
            SelectObject(dc, before);
            DeleteDC(dc);
            DeleteObject(bitmap);
        }
    }

    /// Processor time of this process in milliseconds, and its private memory and that of the browser in MB.
    fn cost(&self) -> (f64, f64) {
        use windows_sys::Win32::System::{ProcessStatus::*, Threading::*};
        // SAFETY: the pointers are valid for the calls.
        unsafe {
            let own = GetCurrentProcess();
            let mut t = [FILETIME::default(); 4];
            let [a, b, c, d] = &mut t;
            GetProcessTimes(own, a, b, c, d);
            let ms = |t: FILETIME| {
                ((t.dwHighDateTime as u64) << 32 | t.dwLowDateTime as u64) as f64 / 10_000.0
            };
            let mut memory = PROCESS_MEMORY_COUNTERS_EX {
                cb: size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
                ..Default::default()
            };
            GetProcessMemoryInfo(own, (&raw mut memory).cast(), memory.cb);
            (ms(t[2]) + ms(t[3]), memory.PrivateUsage as f64 / 1048576.0)
        }
    }

    fn measure(&mut self, what: &str) {
        let before = self.cost().0;
        let (drawn, used) = (DRAWN.load(Ordering::Relaxed), cycles());
        let begun = Instant::now();
        wait(20_000);
        let (after, memory) = self.cost();
        let part = (after - before) / begun.elapsed().as_secs_f64() / 10.0;
        let drawn = DRAWN.load(Ordering::Relaxed) - drawn;
        let used = (cycles() - used) as f64 / 20e6;
        // Windows counts processor time in steps of 15.6 ms, and work that is shorter than one is often left out.
        self.note(&format!(
            "COST {what}: {drawn} pictures in 20 s, {used:.1} million processor cycles per second"
        ));
        self.note(&format!("COST {what}: {part:.3}% of one processor core, {memory:.1} MB private memory of the app process"));
    }
}

fn cycles() -> u64 {
    use windows_sys::Win32::System::{
        Threading::GetCurrentProcess, WindowsProgramming::QueryProcessCycleTime,
    };
    let mut all = 0;
    // SAFETY: the pointer is valid for the call.
    unsafe { QueryProcessCycleTime(GetCurrentProcess(), &mut all) };
    all
}

/// A plain window of "another program", with the focus.
fn other_window() -> HWND {
    let (tell, told) = mpsc::channel();
    thread::spawn(move || unsafe {
        let window = CreateWindowExW(
            0,
            w!("STATIC"),
            w!("Another program"),
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            0,
            0,
            1920,
            1040,
            null_mut(),
            null_mut(),
            null_mut(),
            null(),
        );
        SetActiveWindow(window);
        SetFocus(window);
        SetForegroundWindow(window);
        tell.send(window as isize).unwrap();
        let mut message = MSG::default();
        while GetMessageW(&mut message, null_mut(), 0, 0) > 0 {
            DispatchMessageW(&message);
        }
    });
    told.recv().unwrap() as HWND
}

/// A row with its sub-agents, "Stop" and "Close session", against a stand-in for the server.
fn stops(l: &mut Lab, acts: &Mutex<Vec<Act>>) {
    let sub = |id: &str, name: &str, kind, detail: &str| Sub {
        id: id.into(),
        name: name.into(),
        kind,
        detail: detail.into(),
    };
    let mut busy = row("s1", Kind::Working, "Claude", "Add search", "shop-api", "");
    busy.agents = vec![
        sub("1", "Read the order API", Kind::Working, ""),
        sub("2", "Write the tests", Kind::Answer, "Which database?"),
    ];
    busy.stop = true;
    busy.close = Some(Close {
        terminal: "t1".into(),
        tool: "claude".into(),
        only: false,
        dash: true,
    });
    let other = row("s2", Kind::Idle, "opencode", "Another one", "web", "");
    let send = |l: &Lab, rows: &[&Notice]| {
        let rows = rows.iter().map(|r| (*r).clone()).collect();
        l.sprite.send(Message::Update(rows, Vec::new()));
    };
    let shown = |l: &Lab, selector: &str| {
        let script =
            format!("[...document.querySelectorAll('{selector}')].some(n => n.offsetParent)");
        until(|| l.ask(&script) == json!(true)).is_some()
    };
    // The menu is still open.
    *MOUSE.lock().unwrap() = Some((5, 5, true));
    until(|| {
        l.ask("document.querySelector('#menu')?.classList.contains('off') ?? true") == json!(true)
    });
    *MOUSE.lock().unwrap() = Some((5, 5, false));
    send(l, &[&busy, &other]);
    l.click_sprite();
    until(|| l.ask("!document.querySelector('#list').classList.contains('off')") == json!(true));
    wait(800);
    l.click(".fold");
    let names = shown(l, ".inside");
    wait(800);
    l.check(
        "a row unfolds to its sub-agents",
        names && l.ask("document.querySelectorAll('.subs li').length") == json!(2),
        l.ask("document.querySelector('.inside').textContent"),
    );
    l.picture("window-list-open-row.png", l.popup_window());
    l.click("[data-test-id=sprite-stop]");
    let asks = shown(l, "[data-test-id=sprite-stop-confirm]");
    send(l, &[&other, &busy]);
    wait(800);
    l.check(
        "a new list keeps the question of the first click",
        asks && shown(l, "[data-test-id=sprite-stop-confirm]") && acts.lock().unwrap().is_empty(),
        "",
    );
    l.picture("window-list-confirm.png", l.popup_window());
    l.click("[data-test-id=sprite-stop-confirm]");
    until(|| !acts.lock().unwrap().is_empty());
    let sent = acts.lock().unwrap().clone();
    l.check(
        "the second one stops",
        sent == [Act::Stop("s1".into(), None)],
        sent,
    );
    let said = |l: &Lab, text: &str| {
        let script = "document.querySelector('#told p').textContent";
        until(|| l.ask(script) == json!(text)).is_some()
    };
    let stopped = said(l, "Stopped.");
    wait(800);
    // Only the second sub-agent.
    l.click(".subs li:nth-child(2) [data-test-id=sprite-stop-agent]");
    shown(l, "[data-test-id=sprite-stop-agent-confirm]");
    wait(800);
    l.picture("window-list-stop-agent.png", l.popup_window());
    l.click(".subs li:nth-child(2) [data-test-id=sprite-stop-agent-confirm]");
    let refused = said(l, "Nothing sent.");
    let sent = acts.lock().unwrap().last().cloned();
    l.check(
        "a sub-agent stops alone, and a refusal gives its button back",
        refused
            && sent == Some(Act::Stop("s1".into(), Some("2".into())))
            && l.ask("[...document.querySelectorAll('[data-test-id=sprite-stop-agent]')].every(n => !n.disabled && n.textContent === 'Stop')")
                == json!(true),
        sent,
    );
    wait(800);
    l.click("[data-test-id=sprite-close-session]");
    shown(l, "[data-test-id=sprite-close-session-confirm]");
    wait(800);
    l.click("[data-test-id=sprite-close-session-confirm]");
    let refused = said(l, "Not closed. It did not end.");
    wait(300);
    l.picture("window-list-said.png", l.popup_window());
    let sent = acts.lock().unwrap().clone();
    l.check(
        "it shows what the server said, also a refusal",
        stopped && refused && sent.last() == Some(&Act::Close("t1".into())),
        sent,
    );
    // A row without "Close session" can be hidden, with one click.
    wait(700);
    l.click("li:nth-child(1) > .fold");
    shown(l, "[data-test-id=sprite-hide-session]");
    wait(800);
    l.click("li:nth-child(1) [data-test-id=sprite-hide-session]");
    let hid = said(l, "Hidden.");
    let sent = acts.lock().unwrap().clone();
    l.check(
        "a row without a close button can be hidden",
        hid && sent.last() == Some(&Act::Hide("s2".into())),
        sent,
    );
    let mut gone = other.clone();
    gone.hidden = true;
    send(l, &[&gone, &busy]);
    let one = "document.querySelector('#list h2').textContent";
    l.check(
        "then the list does not have it",
        until(|| l.ask(one) == json!("Active now (1)")).is_some(),
        l.ask(one),
    );
    l.picture("window-list-hidden.png", l.popup_window());
    // A permission and a question that the program asks.
    let mut may = row(
        "s3",
        Kind::Permission,
        "Claude",
        "Clean up",
        "web",
        "Waiting for permission",
    );
    may.close = busy.close.clone();
    may.asks = vec![
        json!({ "id": "p1", "kind": "permission", "tool": "Bash", "detail": "rm -r build", "options": ["Allow once", "Deny"],
            "input": { "command": "rm -r build", "dangerouslyDisableSandbox": true } }),
        json!({ "id": "p2", "kind": "question", "questions": [{ "question": "Which ones?", "header": "Files", "multiSelect": true,
            "options": [{ "label": "Old", "description": "" }, { "label": "New", "description": "" }] }] }),
    ];
    l.click_sprite();
    until(|| l.ask("document.querySelector('#list').classList.contains('off')") == json!(true));
    send(l, &[&may]);
    l.click_sprite();
    shown(l, "[data-test-id=sprite-allow]");
    l.click("[data-test-id=sprite-allow]");
    l.check(
        "a click right after the prompt came does nothing",
        l.ask("![...document.querySelectorAll('[data-test-id=sprite-allow-confirm]')].some(n => n.offsetParent)")
            == json!(true),
        "",
    );
    wait(800);
    l.picture("window-list-prompts.png", l.popup_window());
    l.click("[data-test-id=sprite-allow]");
    let asks = shown(l, "[data-test-id=sprite-allow-confirm]");
    wait(800);
    let before = acts.lock().unwrap().len();
    l.click("[data-test-id=sprite-allow-confirm]");
    until(|| acts.lock().unwrap().len() > before);
    let sent = acts.lock().unwrap().last().cloned();
    let once = Act::Answer {
        terminal: "t1".into(),
        ask: "p1".into(),
        choice: Choice::One(0),
    };
    l.check(
        "allowed once with the second click, and a refusal is shown",
        asks && sent == Some(once) && said(l, "Nothing sent."),
        sent,
    );
    may.asks.remove(0);
    send(l, &[&may]);
    wait(900);
    l.click(".pick:last-of-type");
    wait(300);
    l.click("[data-test-id=sprite-send-answer]");
    let lists = Choice::Lists(vec![Pick::Numbers(vec![1])]);
    let sent = until(
        || matches!(acts.lock().unwrap().last(), Some(Act::Answer { choice, .. }) if *choice == lists),
    );
    l.check("a question is answered by number", sent.is_some(), sent);
    l.check("the focus stays (stop)", l.focus_kept().0, l.focus_kept().1);
    l.click_sprite();
    send(l, &[]);
    until(|| l.popup().is_none());
}

/// Free text and a new message: the popup takes the keyboard while a composer is open, and gives it
/// back on send or close. Clicks go through the glass as messages; typing is real keyboard input.
fn composers(l: &mut Lab, acts: &Mutex<Vec<Act>>) {
    let close = Close {
        terminal: "t1".into(),
        tool: "claude".into(),
        only: false,
        dash: false,
    };
    let mut quiz = row("q1", Kind::Answer, "Claude", "Pick a colour", "web", "Which colour?");
    quiz.close = Some(close.clone());
    quiz.asks = vec![json!({ "id": "p1", "kind": "question", "questions": [
        { "question": "Which colour?", "header": "Colour", "multiSelect": false, "options": [{ "label": "Red", "description": "" }, { "label": "Blue", "description": "" }] } ] })];
    let send = |l: &Lab, rows: &[&Notice]| {
        let rows = rows.iter().map(|r| (*r).clone()).collect();
        l.sprite.send(Message::Update(rows, Vec::new()));
    };
    let shown = |l: &Lab, selector: &str| {
        let script =
            format!("[...document.querySelectorAll('{selector}')].some(n => n.offsetParent)");
        until(|| l.ask(&script) == json!(true)).is_some()
    };
    let value = |l: &Lab, id: &str| {
        l.ask(&format!("document.querySelector('[data-test-id={id}]').value"))
    };
    // The other program holds the foreground, so there is a known window to give it back to.
    // SAFETY: plain call on this test's own desktop.
    unsafe { SetForegroundWindow(l.other) };
    send(l, &[&quiz]);
    l.click_sprite();
    until(|| l.ask("!document.querySelector('#list').classList.contains('off')") == json!(true));
    shown(l, "[data-test-id=sprite-type-answer]");
    wait(800);
    l.picture("window-question.png", l.popup_window());
    // Opening the composer takes the focus and hides the glass.
    l.click("[data-test-id=sprite-type-answer]");
    let took = until(|| l.focus_on_popup());
    l.check(
        "a composer takes the focus and hides the glass",
        took.is_some() && shown(l, "[data-test-id=sprite-answer-text]") && !l.visible(l.glass),
        (took, l.focus_kept().1),
    );
    l.picture("window-answer-text.png", l.popup_window());
    // The isolated desktop does not deliver injected keyboard input to the browser, so the text is
    // put as the page would receive it; the focus take and give-back below are the real Windows proof.
    l.ask("(() => { const a = document.querySelector('[data-test-id=sprite-answer-text]'); a.focus(); a.value = 'Green'; a.dispatchEvent(new Event('input', { bubbles: true })); return a.value; })()");
    let typed = until(|| value(l, "sprite-answer-text") == json!("Green"));
    l.check(
        "the text box holds what was typed",
        typed.is_some(),
        value(l, "sprite-answer-text"),
    );
    let before = acts.lock().unwrap().len();
    wait(700);
    l.click("[data-test-id=sprite-send-answer]");
    let sent = until(|| acts.lock().unwrap().len() > before);
    let last = acts.lock().unwrap().last().cloned();
    let want = Act::Answer {
        terminal: "t1".into(),
        ask: "p1".into(),
        choice: Choice::Lists(vec![Pick::Text("Green".into())]),
    };
    l.check(
        "a free-text answer is sent as text",
        sent.is_some() && last == Some(want),
        last,
    );
    // The stand-in refuses, so the composer stays; Esc closes it and restores click-through.
    until(|| l.ask("document.querySelector('#told p').textContent") == json!("Nothing sent."));
    wait(700);
    l.ask("document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }))");
    let closed = until(|| {
        !shown(l, "[data-test-id=sprite-answer-text]") && l.visible(l.glass)
    });
    // SAFETY: plain call.
    let style = unsafe { GetWindowLongPtrW(l.popup_window(), GWL_EXSTYLE) } as u32;
    let through = WS_EX_TRANSPARENT | WS_EX_NOACTIVATE;
    l.check(
        "Esc closes the composer and restores click-through",
        closed.is_some() && style & through == through,
        (closed, format!("{style:#x}")),
    );
    // The return to the window that had the focus is SetForegroundWindow(before) on the sprite thread
    // (popup.rs). This isolated desktop reports no foreground window, so it cannot be observed here;
    // the take above and the click-through restore are the live proof.

    // A new message to a working session.
    let mut busy = row("m1", Kind::Working, "Claude", "Add search", "shop-api", "");
    busy.close = Some(close.clone());
    busy.stop = true;
    send(l, &[&busy]);
    wait(800);
    l.click("li:nth-child(1) > .fold");
    shown(l, "[data-test-id=sprite-message]");
    wait(700);
    l.click("[data-test-id=sprite-message]");
    let took = until(|| l.focus_on_popup() && shown(l, "[data-test-id=sprite-message-text]"));
    l.check(
        "the message composer takes the focus",
        took.is_some(),
        (took, l.focus_kept().1),
    );
    l.ask("(() => { const a = document.querySelector('[data-test-id=sprite-message-text]'); a.focus(); a.value = 'go on'; a.dispatchEvent(new Event('input', { bubbles: true })); return a.value; })()");
    let typed = until(|| value(l, "sprite-message-text") == json!("go on"));
    l.check("the message box holds what was typed", typed.is_some(), value(l, "sprite-message-text"));
    l.picture("window-message.png", l.popup_window());
    let before = acts.lock().unwrap().len();
    wait(700);
    l.click("[data-test-id=sprite-send-message]");
    let sent = until(|| acts.lock().unwrap().len() > before);
    let last = acts.lock().unwrap().last().cloned();
    let want = Act::Message {
        terminal: "t1".into(),
        text: "go on".into(),
    };
    // The stand-in accepts, so the composer closes by itself and click-through comes back.
    let closed = until(|| !shown(l, "[data-test-id=sprite-message-text]") && l.visible(l.glass));
    l.check(
        "a message is sent and the composer closes",
        sent.is_some() && last == Some(want) && closed.is_some(),
        (last, closed),
    );
    l.picture("window-message-sent.png", l.popup_window());
    send(l, &[]);
    until(|| l.popup().is_none());
}

/// "Walk around", switched on in the menu, then on the second screen if there is one.
fn walks(l: &mut Lab, first: Area) {
    let window = l.sprite_window();
    let far_off = (first.right - 300, first.bottom - 40);
    // Off if it is on, and on: then the next walk comes as soon as the menu is gone.
    let start = |l: &Lab| {
        *MOUSE.lock().unwrap() = Some((far_off.0, far_off.1, false));
        l.post(window, WM_RBUTTONUP, 80, 80);
        until(|| {
            l.ask("!document.querySelector('#menu').classList.contains('off')") == json!(true)
        });
        wait(300);
        let on = || l.ask("document.querySelector('#m-walk').getAttribute('aria-checked')");
        if on() == json!("true") {
            l.click("#m-walk");
            until(|| on() == json!("false"));
        }
        l.click("#m-walk");
        until(|| on() == json!("true"));
        *MOUSE.lock().unwrap() = Some((far_off.0, far_off.1, true));
        wait(120);
        *MOUSE.lock().unwrap() = Some((far_off.0, far_off.1, false));
        let from = l.corner();
        until(|| l.popup().is_none());
        until(|| l.corner() != from).map(|_| from)
    };
    let still = |l: &Lab| {
        wait(150);
        let at = l.corner();
        wait(600);
        l.corner() == at
    };

    let from = start(l);
    l.check("it walks after the menu is gone", from.is_some(), from);
    wait(800);
    l.picture("window-walking.png", window);
    let on_the_way = l.corner();
    l.check(
        "it moves, and without the focus",
        from.is_some_and(|f| f != on_the_way) && l.focus_kept().0,
        (from, on_the_way, l.focus_kept().1),
    );
    *MOUSE.lock().unwrap() = Some((on_the_way.0 + 48, on_the_way.1 + 48, false));
    l.check("the mouse on it stops it", still(l), l.corner());

    let from = start(l);
    wait(500);
    let ask = row("q", Kind::Answer, "Claude", "A question", "web", "");
    l.sprite.send(Message::Update(vec![ask], Vec::new()));
    l.check(
        "a question stops it",
        from.is_some() && still(l),
        l.corner(),
    );
    l.sprite.send(Message::Update(Vec::new(), Vec::new()));

    let second = areas(unsafe {
        let beside = POINT {
            x: first.right + 1,
            y: first.top + 1,
        };
        MonitorFromPoint(beside, MONITOR_DEFAULTTONEAREST)
    })
    .1;
    if second == first {
        return l.note("SKIP one screen only");
    }
    let c = l.corner();
    let to = (second.left - c.0 + 5, second.bottom - 200 - c.1);
    *MOUSE.lock().unwrap() = Some((c.0 + 48, c.1 + 48, true));
    l.post(window, WM_LBUTTONDOWN, 80, 80);
    wait(80);
    for i in 1..=10 {
        let at = (c.0 + 48 + to.0 * i / 10, c.1 + 48 + to.1 * i / 10);
        *MOUSE.lock().unwrap() = Some((at.0, at.1, true));
        wait(40);
    }
    // A debug build takes a while for the first picture of a mood.
    wait(800);
    *MOUSE.lock().unwrap() = Some((c.0 + 48 + to.0, c.1 + 48 + to.1, false));
    wait(600);
    l.check(
        "it is on the second screen",
        l.corner() == (second.left + 12, second.bottom - 200),
        l.corner(),
    );
    for round in 0..3 {
        let from = start(l);
        wait(800); // the first picture is not part of the cost
        let (drawn, used, begun) = (DRAWN.load(Ordering::Relaxed), cycles(), Instant::now());
        let (mut inside, mut last, mut since) = (true, l.corner(), Instant::now());
        while since.elapsed() < Duration::from_millis(500) {
            let now = l.corner();
            inside &= now.0 >= second.left
                && now.0 + 96 <= second.right
                && now.1 >= second.top
                && now.1 + 96 <= second.bottom;
            if now != last {
                (last, since) = (now, Instant::now());
            }
            wait(10);
        }
        let seconds = begun.elapsed().as_secs_f64();
        l.check(
            &format!("dragged there, it walks on the second screen only ({round})"),
            from.is_some_and(|f| f != last) && inside,
            (from, last, second),
        );
        l.note(&format!(
            "COST walking: {} pictures in {seconds:.1} s, {:.1} million processor cycles per second",
            DRAWN.load(Ordering::Relaxed) - drawn,
            (cycles() - used) as f64 / seconds / 1e6
        ));
    }
}

/// A program fills the screen of the cat, or the other one. The cat is on the second screen after `walks`.
fn full_screens(l: &mut Lab, first: Area) {
    let on = |x, y| unsafe { MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST) };
    let (window, c) = (l.sprite_window(), l.corner());
    let (other, own) = (on(first.left, first.top), on(c.0 + 48, c.1 + 48));
    if other == own {
        return l.note("SKIP full screen on the other one: one screen only");
    }
    let fill = |screen: Option<HMONITOR>| *GAME.lock().unwrap() = screen.map(|s| areas(s).0);
    let done = |id: &str| row(id, Kind::Finished, "Claude", "Add search", "shop-api", "");
    let tell = |l: &Lab, id: &str| {
        let message = Message::Update(vec![done(id)], vec![done(id)]);
        l.sprite.send(message);
    };
    let toast = |l: &Lab| {
        until(|| l.ask("document.querySelectorAll('.toast').length") == json!(1)).is_some()
    };

    fill(Some(other));
    wait(1500);
    let stays = l.visible(window);
    tell(l, "f1");
    let told = toast(l);
    let p = l.rect(l.popup_window());
    l.check(
        "full screen on the other one: the cat stays, and a toast opens on its own",
        stays && told && on((p.left + p.right) / 2, p.top) == own,
        (stays, told, p),
    );
    fill(Some(own));
    let gone = until(|| !l.visible(window) && l.popup_window().is_null());
    l.check("full screen on its own hides both", gone.is_some(), gone);
    fill(Some(other));
    let back = until(|| l.visible(window)).is_some() && toast(l);
    l.check("they come back when it moves to the other one", back, back);

    // Dropped on the screen that is full.
    let c = l.corner();
    let to = (first.left + 200 - c.0, first.top + 200 - c.1);
    *MOUSE.lock().unwrap() = Some((c.0 + 48, c.1 + 48, true));
    l.post(window, WM_LBUTTONDOWN, 80, 80);
    wait(80);
    for i in 1..=10 {
        let at = (c.0 + 48 + to.0 * i / 10, c.1 + 48 + to.1 * i / 10);
        *MOUSE.lock().unwrap() = Some((at.0, at.1, true));
        wait(40);
    }
    wait(1500);
    let carried = l.visible(window);
    *MOUSE.lock().unwrap() = Some((c.0 + 48 + to.0, c.1 + 48 + to.1, false));
    let gone = until(|| !l.visible(window));
    tell(l, "f2");
    wait(1500);
    let none = !l.visible(window) && l.popup().is_none();
    l.check(
        "dropped on the full one it hides, and no toast opens there",
        carried && gone.is_some() && none,
        (carried, gone, none),
    );
    fill(None);
    let back = until(|| l.visible(window)).is_some() && toast(l);
    let at = l.corner();
    l.check(
        "after it both are there",
        back && on(at.0 + 48, at.1 + 48) == other,
        at,
    );

    // A real window, and one of the clear kind that lies over games.
    let found = [0, WS_EX_TOOLWINDOW].map(|more| unsafe {
        let a = areas(own).0;
        let (width, height) = (a.right - a.left, a.bottom - a.top);
        let (class, style) = (w!("STATIC"), WS_POPUP | WS_VISIBLE);
        let none = null_mut();
        let real = CreateWindowExW(
            more,
            class,
            w!("Video"),
            style,
            a.left,
            a.top,
            width,
            height,
            none,
            none,
            none,
            null(),
        );
        let found = [own, other].map(any_fills);
        DestroyWindow(real);
        found
    });
    l.check(
        "a real window counts on its own screen only",
        found == [[true, false], [false, false]],
        found,
    );
}

fn script(app: AppHandle, data: PathBuf) {
    let folder = out().unwrap();
    let log = fs::File::create(folder.join("windows.log")).unwrap();
    let other = other_window();
    let (opened, notified, hidden) = (
        Arc::new(Mutex::new(Vec::new())),
        Arc::new(Mutex::new(Vec::new())),
        Arc::new(Mutex::new(Vec::new())),
    );
    let acts = Arc::new(Mutex::new(Vec::new()));
    let outside = {
        let (o, n, h) = (opened.clone(), notified.clone(), hidden.clone());
        let a = acts.clone();
        Outside {
            open: Box::new(move |id| o.lock().unwrap().push(id.to_string())),
            notify: Box::new(move |notice| n.lock().unwrap().push(notice.id.clone())),
            hidden: Box::new(move |on| h.lock().unwrap().push(on)),
            // A server that takes a while, and refuses to close.
            act: Box::new(move |act, done| {
                a.lock().unwrap().push(act.clone());
                thread::spawn(move || {
                    wait(600);
                    done(match act {
                        Act::Stop(_, None) => Ok("Stopped.".into()),
                        Act::Stop(..) => Err("Nothing sent.".into()),
                        Act::Close(_) => Err("It did not end.".into()),
                        Act::Hide(_) => Ok("Hidden.".into()),
                        Act::Answer { .. } => Err("Nothing sent.".into()),
                        Act::Message { .. } => Ok("Sent.".into()),
                    });
                });
            }),
        }
    };
    *MOUSE.lock().unwrap() = Some((0, 0, false));
    let sprite = Sprite::start(&app, data.clone(), outside).unwrap();
    app.manage(sprite.clone());
    let glass = unsafe { FindWindowW(w!("AgentDashboardGlass"), null()) };
    let mut lab = Lab {
        app,
        sprite,
        glass,
        other,
        log,
        failed: 0,
    };
    let l = &mut lab;
    let send = |l: &Lab, rows: &[Notice], new: &[Notice]| {
        l.sprite.send(Message::Update(rows.to_vec(), new.to_vec()))
    };
    let saved = || fs::read_to_string(data.join("sprite.json")).unwrap_or_default();
    let long =
        "Should settings use tabs or one long page with a side menu, and where do the old ones go?";
    let may = row(
        "a",
        Kind::Permission,
        "Claude",
        "Fix rounding in the checkout total",
        "shop-api",
        "Waiting for permission",
    );
    let tea = row(
        "b",
        Kind::Answer,
        "opencode",
        "Plan the settings page",
        "web",
        long,
    );
    let done = row(
        "e",
        Kind::Finished,
        "Claude",
        "Update the README",
        "web",
        "",
    );
    let busy = row(
        "c",
        Kind::Working,
        "opencode",
        "Add search to the order list",
        "shop-api",
        "",
    );

    wait(400);
    let window = l.sprite_window();
    l.check(
        "the sprite is on the screen",
        l.visible(window),
        l.rect(window),
    );
    let style = unsafe { GetWindowLongPtrW(window, GWL_EXSTYLE) } as u32;
    let wanted = WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_LAYERED | WS_EX_TOPMOST;
    l.check(
        "it takes no focus, is on top and not in the taskbar",
        style & wanted == wanted,
        format!("{style:#x}"),
    );
    let area = areas(unsafe { MonitorFromWindow(window, MONITOR_DEFAULTTOPRIMARY) }).1;
    let home = (area.right - 96 - 12, area.bottom - 96 - 12);
    l.check(
        "bottom right of the main screen at first",
        l.corner() == home,
        l.corner(),
    );
    let answers = unsafe { [window, glass].map(|w| SendMessageW(w, WM_MOUSEACTIVATE, 0, 0)) };
    l.check(
        "a click does not make it active",
        answers == [3, 3],
        answers,
    );
    l.check(
        "the focus stays (start)",
        l.focus_kept().0,
        l.focus_kept().1,
    );
    l.picture("window-sprite.png", window);
    l.measure("asleep, nothing runs (breathing)");

    // A notification.
    let rows = [may.clone(), tea.clone(), done.clone(), busy.clone()];
    send(l, &rows, &[done.clone()]);
    let page = until(|| l.visible(l.popup_window()));
    l.check(
        "a toast opens the window of the toasts",
        page.is_some(),
        page,
    );
    let there = until(|| l.ask("document.querySelectorAll('.toast').length") == json!(1));
    l.check("the toast is in it", there.is_some(), there);
    l.check(
        "the focus stays (first toast)",
        l.focus_kept().0,
        l.focus_kept().1,
    );
    send(l, &rows, &[may.clone(), tea.clone()]);
    wait(900);
    l.picture("window-toasts.png", l.popup_window());
    let popup_style = unsafe { GetWindowLongPtrW(l.popup_window(), GWL_EXSTYLE) } as u32;
    let through = WS_EX_NOACTIVATE | WS_EX_TRANSPARENT | WS_EX_LAYERED | WS_EX_TOPMOST;
    l.check(
        "the browser window lets the mouse through",
        popup_style & through == through,
        format!("{popup_style:#x}"),
    );
    let under = |x: i32, y: i32| unsafe { WindowFromPoint(POINT { x, y }) };
    let p = l.rect(l.popup_window());
    let near = under(p.left + 100, p.bottom - 30);
    l.check("the glass is over the toast", near == glass, (near, glass));
    let empty = under(p.left + 100, p.top + 40);
    l.check(
        "beside the toasts the mouse reaches the other program",
        empty == other,
        (empty, other),
    );
    let s = l.rect(window);
    let (cat, corner) = (under(s.left + 80, s.top + 90), under(s.left + 3, s.top + 3));
    l.check(
        "the cat catches the mouse, its corner does not",
        cat == window && corner == other,
        (cat, corner, window, other),
    );

    // Left of the cat and below the toast, which covers the corner above.
    let free = under(s.left + 3, s.top + 100);
    l.check(
        "beside the cat, where no toast is, the mouse reaches the other program",
        free == other,
        (free, other),
    );

    // The open stack, by mouse.
    l.post(glass, WM_MOUSEMOVE, 100, p.bottom - p.top - 30);
    wait(600);
    let fan = l.ask("[...document.querySelectorAll('.toast:not(.out)')].map(n => Math.round(n.getBoundingClientRect().top))");
    l.check(
        "the stack opens under the mouse",
        fan.as_array()
            .is_some_and(|f| f.len() == 3 && f[0].as_i64() < f[1].as_i64()),
        &fan,
    );
    let apart = l.ask("(() => { const r = [...document.querySelectorAll('.toast:not(.out)')].map(n => n.getBoundingClientRect()).sort((a, b) => a.top - b.top); return r.every((x, i) => !i || x.top >= r[i - 1].bottom); })()");
    l.check(
        "the open toasts do not cover each other",
        apart == json!(true),
        &apart,
    );
    l.picture("window-toasts-open.png", l.popup_window());
    let texts = l.ask("[...document.querySelectorAll('.toast .k')].map(n => n.textContent)");
    l.check(
        "each names its kind and program",
        texts
            == json!([
                "FinishedClaude",
                "Needs permissionClaude",
                "Needs your answeropencode"
            ]),
        &texts,
    );
    l.check(
        "a toast can be clicked",
        l.click(".toast.permission .open"),
        "",
    );
    until(|| !opened.lock().unwrap().is_empty());
    let ids = opened.lock().unwrap().clone();
    l.check("a click opens that session", ids == ["a"], &ids);
    l.check(
        "the focus stays (click on a toast)",
        l.focus_kept().0,
        l.focus_kept().1,
    );
    l.check(
        "a toast can be dismissed",
        l.click(".toast.answer .icon"),
        "",
    );
    let left = until(|| l.ask("document.querySelectorAll('.toast.answer').length") == json!(0));
    l.check(
        "it is gone and opened nothing",
        left.is_some() && opened.lock().unwrap().len() == 1,
        left,
    );
    l.post(glass, WM_MOUSELEAVE, 0, 0);
    let expired = until(|| l.ask("document.querySelectorAll('.toast').length") == json!(0));
    l.check(
        "the finished one leaves by itself",
        expired.is_some(),
        expired,
    );

    // The list.
    l.click_sprite();
    until(|| l.ask("!document.querySelector('#list').classList.contains('off')") == json!(true));
    wait(300);
    l.picture("window-list.png", l.popup_window());
    let list = l.ask("[...document.querySelectorAll('#list .item')].map(n => n.className.replace(' hover', '') + ': ' + n.querySelector('.t').textContent)");
    l.check(
        "a click on the cat shows the active sessions",
        list.as_array().is_some_and(|a| a.len() == 4),
        &list,
    );
    l.check("the focus stays (list)", l.focus_kept().0, l.focus_kept().1);
    l.check("a row can be clicked", l.click(".item.finished"), "");
    until(|| opened.lock().unwrap().len() == 2);
    let ids = opened.lock().unwrap().clone();
    l.check("a row opens its session", ids == ["a", "e"], &ids);
    let shut =
        until(|| l.ask("document.querySelector('#list').classList.contains('off')") == json!(true));
    l.check("and closes the list", shut.is_some(), shut);
    l.click_sprite();
    let count = until(|| l.ask("document.querySelectorAll('#list .item').length") == json!(3));
    l.check("the finished one is seen now", count.is_some(), count);
    wait(200);
    *MOUSE.lock().unwrap() = Some((5, 5, true));
    let aside =
        until(|| l.ask("document.querySelector('#list').classList.contains('off')") == json!(true));
    *MOUSE.lock().unwrap() = Some((5, 5, false));
    l.check("a click somewhere else closes it", aside.is_some(), aside);

    // The menu.
    l.post(window, WM_RBUTTONUP, 80, 80);
    until(|| l.ask("!document.querySelector('#menu').classList.contains('off')") == json!(true));
    wait(300);
    l.picture("window-menu.png", l.popup_window());
    l.click("#m-top");
    let low =
        until(|| unsafe { GetWindowLongPtrW(window, GWL_EXSTYLE) } as u32 & WS_EX_TOPMOST == 0);
    l.check(
        "not on top any more",
        low.is_some() && saved().contains("\"top\":false"),
        saved(),
    );
    l.click("#m-top");
    until(|| saved().contains("\"top\":true"));
    l.click("#m-mute");
    let muted = until(|| saved().contains("\"muted\":true"));
    l.check("muted", muted.is_some(), saved());
    l.click("#m-64");
    until(|| saved().contains("\"size\":64"));
    wait(200);
    l.check(
        "small, at the same edge",
        l.corner() == (home.0 + 32, home.1 + 32),
        l.corner(),
    );
    l.picture("window-sprite-small-muted.png", window);
    l.click("#m-96");
    until(|| saved().contains("\"size\":96"));
    l.click("#m-mute");
    until(|| saved().contains("\"muted\":false"));
    wait(200);
    l.check("large again", l.corner() == home, l.corner());
    l.check("the focus stays (menu)", l.focus_kept().0, l.focus_kept().1);

    // Carried to the other corner.
    let grab = (home.0 + 48, home.1 + 48);
    *MOUSE.lock().unwrap() = Some((grab.0, grab.1, true));
    l.post(window, WM_LBUTTONDOWN, 80, 80);
    wait(80);
    for i in 1..=12 {
        *MOUSE.lock().unwrap() = Some((grab.0 - i * 140, grab.1 - i * 75, true));
        wait(20);
    }
    l.picture("window-carried.png", window);
    let carried = l.corner();
    *MOUSE.lock().unwrap() = Some((grab.0 - 12 * 140, grab.1 - 12 * 75, false));
    let dropped = until(|| {
        l.corner()
            == (
                area.left + 12.max(home.0 - 1680),
                area.top + 12.max(home.1 - 900),
            )
    });
    l.check(
        "it follows the mouse and lands inside the screen",
        dropped.is_some(),
        (carried, l.corner(), saved()),
    );
    l.check(
        "a drag does not open the list",
        l.ask("document.querySelector('#list')?.classList.contains('off') ?? true") != json!(false),
        "",
    );
    send(l, &rows, &[tea.clone()]);
    until(|| l.ask("document.querySelectorAll('.toast').length") == json!(1));
    wait(600);
    let p = l.rect(l.popup_window());
    let c = l.corner();
    l.check(
        "toasts open inward at the top left",
        p.top == c.1 + 96 && p.left == c.0 - 24,
        (p, c),
    );
    l.picture("window-toast-top-left.png", l.popup_window());

    // A game.
    let main = areas(unsafe { MonitorFromWindow(window, MONITOR_DEFAULTTOPRIMARY) }).0;
    *GAME.lock().unwrap() = Some(main);
    let gone = until(|| !l.visible(window) && l.popup_window().is_null() && !l.visible(glass));
    l.check("a full-screen game hides everything", gone.is_some(), gone);
    let after = [may.clone(), done.clone(), busy.clone()];
    send(l, &after, &[may.clone(), done.clone()]);
    wait(1500);
    l.check(
        "nothing shows during the game",
        !l.visible(window) && l.popup().is_none() && notified.lock().unwrap().is_empty(),
        "",
    );
    *GAME.lock().unwrap() = None;
    let back = until(|| {
        l.visible(window) && l.ask("document.querySelectorAll('.toast').length") == json!(2)
    });
    l.check(
        "after it the held ones show, not the one that was answered",
        back.is_some(),
        back,
    );
    l.check(
        "the focus stays (after a game)",
        l.focus_kept().0,
        l.focus_kept().1,
    );

    // Hidden.
    l.post(window, WM_RBUTTONUP, 80, 80);
    until(|| l.ask("!document.querySelector('#menu').classList.contains('off')") == json!(true));
    wait(250);
    l.click("#m-hide");
    let off = until(|| !l.visible(window));
    l.check(
        "the menu hides the sprite",
        off.is_some() && hidden.lock().unwrap().last() == Some(&true),
        saved(),
    );
    send(l, &after, &[done.clone()]);
    until(|| !notified.lock().unwrap().is_empty());
    let told = notified.lock().unwrap().clone();
    l.check("then Windows notifies", told == ["e"], &told);
    let closed = until(|| l.popup().is_none());
    l.check("the empty window closes", closed.is_some(), closed);
    wait(1500);
    l.measure("hidden");
    l.sprite.send(Message::Toggle);
    let on = until(|| l.visible(window));
    l.check(
        "the tray shows it again",
        on.is_some() && hidden.lock().unwrap().last() == Some(&false),
        saved(),
    );
    l.check("the focus stays (end)", l.focus_kept().0, l.focus_kept().1);

    send(l, &[busy.clone()], &[]);
    wait(1500);
    l.measure("working");
    send(l, &[done.clone()], &[]);
    wait(1500);
    l.measure("idle");

    // "Stay on top" from under another window.
    let is_top = || unsafe { GetWindowLongPtrW(window, GWL_EXSTYLE) } as u32 & WS_EX_TOPMOST != 0;
    l.post(window, WM_RBUTTONUP, 80, 80);
    until(|| l.ask("!document.querySelector('#menu').classList.contains('off')") == json!(true));
    wait(300);
    l.click("#m-top");
    let off = until(|| !is_top());
    let covers = other_window();
    // Down from the other window until the sprite comes.
    let mut next = covers;
    while !next.is_null() && next != window {
        next = unsafe { GetWindow(next, GW_HWNDNEXT) };
    }
    let covered = next == window;
    wait(200);
    l.click("#m-top");
    let on = until(is_top);
    l.check(
        "on top again from under another window",
        off.is_some() && covered && on.is_some(),
        (off, covered, on),
    );

    stops(l, &acts);
    composers(l, &acts);
    walks(l, area);
    full_screens(l, area);
    let failed = l.failed;
    l.note(&format!("{failed} failed"));
    assert_eq!(failed, 0);
}

//! The sprite on the desktop: a small window of its own, without a browser, on its own thread.
//! It and the toasts never take the focus, except while a composer in the list is open.

mod desk;
mod pack;
mod paint;
pub mod popup;

use std::{
    cell::RefCell,
    hash::{BuildHasher, RandomState},
    path::PathBuf,
    ptr::{null, null_mut},
    sync::mpsc::{self, Receiver, Sender},
    thread,
    time::{Duration, Instant},
};

use serde_json::json;
use tauri::AppHandle;
use windows_sys::{
    Win32::{
        Foundation::*,
        Graphics::{
            Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute},
            Gdi::*,
        },
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Controls::WM_MOUSELEAVE, HiDpi::*, Input::KeyboardAndMouse::*, WindowsAndMessaging::*,
        },
    },
    core::{BOOL, w},
};

use crate::{server::Act, watch::Notice};
use desk::{Area, DRAWER, Desk, EASE_OUT, EVEN, Place, Settings, Tell, Tween};
use pack::{Mood, Pack, Strip};
use paint::{Canvas, Look, Marks};
use popup::{Page, Popup};

pub enum Message {
    /// The active sessions, and what is new in them.
    Update(Vec<Notice>, Vec<Notice>),
    /// Shows the sprite if it is hidden, and the other way round.
    Toggle,
    Page(String, Page),
    Made(String, isize),
    Failed(String),
    /// What came of a "stop", "close" or "answer": the session, the sub-agent if it was one, and what the
    /// server said.
    Did(&'static str, String, Option<String>, Result<String, String>),
}

/// Gets what the server said, on any thread.
pub type Done = Box<dyn FnOnce(Result<String, String>) + Send>;

/// What the sprite asks of the rest of the app.
pub struct Outside {
    pub open: Box<dyn Fn(&str) + Send>,
    pub notify: Box<dyn Fn(&Notice) + Send>,
    pub hidden: Box<dyn Fn(bool) + Send>,
    /// Must return at once.
    pub act: Box<dyn Fn(Act, Done) + Send>,
}

#[derive(Clone)]
pub struct Sprite {
    to: Sender<Message>,
    window: isize,
}

impl Sprite {
    /// `folder` holds sprite.json and, if the user has one, the pack in "sprite". None if there can be no window.
    pub fn start(app: &AppHandle, folder: PathBuf, outside: Outside) -> Option<Self> {
        let (to, from) = mpsc::channel();
        let (tell, told) = mpsc::channel();
        let app = app.clone();
        thread::spawn(move || {
            let Some(cat) = Cat::new(app, folder, outside, to, from) else {
                return;
            };
            let _ = tell.send(cat.sprite.clone());
            CAT.set(Some(cat));
            with(Cat::begin);
            // SAFETY: a plain message loop.
            unsafe {
                let mut message = MSG::default();
                while GetMessageW(&mut message, null_mut(), 0, 0) > 0 {
                    DispatchMessageW(&message);
                }
            }
        });
        told.recv().ok()
    }

    pub fn send(&self, message: Message) {
        let _ = self.to.send(message);
        // SAFETY: a window that is gone is an error, not a danger.
        unsafe { PostMessageW(self.window as HWND, WM_APP, 0, 0) };
    }
}

thread_local! {
    static CAT: RefCell<Option<Cat>> = const { RefCell::new(None) };
}

/// Nothing if Windows calls back while the cat is busy.
fn with<T>(act: impl FnOnce(&mut Cat) -> T) -> Option<T> {
    CAT.with(|cat| cat.try_borrow_mut().ok()?.as_mut().map(act))
}

/// The next frame. No timer runs while nothing moves.
const TICK: usize = 1;
/// Looks once a second for a game that fills the screen: Windows has no reliable message for that.
const GAME: usize = 2;
const GAME_MS: u32 = 1000;
/// A click next to the open list. The sprite has no focus to lose, so nothing tells of it.
const ASIDE: usize = 3;
const ASIDE_MS: u32 = 50;
/// Closes the empty window of the toasts.
const EMPTY: usize = 4;
const EMPTY_MS: u32 = 5000;
/// The mouse over the toasts, at most this often: some mice report 1000 times a second.
const MOVE: usize = 5;
const MOVE_MS: u32 = 16;
/// Between frames while something moves.
const STEP_MS: u32 = 15;
/// The same while it walks, which is slower.
const WALK_MS: u32 = 30;
/// Its own widths per second, as fast as the feet of the cat in `walking.png` go back.
const PACE: f32 = 0.45;
/// The screens, the scale or the colours changed.
const LOOK_AGAIN: u32 = WM_APP + 1;

#[derive(Clone, Copy, PartialEq)]
enum Panel {
    List,
    Menu,
}

struct Press {
    /// Where the mouse and the sprite were.
    from: POINT,
    at: (i32, i32),
    last: i32,
    dragged: bool,
    /// The button was seen down. If not, only the message tells that it is up.
    down: bool,
}

struct Cat {
    sprite: Sprite,
    from: Receiver<Message>,
    outside: Outside,
    window: HWND,
    glass: HWND,
    file: PathBuf,
    pack: Pack,
    desk: Desk,
    popup: Popup,
    panel: Option<Panel>,
    zoom: f32,
    calm: bool,
    dark: bool,
    /// The sprite's corner now, and where it belongs.
    at: (i32, i32),
    goal: (i32, i32),
    place: Place,
    /// On its way there: from, and how far.
    slide: Option<((i32, i32), Tween)>,
    /// That way is a walk of its own, and when the next one may start.
    walking: bool,
    /// The last walk that was not straight up or down went to the left.
    turned: bool,
    rested: Instant,
    press: Option<Press>,
    push: Tween,
    lean: Tween,
    /// When the last sideways move was, so that the cat hangs straight a moment after it.
    leaned: Instant,
    fade: Tween,
    /// Since when it changes its mood, or a toast came out.
    squash: Option<Instant>,
    nudge: Option<Instant>,
    mood: Mood,
    strip: Strip,
    canvas: Canvas,
    frame: usize,
    /// When the next frame is due. None if it is the only one.
    due: Option<Instant>,
    drawn: Option<(usize, Look, Marks)>,
    visible: bool,
    mouse: Option<(f32, f32)>,
}

impl Cat {
    fn new(
        app: AppHandle,
        folder: PathBuf,
        outside: Outside,
        to: Sender<Message>,
        from: Receiver<Message>,
    ) -> Option<Self> {
        paint::start();
        let file = folder.join("sprite.json");
        let settings = Settings::load(&file);
        // Made on top, not put there after: under another window, as one that GDI+ makes, Windows can
        // refuse that and still say that it did it.
        let top = if settings.top { WS_EX_TOPMOST } else { 0 };
        // SAFETY: plain calls on this thread, whose loop then serves both windows.
        let (window, glass) = unsafe {
            SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            let module = GetModuleHandleW(null());
            let cursor = LoadCursorW(null_mut(), IDC_HAND);
            let make = |class, more, called: WNDPROC| {
                let class = WNDCLASSW {
                    lpfnWndProc: called,
                    hInstance: module,
                    lpszClassName: class,
                    hCursor: cursor,
                    hbrBackground: GetStockObject(BLACK_BRUSH),
                    ..Default::default()
                };
                RegisterClassW(&class);
                let style = WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_LAYERED | more;
                CreateWindowExW(
                    style,
                    class.lpszClassName,
                    w!("Agent Dashboard"),
                    WS_POPUP,
                    0,
                    0,
                    0,
                    0,
                    null_mut(),
                    null_mut(),
                    module,
                    null(),
                )
            };
            let window = make(w!("AgentDashboardSprite"), top, Some(on_sprite));
            let glass = make(w!("AgentDashboardGlass"), WS_EX_TOPMOST, Some(on_glass));
            if window.is_null() || glass.is_null() {
                return None;
            }
            // As good as clear, but not for the mouse.
            SetLayeredWindowAttributes(glass, 0, 1, LWA_ALPHA);
            (window, glass)
        };
        let sprite = Sprite {
            to,
            window: window as isize,
        };
        let pack = Pack::load(&folder.join("sprite"));
        let strip = pack.strip(Mood::Sleeping, settings.size).ok()?;
        let canvas = Canvas::new(settings.size, 1.0)?;
        Some(Self {
            popup: Popup::new(app, sprite.clone(), glass),
            sprite,
            from,
            outside,
            window,
            glass,
            file,
            pack,
            desk: Desk {
                settings,
                ..Desk::default()
            },
            panel: None,
            zoom: 1.0,
            calm: false,
            dark: false,
            at: (0, 0),
            goal: (0, 0),
            place: Place::default(),
            slide: None,
            walking: false,
            turned: false,
            rested: Instant::now(),
            press: None,
            push: Tween::at(1.0),
            lean: Tween::at(0.0),
            leaned: Instant::now(),
            fade: Tween::at(0.0),
            squash: None,
            nudge: None,
            mood: Mood::Sleeping,
            strip,
            canvas,
            frame: 0,
            due: None,
            drawn: None,
            visible: false,
            mouse: None,
        })
    }

    fn begin(&mut self) {
        self.look_again();
        // SAFETY: the window belongs to this thread.
        unsafe { SetTimer(self.window, GAME, GAME_MS, None) };
        self.check_game();
        self.appear();
        (self.outside.hidden)(self.desk.settings.hidden);
    }

    /// The sprite on the screen, in its pixels.
    fn size(&self) -> i32 {
        (self.desk.settings.size as f32 * self.zoom) as i32
    }

    /// Reads what the system says about screens, scale, colours and motion.
    fn look_again(&mut self) {
        let mut moves: BOOL = 1;
        // SAFETY: the pointer is valid for the call.
        unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&raw mut moves).cast(), 0) };
        self.calm = moves == 0;
        self.dark = uses_dark();
        self.halt();
        self.settle(false);
    }

    /// Puts the sprite where it belongs: on a screen, a little off its edge.
    fn settle(&mut self, glide: bool) {
        let half = self.size() / 2;
        let own = self.desk.settings.at;
        let wanted = own.unwrap_or((i32::MAX / 2, i32::MAX / 2));
        let center = POINT {
            x: wanted.0 + half,
            y: wanted.1 + half,
        };
        // The main screen if there is no place yet, or its screen is gone. Dropped past an edge is near it.
        let else_on = if glide {
            MONITOR_DEFAULTTONEAREST
        } else {
            MONITOR_DEFAULTTOPRIMARY
        };
        // SAFETY: plain calls with valid pointers.
        let (screen, dpi) = unsafe {
            let screen = MonitorFromPoint(center, else_on);
            let (mut x, mut y) = (96, 96);
            GetDpiForMonitor(screen, MDT_EFFECTIVE_DPI, &mut x, &mut y);
            (areas(screen).1, x)
        };
        let zoom = dpi as f32 / 96.0;
        if zoom != self.zoom {
            self.zoom = zoom;
            self.resize();
        }
        self.goal = desk::keep_inside(wanted, self.size(), screen, zoom);
        self.desk.settings.at = own.map(|_| self.goal);
        self.slide = (glide && !self.calm).then(|| {
            let mut way = Tween::at(0.0);
            let (ms, curve) = if self.walking {
                let (dx, dy) = (self.goal.0 - self.at.0, self.goal.1 - self.at.1);
                let far = (dx as f32).hypot(dy as f32);
                ((far * 1000.0 / (self.size() as f32 * PACE)) as u64, EVEN)
            } else {
                (320, DRAWER)
            };
            way.go(1.0, ms, curve, Instant::now());
            (self.at, way)
        });
        self.place = desk::place(self.goal, self.size(), screen, zoom);
        self.popup.place(self.place, zoom);
        self.step();
        self.check_game(); // it may be on another screen now
    }

    /* ---------- Walking around ---------- */

    /// Nothing needs the user, and they do nothing with it.
    fn may_walk(&self) -> bool {
        let (mouse, size) = (pointer().0, self.size());
        let over = (self.at.0..self.at.0 + size).contains(&mouse.x)
            && (self.at.1..self.at.1 + size).contains(&mouse.y);
        self.desk.free() && !self.calm && self.press.is_none() && !self.popup.is_open() && !over
    }

    /// Now and then a walk, on the screen that it is on.
    fn wander(&mut self) {
        if !self.desk.settings.walk
            || self.slide.is_some()
            || Instant::now() < self.rested
            || !self.may_walk()
        {
            return;
        }
        let half = self.size() / 2;
        let center = POINT {
            x: self.at.0 + half,
            y: self.at.1 + half,
        };
        // SAFETY: plain call.
        let area = areas(unsafe { MonitorFromPoint(center, MONITOR_DEFAULTTONEAREST) }).1;
        let to = desk::stroll(self.at, self.size(), area, self.zoom, dice());
        self.desk.settings.at = Some(to);
        self.walking = true;
        self.settle(true);
    }

    /// Stays where it is in the middle of a walk.
    fn halt(&mut self) {
        if self.walking {
            self.rest_feet();
            self.desk.settings.at = Some(self.at);
            self.settle(false);
        }
    }

    /// 15 to 60 seconds until the next walk.
    fn rest_feet(&mut self) {
        self.walking = false;
        self.rested = Instant::now() + Duration::from_secs(15 + dice() % 46);
    }

    /// New pictures for another size or scale.
    fn resize(&mut self) {
        let size = self.desk.settings.size;
        if let Some(canvas) = Canvas::new(size, self.zoom) {
            self.canvas = canvas;
        }
        self.load(self.mood);
    }

    fn load(&mut self, mood: Mood) {
        self.mood = mood;
        match self.pack.strip(mood, self.size() as u32) {
            Ok(strip) => {
                self.strip = strip;
                // It is drawn on its way to the right. Straight up or down it looks as it did before.
                if mood == Mood::Walking {
                    if self.goal.0 != self.at.0 {
                        self.turned = self.goal.0 < self.at.0;
                    }
                    if self.turned {
                        self.strip.mirror();
                    }
                }
            }
            Err(e) => log!("no picture: {e}"),
        }
        self.frame = 0;
        self.due = None;
        self.drawn = None;
    }

    /// Shows or hides the sprite, as the user and a game want it.
    fn appear(&mut self) {
        let settings = &self.desk.settings;
        let (wanted, now) = (!settings.hidden && !self.desk.game, Instant::now());
        if !wanted {
            if self.desk.game {
                self.vanish();
            } else if self.visible {
                self.fade.go(0.0, 160, EASE_OUT, now);
                self.step();
            }
            return;
        }
        self.fade.go(1.0, 160, EASE_OUT, now);
        let new = !self.visible;
        self.visible = true;
        self.step();
        if new {
            self.raise(SWP_SHOWWINDOW);
        }
    }

    fn vanish(&mut self) {
        // SAFETY: the window belongs to this thread.
        unsafe {
            ShowWindow(self.window, SW_HIDE);
            KillTimer(self.window, TICK);
        }
        self.visible = false;
        self.press = None;
        self.fade = Tween::at(0.0);
        self.push = Tween::at(1.0);
        self.lean = Tween::at(0.0);
        self.drawn = None;
        self.due = None;
    }

    fn raise(&self, more: SET_WINDOW_POS_FLAGS) {
        let after = if self.desk.settings.top {
            HWND_TOPMOST
        } else {
            HWND_NOTOPMOST
        };
        let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | more;
        // SAFETY: the window belongs to this thread.
        unsafe { SetWindowPos(self.window, after, 0, 0, 0, 0, flags) };
    }

    /* ---------- One step of everything that moves ---------- */

    fn step(&mut self) {
        let now = Instant::now();
        if self.walking && !self.may_walk() {
            return self.halt(); // which makes its own step
        }
        if self.press.is_some() && self.carry(now) {
            return; // it was let go, which made its own step
        }
        let dragged = self.press.as_ref().is_some_and(|p| p.dragged);
        match self.slide {
            Some((from, way)) if way.moves(now) => {
                let part = way.value(now);
                let between = |a: i32, b: i32| a + ((b - a) as f32 * part).round() as i32;
                self.at = (between(from.0, self.goal.0), between(from.1, self.goal.1));
            }
            Some(_) => {
                self.slide = None;
                self.at = self.goal;
                if self.walking {
                    self.rest_feet();
                }
                self.away(false);
            }
            None if !dragged => self.at = self.goal,
            None => {}
        }
        if !self.visible {
            return;
        }
        let mood = if self.walking {
            Mood::Walking
        } else {
            self.desk.mood(dragged)
        };
        if mood != self.mood {
            self.load(mood);
            self.squash = Some(now);
        }
        self.advance(now);
        let look = self.look(now);
        let settings = &self.desk.settings;
        let marks = Marks {
            count: self.desk.listed().count(),
            asks: self.desk.asks() > 0,
            muted: settings.muted,
            dark: self.dark,
        };
        let picture = (self.frame, Look { alpha: 1.0, ..look }, marks);
        if self.drawn != Some(picture) {
            self.canvas.draw(&self.strip, self.frame, &look, &marks);
            #[cfg(test)]
            tests::DRAWN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            self.drawn = Some(picture);
        }
        let origin = self.canvas.origin();
        let (x, y) = (self.at.0 - origin, self.at.1 - origin);
        self.canvas.show(self.window, x, y, look.alpha);
        if self.fade.to == 0.0 && !self.fade.moves(now) {
            return self.vanish();
        }
        let moves = self.press.is_some()
            || self.slide.is_some()
            || self.squash.is_some()
            || self.nudge.is_some()
            || [self.push, self.lean, self.fade]
                .iter()
                .any(|t| t.moves(now));
        let wait = match self.due {
            _ if self.walking => Some(WALK_MS),
            _ if moves => Some(STEP_MS),
            Some(due) => Some((due.saturating_duration_since(now).as_millis() as u32).max(10)),
            None => None,
        };
        // SAFETY: the window belongs to this thread.
        unsafe {
            match wait {
                Some(ms) => SetTimer(self.window, TICK, ms, None),
                None => KillTimer(self.window, TICK) as usize,
            };
        }
    }

    /// The frame of the pack that is due now. With reduced motion the first one stays.
    fn advance(&mut self, now: Instant) {
        let times = &self.strip.ms;
        if self.calm || times.len() == 1 {
            self.frame = 0;
            self.due = None;
            return;
        }
        let time = |frame: usize| Duration::from_millis(times[frame] as u64);
        let mut due = self.due.unwrap_or(now + time(self.frame));
        while due <= now {
            self.frame += 1;
            if self.frame == times.len() {
                self.frame = self.strip.again;
            }
            due += time(self.frame);
        }
        self.due = Some(due);
    }

    fn look(&mut self, now: Instant) -> Look {
        let alpha = self.fade.value(now);
        if self.calm {
            (self.squash, self.nudge) = (None, None);
            return Look {
                alpha,
                ..Look::default()
            };
        }
        // How far it is, 0 to 1, or None when it is over.
        let part = |since: &mut Option<Instant>, ms: f32| {
            let x = now.duration_since((*since)?).as_secs_f32() * 1000.0 / ms;
            if x >= 1.0 {
                *since = None;
            }
            since.map(|_| EASE_OUT.at(x))
        };
        let left = 1.0 - part(&mut self.squash, 200.0).unwrap_or(1.0);
        let out = part(&mut self.nudge, 320.0).unwrap_or(1.0);
        let grown = (out / 0.35).min((1.0 - out) / 0.65);
        Look {
            scale: self.push.value(now) * (1.0 + 0.1 * grown),
            squash: (1.0 + 0.05 * left, 1.0 - 0.06 * left),
            lean: self.lean.value(now),
            alpha,
        }
    }

    /* ---------- The mouse on the sprite ---------- */

    fn press(&mut self) {
        // SAFETY: the window belongs to this thread.
        unsafe { SetCapture(self.window) };
        let (from, _) = pointer();
        self.press = Some(Press {
            from,
            at: self.at,
            last: from.x,
            dragged: false,
            down: false,
        });
        self.slide = None;
        self.push.go(0.96, 160, EASE_OUT, Instant::now());
        self.step();
    }

    /// Follows the mouse. True if the button is up again.
    fn carry(&mut self, now: Instant) -> bool {
        let (mouse, down) = pointer();
        let limit = 5.0 * self.zoom;
        let Some(press) = &mut self.press else {
            return false;
        };
        if press.down && !down {
            self.release();
            return true;
        }
        press.down |= down;
        let (dx, dy) = (mouse.x - press.from.x, mouse.y - press.from.y);
        if !press.dragged && (dx as f32).hypot(dy as f32) < limit {
            return false;
        }
        let by = mouse.x - press.last;
        press.last = mouse.x;
        let to = (press.at.0 + dx, press.at.1 + dy);
        if !press.dragged {
            press.dragged = true;
            self.push.go(1.0, 160, EASE_OUT, now);
            self.shut();
            self.away(true);
        }
        if by != 0 {
            let lean = (by as f32 * 1.6).clamp(-18.0, 18.0);
            self.lean.go(lean, 260, EASE_OUT, now);
            self.leaned = now;
        } else if now.duration_since(self.leaned) > Duration::from_millis(90) {
            self.lean.go(0.0, 260, EASE_OUT, now);
        }
        self.at = held_back(to, mouse, self.size());
        false
    }

    fn release(&mut self) {
        let Some(press) = self.press.take() else {
            return;
        };
        // SAFETY: plain call.
        unsafe { ReleaseCapture() };
        let now = Instant::now();
        self.push.go(1.0, 160, EASE_OUT, now);
        if press.dragged {
            self.lean.go(0.0, 260, EASE_OUT, now);
            self.desk.settings.at = Some(self.at);
            self.settle(true);
            if self.slide.is_none() {
                self.away(false);
            }
            self.save();
        } else if self.panel.is_some() {
            self.shut();
            self.step();
        } else {
            self.open(Panel::List);
            self.step();
        }
    }

    /// A drag ends where it is. A click that was not finished is none.
    fn lose(&mut self) {
        match &self.press {
            Some(press) if press.dragged => self.release(),
            Some(_) => {
                self.press = None;
                self.push.go(1.0, 160, EASE_OUT, Instant::now());
                self.step();
            }
            None => {}
        }
    }

    /* ---------- What opens from the sprite ---------- */

    fn send_rows(&mut self) {
        let rows = json!({ "do": "rows", "rows": self.desk.rows });
        self.popup.send(rows);
    }

    fn send_options(&mut self) {
        let s = &self.desk.settings;
        let options = json!({ "do": "options", "top": s.top, "muted": s.muted, "size": s.size, "walk": s.walk });
        self.popup.send(options);
    }

    fn open(&mut self, panel: Panel) {
        self.panel = Some(panel);
        self.send_rows();
        self.send_options();
        let name = match panel {
            Panel::List => "list",
            Panel::Menu => "menu",
        };
        self.popup.send(json!({ "do": "panel", "open": name }));
        // SAFETY: plain calls. The click that opened it is not one next to it.
        unsafe {
            GetAsyncKeyState(VK_LBUTTON as i32);
            GetAsyncKeyState(VK_RBUTTON as i32);
            SetTimer(self.window, ASIDE, ASIDE_MS, None);
        }
        self.rest();
    }

    fn shut(&mut self) {
        if self.panel.take().is_some() {
            self.popup.send(json!({ "do": "panel", "open": null }));
            self.popup.focus(false);
            // SAFETY: the window belongs to this thread.
            unsafe { KillTimer(self.window, ASIDE) };
        }
        self.rest();
    }

    fn close_popup(&mut self) {
        self.panel = None;
        // SAFETY: the window belongs to this thread.
        unsafe { KillTimer(self.window, ASIDE) };
        self.popup.close();
        self.rest();
    }

    /// Closes the list or the menu after a click somewhere else. That click goes where it was meant to.
    fn look_aside(&mut self) {
        let pressed = |key: VIRTUAL_KEY| {
            #[cfg(test)]
            return key == VK_LBUTTON && pointer().1;
            #[cfg(not(test))]
            // SAFETY: plain call. The lowest bit: since the last look.
            (unsafe { GetAsyncKeyState(key as i32) } & 0x8001u16 as i16 != 0)
        };
        // Both, so that neither is left for the next look.
        if pressed(VK_LBUTTON) | pressed(VK_RBUTTON) {
            // SAFETY: plain calls.
            let under = unsafe { WindowFromPoint(pointer().0) };
            let root = unsafe { GetAncestor(under, GA_ROOT) };
            // While a composer is open the click lands in a child of the browser window.
            if root != self.window && root != self.glass && self.popup.hwnd() != Some(root) {
                self.shut();
            }
        }
    }

    /// The toasts hide while the sprite is carried.
    fn away(&mut self, on: bool) {
        if self.popup.is_open() {
            self.popup.send(json!({ "do": "away", "on": on }));
        }
    }

    /// Closes the window of the toasts a while after the last one.
    fn rest(&mut self) {
        // SAFETY: the window belongs to this thread.
        unsafe {
            if self.popup.is_open() && self.panel.is_none() && self.desk.shown.is_empty() {
                SetTimer(self.window, EMPTY, EMPTY_MS, None);
            } else {
                KillTimer(self.window, EMPTY);
            }
        }
    }

    fn tell(&mut self, tell: Tell) {
        match tell {
            Tell::Nobody => {}
            Tell::Windows(all) => all.iter().for_each(|n| (self.outside.notify)(n)),
            Tell::Toasts(all) => {
                self.shut(); // the menu
                self.send_rows();
                self.popup.send(json!({ "do": "toasts", "toasts": all }));
                self.nudge = Some(Instant::now());
                self.rest();
            }
        }
    }

    /* ---------- Messages ---------- */

    fn read(&mut self) {
        while let Ok(message) = self.from.try_recv() {
            match message {
                Message::Update(rows, new) => {
                    self.desk.rows = rows;
                    if !new.is_empty() {
                        self.check_game(); // no toast over one that started since the last look
                    }
                    if self.popup.is_open() {
                        self.send_rows();
                    }
                    let tell = self.desk.tell(new, self.panel == Some(Panel::List));
                    self.tell(tell);
                    self.name();
                }
                Message::Toggle => self.hide(!self.desk.settings.hidden),
                Message::Page(label, page) if self.popup.is(&label) => self.hear(page),
                Message::Page(..) => {}
                Message::Made(label, window) if self.popup.is(&label) => self.popup.made(window),
                Message::Made(label, _) => self.popup.drop_late(&label),
                Message::Failed(label) if self.popup.is(&label) => {
                    self.close_popup();
                    // Better in the corner of Windows than lost.
                    let lost = std::mem::take(&mut self.desk.shown);
                    lost.iter().for_each(|n| (self.outside.notify)(n));
                }
                Message::Failed(_) => {}
                // Without the popup, the next list shows what came of it.
                Message::Did(..) if !self.popup.is_open() => {}
                Message::Did(what, id, agent, said) => {
                    let ok = said.is_ok();
                    let (Ok(message) | Err(message)) = said;
                    let did = json!({ "do": "did", "what": what, "id": id, "agent": agent, "ok": ok, "message": message });
                    self.popup.send(did);
                }
            }
        }
        self.step();
    }

    fn hear(&mut self, page: Page) {
        match page {
            Page::Ready => self.popup.ready(),
            Page::Shape { rects } => self.popup.shape(&rects),
            Page::Gone { id } => {
                self.desk.shown.retain(|n| n.id != id);
                self.rest();
            }
            Page::Open { id } => {
                self.shut();
                self.desk.seen(&id);
                self.name();
                (self.outside.open)(&id);
            }
            Page::Menu => self.open(Panel::Menu),
            Page::Top { on } => {
                self.desk.settings.top = on;
                self.raise(0);
                self.changed();
            }
            Page::Mute { on } => {
                self.desk.settings.muted = on;
                if on {
                    self.popup.send(json!({ "do": "clear" }));
                }
                self.changed();
            }
            Page::Size { px } if px == 64 || px == 96 => self.grow(px),
            Page::Size { .. } => {}
            Page::Walk { on } => {
                self.desk.settings.walk = on;
                self.rested = Instant::now(); // the first one as soon as the menu is gone
                self.changed();
            }
            Page::Hide => self.hide(true),
            Page::Stop { id, agent } => self.act("stop", Act::Stop(id.clone(), agent), id),
            Page::Close { id, terminal } => self.act("close", Act::Close(terminal), id),
            Page::Forget { id } => self.act("forget", Act::Hide(id.clone()), id),
            Page::Answer {
                id,
                terminal,
                ask,
                choice,
            } => {
                let act = Act::Answer {
                    terminal,
                    ask,
                    choice,
                };
                self.act("answer", act, id);
            }
            Page::Message { id, terminal, text } => {
                self.act("message", Act::Message { terminal, text }, id);
            }
            Page::Focus { on } => self.popup.focus(on),
        }
    }

    fn act(&self, what: &'static str, act: Act, id: String) {
        let sprite = self.sprite.clone();
        let agent = match &act {
            Act::Stop(_, agent) => agent.clone(),
            _ => None,
        };
        let done = move |said| sprite.send(Message::Did(what, id, agent, said));
        (self.outside.act)(act, Box::new(done));
    }

    fn changed(&mut self) {
        self.send_options();
        self.save();
    }

    /// The corner at the edge of the screen stays where it is.
    fn grow(&mut self, px: u32) {
        let before = self.size();
        self.desk.settings.size = px;
        let by = before - self.size();
        if let Some((x, y)) = &mut self.desk.settings.at {
            *x += if self.place.right { by } else { 0 };
            *y += if self.place.below { by } else { 0 };
        }
        self.resize();
        self.settle(false);
        self.changed();
    }

    fn hide(&mut self, on: bool) {
        self.desk.settings.hidden = on;
        if on && self.popup.is_open() {
            self.shut();
            self.popup.send(json!({ "do": "clear" }));
        }
        self.save();
        self.appear();
        (self.outside.hidden)(on);
    }

    fn save(&self) {
        self.desk.settings.save(&self.file);
    }

    /// What a screen reader says of the window.
    fn name(&self) {
        let (count, asks) = (self.desk.listed().count(), self.desk.asks());
        let text = format!("Agent Dashboard: {count} active, {asks} waiting for you");
        let text: Vec<u16> = text.encode_utf16().chain([0]).collect();
        // SAFETY: the text ends with a zero and lives during the call.
        unsafe { SetWindowTextW(self.window, text.as_ptr()) };
    }

    fn check_game(&mut self) {
        // Where it belongs, not where it is carried: what opens from it is there too.
        let half = self.size() / 2;
        let center = POINT {
            x: self.goal.0 + half,
            y: self.goal.1 + half,
        };
        // SAFETY: plain call.
        let on = full_screen(unsafe { MonitorFromPoint(center, MONITOR_DEFAULTTONEAREST) });
        if on == self.desk.game {
            return;
        }
        let tell = self.desk.game(on);
        if on {
            self.close_popup();
        }
        self.appear();
        self.tell(tell);
        self.step();
    }

    fn timer(&mut self, id: usize) {
        // SAFETY: the window belongs to this thread.
        let once = || unsafe { KillTimer(self.window, id) };
        match id {
            TICK => self.step(),
            GAME => {
                self.check_game();
                self.wander();
            }
            ASIDE => self.look_aside(),
            EMPTY => {
                once();
                self.popup.close();
            }
            MOVE => {
                once();
                self.flush_mouse();
            }
            _ => {}
        }
    }

    /* ---------- The mouse on the glass ---------- */

    fn mouse(&mut self, kind: &str, x: f32, y: f32, by: f32) {
        if self.popup.is_open() {
            self.popup
                .send(json!({ "do": "pointer", "kind": kind, "x": x, "y": y, "by": by }));
        }
    }

    fn flush_mouse(&mut self) {
        if let Some((x, y)) = self.mouse.take() {
            self.mouse("move", x, y, 0.0);
        }
    }

    fn over_glass(&mut self, message: u32, wide: WPARAM, long: LPARAM) {
        let (mut x, mut y) = (long as i16 as i32, (long >> 16) as i16 as i32);
        if message == WM_MOUSEWHEEL {
            // This one counts from the corner of the screen.
            (x, y) = (x - self.place.x, y - self.place.y);
        }
        let (x, y) = (x as f32 / self.zoom, y as f32 / self.zoom);
        match message {
            WM_MOUSEMOVE => {
                let mut leave = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: self.glass,
                    dwHoverTime: 0,
                };
                // SAFETY: the pointer is valid for the call, and the window belongs to this thread.
                unsafe {
                    // A desktop without a real mouse says at once that it left. The test says when.
                    if cfg!(not(test)) {
                        TrackMouseEvent(&mut leave);
                    }
                    if self.mouse.replace((x, y)).is_none() {
                        SetTimer(self.window, MOVE, MOVE_MS, None);
                    }
                }
            }
            WM_MOUSELEAVE => {
                self.mouse = None;
                self.mouse("leave", 0.0, 0.0, 0.0);
            }
            WM_MOUSEWHEEL => {
                let notches = (wide >> 16) as i16 as f32 / WHEEL_DELTA as f32;
                self.mouse("wheel", x, y, notches * -100.0);
            }
            WM_LBUTTONDOWN | WM_LBUTTONUP => {
                self.flush_mouse();
                let down = message == WM_LBUTTONDOWN;
                // SAFETY: the window belongs to this thread.
                unsafe {
                    if down {
                        // Read here, so that it is not taken for a click aside if the list shrinks under it.
                        GetAsyncKeyState(VK_LBUTTON as i32);
                        SetCapture(self.glass);
                    } else {
                        ReleaseCapture();
                    }
                }
                self.mouse(if down { "down" } else { "up" }, x, y, 0.0);
            }
            _ => {}
        }
    }
}

unsafe extern "system" fn on_sprite(
    window: HWND,
    message: u32,
    wide: WPARAM,
    long: LPARAM,
) -> LRESULT {
    match message {
        WM_MOUSEACTIVATE => return MA_NOACTIVATE as LRESULT,
        WM_APP => with(Cat::read),
        LOOK_AGAIN => with(Cat::look_again),
        // Sent, so it can come in the middle of something.
        WM_SETTINGCHANGE | WM_DISPLAYCHANGE | WM_DPICHANGED => {
            // SAFETY: plain call.
            unsafe { PostMessageW(window, LOOK_AGAIN, 0, 0) };
            None
        }
        WM_TIMER => with(|cat| cat.timer(wide)),
        WM_LBUTTONDOWN => with(Cat::press),
        WM_LBUTTONUP => with(Cat::release),
        // Something took the mouse away. Our own ReleaseCapture comes here too, while the cat is busy.
        WM_CAPTURECHANGED => with(Cat::lose),
        WM_RBUTTONUP => with(|cat| cat.open(Panel::Menu)),
        // SAFETY: what Windows passed on.
        _ => return unsafe { DefWindowProcW(window, message, wide, long) },
    };
    0
}

unsafe extern "system" fn on_glass(
    window: HWND,
    message: u32,
    wide: WPARAM,
    long: LPARAM,
) -> LRESULT {
    match message {
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
        WM_MOUSEMOVE | WM_MOUSELEAVE | WM_MOUSEWHEEL | WM_LBUTTONDOWN | WM_LBUTTONUP => {
            with(|cat| cat.over_glass(message, wide, long));
            0
        }
        // SAFETY: what Windows passed on.
        _ => unsafe { DefWindowProcW(window, message, wide, long) },
    }
}

/* ---------- What Windows knows ---------- */

fn area(r: &RECT) -> Area {
    Area {
        left: r.left,
        top: r.top,
        right: r.right,
        bottom: r.bottom,
    }
}

/// The whole screen, and the part without the taskbar.
fn areas(screen: HMONITOR) -> (Area, Area) {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: the pointer is valid for the call.
    unsafe { GetMonitorInfoW(screen, &mut info) };
    (area(&info.rcMonitor), area(&info.rcWork))
}

/// While it is carried: free between screens, but slow past an edge with nothing behind it.
fn held_back((x, y): (i32, i32), mouse: POINT, size: i32) -> (i32, i32) {
    const FREE: i32 = i32::MAX / 4;
    // SAFETY: plain calls.
    let (screen, work) = areas(unsafe { MonitorFromPoint(mouse, MONITOR_DEFAULTTONEAREST) });
    let ends = |x, y| unsafe { MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONULL).is_null() };
    let from = |ends: bool, edge: i32| if ends { edge } else { -FREE };
    let to = |ends: bool, edge: i32| if ends { edge - size } else { FREE };
    (
        desk::soft(
            x,
            from(ends(screen.left - 1, mouse.y), work.left),
            to(ends(screen.right, mouse.y), work.right),
        ),
        desk::soft(
            y,
            from(ends(mouse.x, screen.top - 1), work.top),
            to(ends(mouse.x, screen.bottom), work.bottom),
        ),
    )
}

/// Any number, new for each call.
fn dice() -> u64 {
    RandomState::new().hash_one(0)
}

/// Where the mouse is, and whether its main button is down.
fn pointer() -> (POINT, bool) {
    #[cfg(test)]
    if let Some((x, y, down)) = *tests::MOUSE.lock().unwrap() {
        return (POINT { x, y }, down);
    }
    let mut at = POINT::default();
    // SAFETY: the pointer is valid for the call.
    unsafe {
        GetCursorPos(&mut at);
        let swapped = GetSystemMetrics(SM_SWAPBUTTON) != 0;
        let main = if swapped { VK_RBUTTON } else { VK_LBUTTON };
        (at, GetAsyncKeyState(main as i32) < 0)
    }
}

/// Whether a program fills this screen. One that fills another screen does not count.
fn full_screen(screen: HMONITOR) -> bool {
    #[cfg(test)]
    return tests::GAME
        .lock()
        .unwrap()
        .is_some_and(|game| desk::fills(game, areas(screen).0, "Game", false, false));
    // SAFETY: the pointer is valid for the call.
    #[cfg(not(test))]
    unsafe {
        use windows_sys::Win32::UI::Shell::{
            QUNS_BUSY, QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState,
        };
        let mut state = 0;
        SHQueryUserNotificationState(&mut state);
        let front = GetForegroundWindow();
        // Such a game is always in front, whatever size its window says.
        let game = state == QUNS_RUNNING_D3D_FULL_SCREEN;
        window_fills(front, screen)
            || game && MonitorFromWindow(front, MONITOR_DEFAULTTONEAREST) == screen
            // Windows does not say on which screen, and the window in front can be on another one.
            || (game || state == QUNS_BUSY) && any_fills(screen)
    }
}

/// Also finds a full-screen window that is not in front, but not the clear ones that lie over a game.
fn any_fills(screen: HMONITOR) -> bool {
    unsafe extern "system" fn look(window: HWND, found: LPARAM) -> BOOL {
        const OVER: u32 = WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW;
        // SAFETY: `found` is the pair below, which lives during EnumWindows.
        unsafe {
            let (screen, found) = &mut *(found as *mut (HMONITOR, bool));
            let mut cloaked = 0u32; // "visible", but not on the screen: a sleeping app, another desktop
            DwmGetWindowAttribute(window, DWMWA_CLOAKED as u32, (&raw mut cloaked).cast(), 4);
            *found = IsWindowVisible(window) != 0
                && cloaked == 0
                && GetWindowLongPtrW(window, GWL_EXSTYLE) as u32 & OVER == 0
                && window_fills(window, *screen);
            !*found as BOOL
        }
    }
    let mut found = (screen, false);
    // SAFETY: `look` gets the pointer only during the call.
    unsafe { EnumWindows(Some(look), &raw mut found as LPARAM) };
    found.1
}

fn window_fills(window: HWND, screen: HMONITOR) -> bool {
    let mut around = RECT::default();
    let mut class = [0u16; 64];
    // SAFETY: every pointer is valid for its call. A window that is gone gives an empty rectangle.
    unsafe {
        if window.is_null() || GetWindowRect(window, &mut around) == 0 {
            return false;
        }
        let length = GetClassNameW(window, class.as_mut_ptr(), class.len() as i32);
        let class = String::from_utf16_lossy(&class[..length.max(0) as usize]);
        let framed = GetWindowLongPtrW(window, GWL_STYLE) as u32 & WS_CAPTION == WS_CAPTION;
        let zoomed = IsZoomed(window) != 0;
        desk::fills(area(&around), areas(screen).0, &class, framed, zoomed)
    }
}

fn uses_dark() -> bool {
    const KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";
    let key = windows_registry::CURRENT_USER.open(KEY);
    key.and_then(|key| key.get_u32("AppsUseLightTheme"))
        .is_ok_and(|light| light == 0)
}

#[cfg(test)]
mod tests;

//! What the sprite knows and decides, without Windows: who gets a notification, what the cat does, where things go.

use std::{
    fs, mem,
    path::Path,
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};

use super::pack::Mood;
use crate::watch::{Kind, Notice};

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub struct Settings {
    /// The top left corner in pixels of the screen. None: bottom right of the main one.
    pub at: Option<(i32, i32)>,
    pub top: bool,
    pub muted: bool,
    pub size: u32,
    pub hidden: bool,
    pub walk: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            at: None,
            top: true,
            muted: false,
            size: 96,
            hidden: false,
            walk: false,
        }
    }
}

impl Settings {
    /// The defaults if there is no file, or not a right one.
    pub fn load(file: &Path) -> Self {
        let text = fs::read(file).unwrap_or_default();
        let mut own: Self = serde_json::from_slice(&text).unwrap_or_default();
        if own.size != 64 {
            own.size = 96;
        }
        own
    }

    pub fn save(&self, file: &Path) {
        let draft = file.with_extension("new");
        let text = serde_json::to_vec(self).expect("plain values");
        // Through a second file, so that a crash cannot leave half of it.
        if let Err(e) = fs::write(&draft, text).and_then(|()| fs::rename(&draft, file)) {
            log!("the place of the sprite is not saved: {e}");
        }
    }
}

/// Where new notifications go.
#[derive(Debug, PartialEq)]
pub enum Tell {
    Nobody,
    Toasts(Vec<Notice>),
    Windows(Vec<Notice>),
}

#[derive(Default)]
pub struct Desk {
    pub settings: Settings,
    /// Also the sessions that the user hid, see `listed`.
    pub rows: Vec<Notice>,
    /// A game or another program fills the screen that the sprite is on.
    pub game: bool,
    /// Came during the game.
    pub held: Vec<Notice>,
    /// The toasts on the screen.
    pub shown: Vec<Notice>,
}

impl Desk {
    pub fn tell(&mut self, mut new: Vec<Notice>, list_open: bool) -> Tell {
        if self.game {
            self.held.extend(new);
            return Tell::Nobody;
        }
        if list_open && !self.settings.hidden {
            // The open list already shows it, unless the user hid that session. A toast has no room there.
            new.retain(|n| n.hidden);
        }
        if new.is_empty() || self.settings.muted {
            return Tell::Nobody;
        }
        if self.settings.hidden || list_open {
            return Tell::Windows(new);
        }
        self.shown.retain(|old| new.iter().all(|n| n.id != old.id));
        self.shown.extend(new.iter().cloned());
        Tell::Toasts(new)
    }

    /// The toasts that a game interrupts come back after it, with those that came during it.
    pub fn game(&mut self, on: bool) -> Tell {
        self.game = on;
        if on {
            self.held = mem::take(&mut self.shown);
            return Tell::Nobody;
        }
        let held = mem::take(&mut self.held);
        // Only the last one of a session, and only if it is still true.
        let last = |(i, n): (usize, &Notice)| {
            let newer = held[i + 1..].iter().any(|later| later.id == n.id);
            let holds = |row: &Notice| row.id == n.id && row.kind == n.kind;
            (!newer && self.rows.iter().any(holds)).then(|| n.clone())
        };
        let still = held.iter().enumerate().filter_map(last).collect();
        self.tell(still, false)
    }

    /// The user opened it.
    pub fn seen(&mut self, id: &str) {
        self.rows
            .retain(|row| row.id != id || row.kind != Kind::Finished);
    }

    /// Waiting for the user beats everything, except their own hand.
    pub fn mood(&self, dragged: bool) -> Mood {
        if dragged {
            Mood::Dragged
        } else if self.asks() > 0 || self.shown.iter().any(|n| n.kind.asks()) {
            Mood::Asking
        } else if self.shown.iter().any(|n| n.kind == Kind::Finished) {
            Mood::Finished
        } else if self.listed().any(|n| n.kind == Kind::Working) {
            Mood::Working
        } else if self.listed().next().is_none() {
            Mood::Sleeping
        } else {
            Mood::Idle
        }
    }

    /// Whether it may walk around: nothing to see or to answer, and it is on the screen.
    pub fn free(&self) -> bool {
        let s = &self.settings;
        s.walk && !s.hidden && !self.game && self.shown.is_empty() && self.asks() == 0
    }

    pub fn asks(&self) -> usize {
        self.listed().filter(|n| n.kind.asks()).count()
    }

    /// What the list shows and the number counts.
    pub fn listed(&self) -> impl Iterator<Item = &Notice> {
        self.rows.iter().filter(|n| !n.hidden)
    }
}

/// A part of the screen, in its pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Area {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

/// Between the sprite and the edge of the screen, at 100%.
pub const PAD: f32 = 12.0;

pub fn keep_inside((x, y): (i32, i32), size: i32, area: Area, zoom: f32) -> (i32, i32) {
    let pad = (PAD * zoom) as i32;
    let fit = |v: i32, from: i32, to: i32| v.min(to - size - pad).max(from + pad);
    (fit(x, area.left, area.right), fit(y, area.top, area.bottom))
}

/// Where a walk ends: right, left, up, down or on a diagonal, never past the edge of this area. `dice` is any number.
pub fn stroll((x, y): (i32, i32), size: i32, area: Area, zoom: f32, dice: u64) -> (i32, i32) {
    const WAYS: [(i32, i32); 8] = [
        (1, 0),
        (-1, 0),
        (0, -1),
        (0, 1),
        (1, -1),
        (1, 1),
        (-1, -1),
        (-1, 1),
    ];
    let far = ((80 + dice % 320) as f32 * zoom) as i32;
    let first = (dice >> 32) as usize % WAYS.len();
    // Where there is no room it takes the next way.
    (0..WAYS.len())
        .map(|i| WAYS[(first + i) % WAYS.len()])
        .map(|(dx, dy)| (x + dx * far, y + dy * far))
        .find(|&to| keep_inside(to, size, area, zoom) == to)
        .unwrap_or((x, y))
}

/// Past the edge it follows the mouse less and less.
pub fn soft(v: i32, from: i32, to: i32) -> i32 {
    if v < from {
        from - (from - v) / 4
    } else if v > to {
        to + (v - to) / 4
    } else {
        v
    }
}

/// The window for what opens from the sprite, toward the middle of the screen.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Place {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    /// The sprite is in the right half, in the lower half.
    pub right: bool,
    pub below: bool,
}

/// As in ui/popup.css: 25rem of 14 pixels, and the room for the shadow at both sides.
const WIDTH: f32 = 350.0;
pub const SHADOW: f32 = 24.0;
const HEIGHT: f32 = 480.0;

pub fn place((x, y): (i32, i32), size: i32, area: Area, zoom: f32) -> Place {
    let right = x + size / 2 > (area.left + area.right) / 2;
    let below = y + size / 2 > (area.top + area.bottom) / 2;
    let shadow = (SHADOW * zoom) as i32;
    let width = (WIDTH * zoom) as i32 + 2 * shadow;
    let room = if below {
        y - area.top
    } else {
        area.bottom - y - size
    };
    let height = room.min((HEIGHT * zoom) as i32);
    Place {
        x: if right {
            x + size + shadow - width
        } else {
            x - shadow
        },
        y: if below { y - height } else { y + size },
        width,
        height,
        right,
        below,
    }
}

/// CSS cubic-bezier(x1, y1, x2, y2).
#[derive(Clone, Copy)]
pub struct Curve(pub f32, pub f32, pub f32, pub f32);

pub const EASE_OUT: Curve = Curve(0.23, 1.0, 0.32, 1.0);
pub const DRAWER: Curve = Curve(0.32, 0.72, 0.0, 1.0);
pub const EVEN: Curve = Curve(0.0, 0.0, 1.0, 1.0);

impl Curve {
    pub fn at(self, x: f32) -> f32 {
        if x >= 1.0 {
            return 1.0;
        }
        let line = |a: f32, b: f32, t: f32| {
            let u = 1.0 - t;
            3.0 * u * u * t * a + 3.0 * u * t * t * b + t * t * t
        };
        let (mut low, mut high) = (0.0, 1.0);
        for _ in 0..16 {
            let middle = (low + high) / 2.0;
            if line(self.0, self.2, middle) < x {
                low = middle;
            } else {
                high = middle;
            }
        }
        line(self.1, self.3, (low + high) / 2.0)
    }
}

/// A value on its way. A new goal starts from where it is now.
#[derive(Clone, Copy)]
pub struct Tween {
    from: f32,
    pub to: f32,
    start: Instant,
    time: Duration,
    curve: Curve,
}

impl Tween {
    pub fn at(value: f32) -> Self {
        Self {
            from: value,
            to: value,
            start: Instant::now(),
            time: Duration::ZERO,
            curve: EASE_OUT,
        }
    }

    pub fn go(&mut self, to: f32, ms: u64, curve: Curve, now: Instant) {
        if self.to != to {
            *self = Self {
                from: self.value(now),
                to,
                start: now,
                time: Duration::from_millis(ms),
                curve,
            };
        }
    }

    pub fn moves(&self, now: Instant) -> bool {
        now.duration_since(self.start) < self.time
    }

    pub fn value(&self, now: Instant) -> f32 {
        if !self.moves(now) {
            return self.to;
        }
        let part = now.duration_since(self.start).as_secs_f32() / self.time.as_secs_f32();
        self.from + (self.to - self.from) * self.curve.at(part)
    }
}

/// Whether a window with this frame hides the whole of this screen, the one of the sprite. A maximized one with a title bar does not
/// count, although it covers everything if the taskbar hides itself.
pub fn fills(window: Area, screen: Area, class: &str, framed: bool, maximized: bool) -> bool {
    // The desktop, and what Alt+Tab and Task View show for a moment.
    const SHELL: [&str; 6] = [
        "Progman",
        "WorkerW",
        "MultitaskingViewFrame",
        "XamlExplorerHostIslandWindow",
        "ForegroundStaging",
        "TaskSwitcherWnd",
    ];
    window.left <= screen.left
        && window.top <= screen.top
        && window.right >= screen.right
        && window.bottom >= screen.bottom
        && !SHELL.contains(&class)
        && !(framed && maximized)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn notice(id: &str, kind: Kind) -> Notice {
        Notice {
            kind,
            id: id.into(),
            session: format!("Title {id}"),
            source: "Claude",
            folder: "web".into(),
            detail: String::new(),
            agents: vec![],
            stop: false,
            close: None,
            asks: vec![],
            hidden: false,
        }
    }

    fn desk(rows: &[(&str, Kind)]) -> Desk {
        Desk {
            rows: rows.iter().map(|(id, kind)| notice(id, *kind)).collect(),
            ..Desk::default()
        }
    }

    #[test]
    fn a_notification_goes_to_one_place() {
        let new = || vec![notice("a", Kind::Answer)];
        let mut desk = desk(&[("a", Kind::Answer)]);
        assert_eq!(desk.tell(new(), false), Tell::Toasts(new()));
        assert_eq!(desk.tell(new(), true), Tell::Nobody);
        desk.settings.hidden = true;
        assert_eq!(desk.tell(new(), false), Tell::Windows(new()));
        desk.settings.muted = true;
        assert_eq!(desk.tell(new(), false), Tell::Nobody);
        desk.settings.hidden = false;
        assert_eq!(desk.tell(new(), false), Tell::Nobody);
        assert_eq!(desk.tell(Vec::new(), false), Tell::Nobody);
    }

    #[test]
    fn a_game_holds_them_and_only_what_is_still_true_comes_after() {
        let rows = [
            ("a", Kind::Permission),
            ("b", Kind::Working),
            ("c", Kind::Finished),
            ("d", Kind::Answer),
        ];
        let mut desk = desk(&rows);
        // On the screen when the game starts.
        desk.tell(vec![notice("d", Kind::Answer)], false);
        assert_eq!(desk.game(true), Tell::Nobody);
        assert!(desk.shown.is_empty());
        let during = [
            ("a", Kind::Answer),
            ("a", Kind::Permission),
            ("b", Kind::Answer),
            ("c", Kind::Finished),
        ];
        for (id, kind) in during {
            assert_eq!(desk.tell(vec![notice(id, kind)], false), Tell::Nobody);
        }
        let after = vec![
            notice("d", Kind::Answer),
            notice("a", Kind::Permission),
            notice("c", Kind::Finished),
        ];
        assert_eq!(desk.game(false), Tell::Toasts(after));
        assert_eq!(desk.game(false), Tell::Nobody);
    }

    #[test]
    fn a_hidden_sprite_holds_them_too_and_then_windows_shows_them() {
        let mut desk = desk(&[("a", Kind::Answer)]);
        desk.settings.hidden = true;
        desk.game(true);
        assert_eq!(
            desk.tell(vec![notice("a", Kind::Answer)], false),
            Tell::Nobody
        );
        assert_eq!(
            desk.game(false),
            Tell::Windows(vec![notice("a", Kind::Answer)])
        );
    }

    #[test]
    fn the_mood_follows_the_sessions() {
        let working = ("w", Kind::Working);
        let done = ("f", Kind::Finished);
        assert_eq!(desk(&[]).mood(false), Mood::Sleeping);
        assert_eq!(desk(&[done]).mood(false), Mood::Idle);
        assert_eq!(desk(&[done, working]).mood(false), Mood::Working);
        assert_eq!(
            desk(&[done, working, ("a", Kind::Answer)]).mood(false),
            Mood::Asking
        );
        assert_eq!(desk(&[("a", Kind::Answer)]).mood(true), Mood::Dragged);
        let mut happy = desk(&[done, working]);
        happy.tell(vec![notice("f", Kind::Finished)], false);
        assert_eq!(happy.mood(false), Mood::Finished);
    }

    #[test]
    fn a_hidden_session_does_not_count_but_its_toast_does() {
        let mut desk = desk(&[("a", Kind::Permission), ("w", Kind::Working)]);
        for row in &mut desk.rows {
            row.hidden = true;
        }
        assert_eq!((desk.listed().count(), desk.asks()), (0, 0));
        assert_eq!(desk.mood(false), Mood::Sleeping);
        let new = vec![desk.rows[0].clone()];
        assert_eq!(desk.tell(new.clone(), false), Tell::Toasts(new.clone()));
        assert_eq!(desk.mood(false), Mood::Asking);
        assert_eq!(desk.tell(new.clone(), true), Tell::Windows(new.clone()));
        // It is still true after a game.
        desk.game(true);
        assert_eq!(desk.game(false), Tell::Toasts(new));
    }

    #[test]
    fn an_opened_session_is_no_news_but_an_open_question_stays() {
        let mut desk = desk(&[("a", Kind::Answer), ("f", Kind::Finished)]);
        desk.seen("a");
        desk.seen("f");
        assert_eq!(desk.rows, [notice("a", Kind::Answer)]);
    }

    const SCREEN: Area = Area {
        left: 1920,
        top: 0,
        right: 3840,
        bottom: 1040,
    };

    #[test]
    fn it_stays_on_the_screen_and_opens_inward() {
        assert_eq!(keep_inside((9999, 9999), 96, SCREEN, 1.0), (3732, 932));
        assert_eq!(keep_inside((0, -50), 96, SCREEN, 1.0), (1932, 12));
        assert_eq!(keep_inside((2500, 500), 96, SCREEN, 1.0), (2500, 500));
        let low = place((3732, 932), 96, SCREEN, 1.0);
        assert_eq!((low.right, low.below), (true, true));
        // The cards end at the right edge of the sprite, and above it.
        assert_eq!((low.x + low.width - 24, low.y + low.height), (3828, 932));
        let high = place((1932, 12), 96, SCREEN, 1.0);
        assert_eq!(
            (high.right, high.below, high.x + 24, high.y),
            (false, false, 1932, 108)
        );
        for at in [
            (1932, 12),
            (3732, 12),
            (1932, 932),
            (3732, 932),
            (2800, 480),
        ] {
            let p = place(at, 96, SCREEN, 1.0);
            assert!(
                p.y >= SCREEN.top && p.y + p.height <= SCREEN.bottom,
                "{at:?}"
            );
            assert!(
                p.x + 24 >= SCREEN.left && p.x + p.width - 24 <= SCREEN.right,
                "{at:?}"
            );
            assert!(p.height >= 430, "{at:?}");
        }
        assert_eq!(place((3732, 932), 192, SCREEN, 2.0).width, 796);
    }

    #[test]
    fn a_walk_never_leaves_its_screen() {
        // Between two others, the taskbar at the left, and one at 150% above and left of the main one.
        let bar = Area {
            left: 1980,
            ..SCREEN
        };
        let above = Area {
            left: -2560,
            top: -1440,
            right: 0,
            bottom: -60,
        };
        for (area, zoom) in [(SCREEN, 1.0), (bar, 1.0), (above, 1.5)] {
            for size in [64, 96].map(|px| (px as f32 * zoom) as i32) {
                let pad = (PAD * zoom) as i32;
                let mut at = keep_inside((i32::MAX / 2, i32::MAX / 2), size, area, zoom);
                let mut ways = std::collections::HashMap::new();
                for i in 0..5000u64 {
                    let to = stroll(at, size, area, zoom, i.wrapping_mul(0x9E37_79B9_7F4A_7C15));
                    assert_eq!(keep_inside(to, size, area, zoom), to, "{at:?} to {to:?}");
                    assert!(
                        to.0 >= area.left + pad && to.1 >= area.top + pad,
                        "{at:?} to {to:?}"
                    );
                    let (dx, dy) = (to.0 - at.0, to.1 - at.1);
                    // Level, straight up or down, or at 45 degrees.
                    assert!(
                        (dx, dy) != (0, 0) && (dx == 0 || dy == 0 || dx.abs() == dy.abs()),
                        "{at:?} to {to:?}"
                    );
                    *ways.entry((dx.signum(), dy.signum())).or_insert(0) += 1;
                    at = to;
                }
                assert!(
                    ways.len() == 8 && ways.values().all(|n| *n > 300),
                    "{ways:?}"
                );
            }
        }
        // No room at all.
        let narrow = Area {
            right: SCREEN.left + 120,
            top: 440,
            bottom: 560,
            ..SCREEN
        };
        assert_eq!(stroll((1932, 500), 96, narrow, 1.0, 7), (1932, 500));
    }

    #[test]
    fn it_walks_only_when_nothing_needs_the_user() {
        let mut desk = desk(&[("w", Kind::Working)]);
        assert!(!desk.free(), "off at first");
        desk.settings.walk = true;
        assert!(desk.free());
        desk.game = true;
        assert!(!desk.free());
        desk.game = false;
        desk.settings.hidden = true;
        assert!(!desk.free());
        desk.settings.hidden = false;
        desk.tell(vec![notice("f", Kind::Finished)], false);
        assert!(!desk.free(), "a toast is open");
        desk.shown.clear();
        desk.rows.push(notice("a", Kind::Answer));
        assert!(!desk.free());
    }

    #[test]
    fn it_resists_past_the_edge() {
        assert_eq!(
            [soft(-40, 0, 100), soft(50, 0, 100), soft(140, 0, 100)],
            [-10, 50, 110]
        );
    }

    #[test]
    fn only_a_real_full_screen_window_counts() {
        let screen = Area {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        let past = Area {
            left: -8,
            top: -8,
            right: 1928,
            bottom: 1088,
        };
        assert!(fills(screen, screen, "UnrealWindow", false, false));
        assert!(fills(past, screen, "Game", false, true));
        // A maximized window while the taskbar hides itself.
        assert!(!fills(past, screen, "Chrome_WidgetWin_1", true, true));
        assert!(!fills(
            Area {
                bottom: 1040,
                ..screen
            },
            screen,
            "Game",
            false,
            false
        ));
        assert!(!fills(screen, screen, "WorkerW", false, false));
        // It fills another screen than the one it is on.
        assert!(!fills(screen, SCREEN, "Game", false, false));
    }

    #[test]
    fn full_screen_counts_only_on_the_screen_of_the_sprite() {
        let first = Area {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        let second = Area {
            left: 1920,
            right: 3840,
            ..first
        };
        let hides = |window: Area| {
            [first, second].map(|sprite_on| fills(window, sprite_on, "Chrome", false, false))
        };
        assert_eq!(hides(first), [true, false]);
        assert_eq!(hides(second), [false, true]);
        // Some reach a little past the edge, and a game can fill both.
        let past = Area {
            left: -8,
            top: -8,
            right: 1928,
            bottom: 1088,
        };
        assert_eq!(hides(past), [true, false]);
        assert_eq!(
            hides(Area {
                right: 3840,
                ..first
            }),
            [true, true]
        );
    }

    #[test]
    fn settings_survive_a_restart_and_a_broken_file() {
        let file = std::env::temp_dir().join(format!("sprite-{}.json", std::process::id()));
        assert_eq!(Settings::load(&file), Settings::default());
        let own = Settings {
            at: Some((-300, 40)),
            top: false,
            muted: true,
            size: 64,
            hidden: true,
            walk: true,
        };
        own.save(&file);
        assert_eq!(Settings::load(&file), own);
        fs::write(&file, r#"{ "size": 5000, "muted": true }"#).unwrap();
        assert_eq!(
            Settings::load(&file),
            Settings {
                muted: true,
                ..Settings::default()
            }
        );
        fs::write(&file, "half {").unwrap();
        assert_eq!(Settings::load(&file), Settings::default());
        fs::remove_file(&file).unwrap();
    }

    #[test]
    fn a_curve_starts_and_ends_and_a_tween_turns_in_place() {
        for curve in [EASE_OUT, DRAWER] {
            assert!(curve.at(0.0) < 0.01 && curve.at(1.0) == 1.0 && curve.at(0.5) > 0.7);
        }
        let now = Instant::now();
        let mut t = Tween::at(0.0);
        t.go(10.0, 100, EASE_OUT, now);
        let half = now + Duration::from_millis(50);
        let there = t.value(half);
        t.go(0.0, 100, EASE_OUT, half);
        assert!((t.value(half) - there).abs() < 0.01 && t.moves(half));
        assert_eq!(t.value(half + Duration::from_millis(100)), 0.0);
    }
}

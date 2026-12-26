//! The window with the toasts, the list and the menu. It is made when there is something to show and
//! closed some seconds after, because a page keeps a whole browser in memory.
//!
//! The browser would take the focus on a click. So its window lets the mouse through, and a second,
//! clear window over the cards, the glass, takes the mouse without the focus and tells the page.
//! A composer is the one exception: while it is open the browser takes the mouse and the keyboard,
//! and on close the focus goes back to the window that had it.

use std::{mem, ptr::null_mut, thread};

use serde::Deserialize;
use serde_json::{Value, json};
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindowBuilder, webview::NewWindowResponse};
use windows_sys::Win32::{
    Foundation::HWND,
    Graphics::Gdi::{CombineRgn, CreateRectRgn, DeleteObject, RGN_OR, SetWindowRgn},
    UI::WindowsAndMessaging::*,
};

use super::{Message, Sprite, desk::Place};
use crate::{is_own_page, server::Choice};

/// What the page tells the app.
#[derive(Debug, Deserialize)]
#[serde(tag = "do", rename_all = "lowercase")]
pub enum Page {
    Ready,
    /// The parts that catch the mouse: left, top, width, height in pixels of the page.
    Shape {
        rects: Vec<[f32; 4]>,
    },
    /// A toast went away.
    Gone {
        id: String,
    },
    Open {
        id: String,
    },
    Menu,
    Top {
        on: bool,
    },
    Mute {
        on: bool,
    },
    Size {
        px: u32,
    },
    Walk {
        on: bool,
    },
    Hide,
    /// The user confirmed that the main chat of this session stops, or only this sub-agent.
    Stop {
        id: String,
        agent: Option<String>,
    },
    /// The same for the end of this session, in this terminal.
    Close {
        id: String,
        terminal: String,
    },
    /// The user takes this session off the list.
    Forget {
        id: String,
    },
    /// The user chose an answer to a prompt, and confirmed it if it allows something.
    Answer {
        id: String,
        terminal: String,
        ask: String,
        choice: Choice,
    },
    /// The user sends a new message to the program in this terminal.
    Message {
        id: String,
        terminal: String,
        text: String,
    },
    /// A composer opens or closes. While one is open the page may take the keyboard.
    Focus {
        on: bool,
    },
}

/// Only pages of the app itself can call this, and only the popup has a reason to.
#[tauri::command]
pub fn popup(window: tauri::WebviewWindow, sprite: tauri::State<Sprite>, message: Page) {
    sprite.send(Message::Page(window.label().into(), message));
}

#[derive(PartialEq)]
enum State {
    Closed,
    /// Until the window is there and its page has loaded, whichever is last.
    Opening {
        window: Option<isize>,
        ready: bool,
    },
    Open(isize),
}

pub struct Popup {
    app: AppHandle,
    sprite: Sprite,
    glass: HWND,
    state: State,
    /// In the name of the window, so that a late message of a closed one is not taken for the next.
    number: u32,
    queue: Vec<Value>,
    place: Place,
    zoom: f32,
    /// A composer is open, so the browser takes the mouse and the keyboard.
    focused: bool,
    /// The window that had the focus before a composer opened.
    before: HWND,
    /// The last shape, to put the glass back after a composer closes.
    rects: Vec<[f32; 4]>,
}

impl Popup {
    pub fn new(app: AppHandle, sprite: Sprite, glass: HWND) -> Self {
        Self {
            app,
            sprite,
            glass,
            state: State::Closed,
            number: 0,
            queue: Vec::new(),
            place: Place::default(),
            zoom: 1.0,
            focused: false,
            before: null_mut(),
            rects: Vec::new(),
        }
    }

    pub fn is_open(&self) -> bool {
        self.state != State::Closed
    }

    fn label(&self) -> String {
        format!("popup-{}", self.number)
    }

    pub fn is(&self, label: &str) -> bool {
        self.is_open() && self.label() == label
    }

    /// To the page, once it can listen. Opens the window if needed.
    pub fn send(&mut self, message: Value) {
        if self.state == State::Closed {
            self.open();
        }
        match self.state {
            State::Open(_) => self.tell(&message),
            _ => self.queue.push(message),
        }
    }

    fn tell(&self, message: &Value) {
        if let Some(page) = self.app.get_webview_window(&self.label()) {
            let _ = page.eval(format!("popup({message})"));
        }
    }

    fn open(&mut self) {
        self.number += 1;
        self.state = State::Opening {
            window: None,
            ready: false,
        };
        let (app, sprite, label) = (self.app.clone(), self.sprite.clone(), self.label());
        // Takes a moment, and the cat should go on.
        thread::spawn(move || {
            let made =
                WebviewWindowBuilder::new(&app, &label, WebviewUrl::App("popup.html".into()))
                    .title("Agent Dashboard notifications")
                    .visible(false)
                    .focused(false)
                    .focusable(false)
                    .decorations(false)
                    .shadow(false)
                    .transparent(true)
                    .resizable(false)
                    .on_navigation(is_own_page)
                    .on_new_window(|_, _| NewWindowResponse::Deny)
                    .build()
                    .and_then(|window| window.hwnd());
            sprite.send(match made {
                Ok(window) => {
                    let window = window.0 as isize;
                    let_the_mouse_through(window as HWND);
                    Message::Made(label, window)
                }
                Err(e) => {
                    log!("no window for the toasts: {e}");
                    Message::Failed(label)
                }
            });
        });
    }

    pub fn made(&mut self, made: isize) {
        if let State::Opening { window, .. } = &mut self.state {
            *window = Some(made);
            self.start();
        }
    }

    pub fn ready(&mut self) {
        if let State::Opening { ready, .. } = &mut self.state {
            *ready = true;
            self.start();
        }
    }

    fn start(&mut self) {
        let State::Opening {
            window: Some(window),
            ready: true,
        } = self.state
        else {
            return;
        };
        self.state = State::Open(window);
        self.put();
        for message in mem::take(&mut self.queue) {
            self.tell(&message);
        }
    }

    pub fn place(&mut self, place: Place, zoom: f32) {
        (self.place, self.zoom) = (place, zoom);
        if let State::Open(_) = self.state {
            self.put();
        }
    }

    /// Moves the window and tells the page on which side the sprite is.
    fn put(&self) {
        let State::Open(window) = self.state else {
            return;
        };
        let p = self.place;
        let flags = SWP_NOACTIVATE | SWP_SHOWWINDOW;
        // SAFETY: a window that is gone is an error, not a danger.
        unsafe {
            // Twice: on another screen with another scale, the first one makes the window change its own size.
            for _ in 0..2 {
                SetWindowPos(
                    window as HWND,
                    HWND_TOPMOST,
                    p.x,
                    p.y,
                    p.width,
                    p.height,
                    flags,
                );
            }
        }
        self.tell(&json!({ "do": "place", "right": p.right, "below": p.below }));
    }

    /// The glass covers the cards and the gaps between open toasts, nothing else.
    pub fn shape(&mut self, rects: &[[f32; 4]]) {
        self.rects = rects.to_vec();
        // While a composer is open the browser takes the mouse itself, so the glass stays hidden.
        if self.focused {
            return;
        }
        // SAFETY: the region belongs to Windows after SetWindowRgn. The parts are deleted here.
        unsafe {
            if rects.is_empty() {
                ShowWindow(self.glass, SW_HIDE);
                return;
            }
            let all = CreateRectRgn(0, 0, 0, 0);
            for [left, top, width, height] in rects {
                let px = |v: f32| (v * self.zoom).round() as i32;
                let part = CreateRectRgn(px(*left), px(*top), px(left + width), px(top + height));
                CombineRgn(all, all, part, RGN_OR);
                DeleteObject(part);
            }
            SetWindowRgn(self.glass, all, 0);
            let p = self.place;
            let flags = SWP_NOACTIVATE | SWP_SHOWWINDOW;
            SetWindowPos(self.glass, HWND_TOPMOST, p.x, p.y, p.width, p.height, flags);
        }
    }

    /// The window of the page, if it is open.
    pub fn hwnd(&self) -> Option<HWND> {
        match self.state {
            State::Open(window) => Some(window as HWND),
            _ => None,
        }
    }

    /// A composer opens (on) or closes. While one is open the browser takes the mouse and the keyboard;
    /// on close the focus goes back to the window that had it, if that is still the one in front.
    pub fn focus(&mut self, on: bool) {
        let Some(window) = self.hwnd() else {
            return;
        };
        if on == self.focused {
            return;
        }
        // SAFETY: plain calls on the window of the page, which lives on this thread.
        unsafe {
            let now = GetWindowLongPtrW(window, GWL_EXSTYLE);
            let more = (WS_EX_TRANSPARENT | WS_EX_NOACTIVATE) as isize;
            if on {
                self.before = GetForegroundWindow();
                SetWindowLongPtrW(window, GWL_EXSTYLE, now & !more);
                ShowWindow(self.glass, SW_HIDE);
                SetForegroundWindow(window);
            } else {
                SetWindowLongPtrW(window, GWL_EXSTYLE, now | more);
                // A click elsewhere has already moved the focus, so it is not taken back. The browser
                // window can be in front through a child of its own, so compare the root.
                let front = GetAncestor(GetForegroundWindow(), GA_ROOT);
                if front == window && !self.before.is_null() && IsWindow(self.before) != 0 {
                    SetForegroundWindow(self.before);
                }
                self.before = null_mut();
            }
            let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED;
            SetWindowPos(window, null_mut(), 0, 0, 0, 0, flags);
        }
        self.focused = on;
        if !on {
            let rects = self.rects.clone();
            self.shape(&rects);
        }
    }

    pub fn close(&mut self) {
        if self.state == State::Closed {
            return;
        }
        if self.focused {
            self.focus(false);
        }
        let label = self.label();
        let made = !matches!(self.state, State::Opening { window: None, .. });
        self.state = State::Closed;
        self.queue.clear();
        // SAFETY: the glass lives as long as the thread.
        unsafe { ShowWindow(self.glass, SW_HIDE) };
        if made {
            self.drop_late(&label);
        }
    }

    /// Also for a window that was still being made when it was closed.
    pub fn drop_late(&self, label: &str) {
        if let Some(window) = self.app.get_webview_window(label) {
            let _ = window.destroy();
        }
    }
}

/// Also keeps it out of Alt+Tab. The styles are set here and not by tao, which would hide or activate the window.
fn let_the_mouse_through(window: HWND) {
    let more =
        WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST;
    // SAFETY: a window that is gone is an error, not a danger.
    unsafe {
        let now = GetWindowLongPtrW(window, GWL_EXSTYLE);
        SetWindowLongPtrW(
            window,
            GWL_EXSTYLE,
            (now | more as isize) & !(WS_EX_APPWINDOW as isize),
        );
        let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED;
        SetWindowPos(window, null_mut(), 0, 0, 0, 0, flags);
    }
}

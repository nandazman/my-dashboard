//! The desktop app: a window on the dashboard server, a tray icon, a sprite on the desktop and notifications.
//! `--hidden` starts it in the tray, as start at login does.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

/// Not eprintln!: it panics if whatever started the app has closed its output.
macro_rules! log {
    ($($part:tt)*) => {{
        use std::io::Write;
        let _ = writeln!(std::io::stderr(), $($part)*);
    }};
}

mod notify;
mod server;
#[cfg(windows)]
mod sprite;
mod watch;

#[cfg(windows)]
use std::path::PathBuf;
use std::{
    mem,
    sync::{Mutex, OnceLock},
    thread::{self, Thread},
    time::Duration,
};

use server::{Client, Server};
use tauri::{
    AppHandle, Manager, RunEvent, Url, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
    menu::{CheckMenuItem, Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    webview::NewWindowResponse,
};
use tauri_plugin_autostart::ManagerExt;
use watch::{Notice, Watch};

const NAME: &str = "Agent Dashboard";
const HIDDEN: &str = "--hidden";
/// Marks the start that `left_job` made, so that it does not make another.
#[cfg(windows)]
const APART: &str = "--apart";
const WINDOW: &str = "main";
/// Each read makes the server run `claude agents`, which takes about 0.2 s.
const POLL: Duration = Duration::from_secs(10);
const RETRY: Duration = Duration::from_secs(3);

type Error = Box<dyn std::error::Error>;

enum Status {
    Starting,
    Up,
    Failed(String),
}

struct Dashboard {
    server: Server,
    status: Mutex<Status>,
    /// The sessions that were opened from the sprite since the last read.
    seen: Mutex<Vec<String>>,
    /// The thread that reads the sessions. It reads at once when it is unparked.
    reader: OnceLock<Thread>,
}

impl Dashboard {
    /// The dashboard with a new login, or the app's own page while there is none.
    fn address(&self, session: Option<&str>) -> WebviewUrl {
        let why = match &*self.status.lock().unwrap() {
            Status::Starting => return WebviewUrl::App("index.html".into()),
            Status::Up => None,
            Status::Failed(why) => Some(why.clone()),
        };
        let why = match why {
            Some(why) => why,
            None => match self.server.login_link().map(|link| link.parse::<Url>()) {
                Ok(Ok(mut link)) => {
                    // The part after the "#" stays when the login goes on to the page.
                    link.set_fragment(session.map(session_hash).as_deref());
                    return WebviewUrl::External(link);
                }
                Ok(Err(_)) => "The login link is not an address.".into(),
                Err(why) => why,
            },
        };
        WebviewUrl::App(format!("index.html#{}", escape(&why)).into())
    }
}

/// What the Sessions page has after the "#" while this session is open.
fn session_hash(id: &str) -> String {
    let plain = |b: &u8| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_');
    if id.as_bytes().iter().all(plain) {
        format!("sessions/{id}")
    } else {
        format!("sessions/{}", escape(id))
    }
}

/// The other way round.
fn session_in(url: &Url) -> Option<&str> {
    url.fragment()?.strip_prefix("sessions/")?.split('/').next()
}

/// For the part of an address after the "#".
fn escape(text: &str) -> String {
    text.bytes().map(|b| format!("%{b:02X}")).collect()
}

/// Starts the app again outside the job of whatever started it: closing a dashboard session ends its
/// job, and with it an app that the session started. False if the job does not allow that.
#[cfg(windows)]
fn left_job() -> bool {
    use std::os::windows::process::CommandExt;
    const BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
    // An argument, not a variable: the server's sessions would inherit that.
    if std::env::args_os().any(|a| a == APART) {
        return false;
    }
    std::env::current_exe()
        .and_then(|exe| {
            std::process::Command::new(exe)
                .args(std::env::args_os().skip(1))
                .arg(APART)
                .creation_flags(BREAKAWAY_FROM_JOB)
                .spawn()
        })
        .is_ok()
}

fn main() {
    #[cfg(windows)]
    if left_job() {
        return;
    }
    let app = tauri::Builder::default()
        // First, so that a second start does nothing else.
        .plugin(tauri_plugin_single_instance::init(|app, args, _| {
            if !args.iter().any(|a| a == HIDDEN) {
                open_window(app, None);
            }
        }))
        .plugin(
            tauri_plugin_autostart::Builder::new()
                .app_name(NAME)
                .arg(HIDDEN)
                .build(),
        )
        .manage(Dashboard {
            server: Server::from_env(),
            status: Mutex::new(Status::Starting),
            seen: Mutex::default(),
            reader: OnceLock::new(),
        });
    #[cfg(windows)]
    let app = app.invoke_handler(tauri::generate_handler![sprite::popup::popup]);
    let app = app
        .setup(|app| {
            let handle = app.handle();
            tray(handle)?;
            let data = app.path().app_local_data_dir()?;
            if let Err(e) = notify::prepare(&app.config().identifier, NAME, &data) {
                log!("no notifications: {e}");
            }
            #[cfg(windows)]
            start_sprite(handle, data);
            if !std::env::args().any(|a| a == HIDDEN) {
                open_window(handle, None);
            }
            let handle = handle.clone();
            thread::spawn(move || follow(&handle));
            Ok(())
        })
        .build(context())
        .expect("the app starts");
    app.run(|_, event| {
        // Without a code, the last window was closed. The app stays in the tray.
        if let RunEvent::ExitRequested {
            code: None, api, ..
        } = event
        {
            api.prevent_exit();
        }
    });
}

fn context() -> tauri::Context {
    tauri::generate_context!()
}

fn tray(app: &AppHandle) -> Result<(), Error> {
    let on = app.autolaunch().is_enabled().unwrap_or(false);
    let open = MenuItem::with_id(app, "open", "Open dashboard", true, None::<&str>)?;
    let at_login =
        CheckMenuItem::with_id(app, "at-login", "Start at login", true, on, None::<&str>)?;
    #[cfg(windows)]
    let sprite = CheckMenuItem::with_id(app, "sprite", "Show sprite", true, true, None::<&str>)?;
    let quit = "Quit (the server keeps running)";
    let quit = MenuItem::with_id(app, "quit", quit, true, None::<&str>)?;
    let menu = Menu::with_items(
        app,
        &[
            &open,
            #[cfg(windows)]
            &sprite,
            &at_login,
            &quit,
        ],
    )?;
    #[cfg(windows)]
    app.manage(SpriteItem(sprite));
    TrayIconBuilder::new()
        .icon(app.default_window_icon().ok_or("no icon")?.clone())
        .tooltip(NAME)
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(move |app, event| match event.id().as_ref() {
            "open" => open_window(app, None),
            #[cfg(windows)]
            "sprite" => {
                if let Some(sprite) = app.try_state::<sprite::Sprite>() {
                    sprite.send(sprite::Message::Toggle);
                }
            }
            "at-login" => {
                let login = app.autolaunch();
                let on = login.is_enabled().unwrap_or(false);
                let changed = if on { login.disable() } else { login.enable() };
                if let Err(e) = changed {
                    log!("start at login: {e}");
                }
                #[cfg(windows)]
                if on {
                    forget_startup_state();
                }
                // What Windows has now, not what was asked for.
                let _ = at_login.set_checked(login.is_enabled().unwrap_or(on));
            }
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                open_window(tray.app_handle(), None);
            }
        })
        .build(app)?;
    Ok(())
}

/// Turning start at login on also writes this value, which Task Manager reads. Turning it off leaves it.
#[cfg(windows)]
fn forget_startup_state() {
    const KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
    if let Ok(key) = windows_registry::CURRENT_USER.create(KEY) {
        let _ = key.remove_value(NAME);
    }
}

/// "Show sprite" in the tray menu. The sprite can also be hidden from its own menu.
#[cfg(windows)]
struct SpriteItem(CheckMenuItem<tauri::Wry>);

/// Without a sprite, Windows shows all notifications.
#[cfg(windows)]
fn start_sprite(app: &AppHandle, data: PathBuf) {
    let (opener, notifier, item) = (app.clone(), app.clone(), app.clone());
    let actor = app.clone();
    let outside = sprite::Outside {
        open: Box::new(move |id| open_session(&opener, id)),
        notify: Box::new(move |notice| notify_by_system(&notifier, notice)),
        hidden: Box::new(move |hidden| {
            let _ = item.state::<SpriteItem>().0.set_checked(!hidden);
        }),
        act: Box::new(move |act, done| act_on_session(&actor, act, done)),
    };
    match sprite::Sprite::start(app, data, outside) {
        Some(sprite) => {
            app.manage(sprite);
        }
        None => {
            log!("no sprite: Windows made no window for it");
            let _ = app.state::<SpriteItem>().0.set_enabled(false);
        }
    }
}

fn notify_by_system(app: &AppHandle, notice: &Notice) {
    let (app, session) = (app.clone(), notice.id.clone());
    let id = app.config().identifier.clone();
    notify::show(&id, notice, move || open_session(&app, &session));
}

/// From a notification, or from the sprite.
fn open_session(app: &AppHandle, id: &str) {
    app.state::<Dashboard>()
        .seen
        .lock()
        .unwrap()
        .push(id.into());
    open_window(app, Some(id.into()));
}

/// On a thread of its own: closing a session can take some seconds.
#[cfg(windows)]
fn act_on_session(app: &AppHandle, act: server::Act, done: sprite::Done) {
    let app = app.clone();
    thread::spawn(move || {
        let dashboard = app.state::<Dashboard>();
        done(Client::act(dashboard.server.clone(), &act));
        // Also after a refusal: then the list was old.
        if let Some(reader) = dashboard.reader.get() {
            reader.unpark();
        }
    });
}

/// Closing the window destroys it and its WebView, so it is built again each time.
fn open_window(app: &AppHandle, session: Option<String>) {
    let app = app.clone();
    // Building a window inside an event handler blocks for ever on Windows.
    thread::spawn(move || {
        if let Err(e) = show_window(&app, session.as_deref()) {
            log!("no window: {e}");
        }
    });
}

fn show_window(app: &AppHandle, session: Option<&str>) -> Result<(), Error> {
    if let Some(window) = app.get_webview_window(WINDOW) {
        if let Some(id) = session
            && !is_own_page(&window.url()?)
        {
            window.eval(format!("location.href = '/#{}'", session_hash(id)))?;
        }
        window.unminimize()?;
        window.show()?;
        window.set_focus()?;
        return Ok(());
    }
    let dashboard = app.state::<Dashboard>();
    let origin: Url = dashboard.server.origin().parse()?;
    let window = WebviewWindowBuilder::new(app, WINDOW, dashboard.address(session))
        .title(NAME)
        .inner_size(1280.0, 860.0)
        .min_inner_size(375.0, 400.0)
        .on_navigation(move |to| {
            let own = is_own_page(to) || to.origin() == origin.origin();
            if !own {
                open_outside(to);
            }
            own
        })
        .on_new_window(|to, _| {
            open_outside(&to);
            NewWindowResponse::Deny
        })
        .build()?;
    window.set_focus()?;
    Ok(())
}

/// The page in ui/, which Windows serves from http://tauri.localhost.
fn is_own_page(url: &Url) -> bool {
    url.scheme() == "tauri" || url.host_str() == Some("tauri.localhost")
}

fn open_outside(url: &Url) {
    if matches!(url.scheme(), "http" | "https")
        && let Err(e) = open::that_detached(url.as_str())
    {
        log!("no browser: {e}");
    }
}

/// Keeps the server running, the window on the right page and the notifications coming.
fn follow(app: &AppHandle) {
    let dashboard = app.state::<Dashboard>();
    let _ = dashboard.reader.set(thread::current());
    let mut client = Client::new(dashboard.server.clone());
    let mut watch = Watch::default();
    loop {
        let connected = client.connect();
        let up = connected.is_ok();
        *dashboard.status.lock().unwrap() = match connected {
            Ok(()) => Status::Up,
            Err(why) => Status::Failed(why),
        };
        if let Some(window) = app.get_webview_window(WINDOW) {
            leave_own_page(&window, &dashboard);
        }
        if up {
            match client.sessions() {
                Ok(sessions) => {
                    let new = watch.update(&sessions);
                    for id in mem::take(&mut *dashboard.seen.lock().unwrap()) {
                        watch.seen(&id);
                    }
                    if let Some(id) = on_screen(app) {
                        watch.seen(&id);
                    }
                    deliver(app, watch.active(&sessions), new);
                }
                Err(e) => log!("{e}"),
            }
        }
        thread::park_timeout(if up { POLL } else { RETRY });
    }
}

/// To the sprite, which passes the new ones on to Windows while it is hidden.
fn deliver(app: &AppHandle, active: Vec<Notice>, new: Vec<Notice>) {
    #[cfg(windows)]
    if let Some(sprite) = app.try_state::<sprite::Sprite>() {
        return sprite.send(sprite::Message::Update(active, new));
    }
    #[cfg(not(windows))]
    let _ = active;
    new.iter().for_each(|n| notify_by_system(app, n));
}

/// The session that the window shows now.
fn on_screen(app: &AppHandle) -> Option<String> {
    let window = app.get_webview_window(WINDOW)?;
    let seen = window.is_visible().ok()? && !window.is_minimized().ok()?;
    let url = window.url().ok()?;
    session_in(&url).filter(|_| seen).map(Into::into)
}

/// A window that opened too early goes to the dashboard, or shows why it cannot.
fn leave_own_page(window: &WebviewWindow, dashboard: &Dashboard) {
    let Ok(now) = window.url() else { return };
    if !is_own_page(&now) {
        return;
    }
    let next = match dashboard.address(None) {
        WebviewUrl::External(link) => Ok(link),
        WebviewUrl::App(page) => now.join(&page.to_string_lossy()),
        _ => return,
    };
    if let Ok(next) = next
        && next != now
    {
        let _ = window.navigate(next);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_goes_into_the_address_and_comes_out_of_it() {
        assert_eq!(session_hash("terminal-1"), "sessions/terminal-1");
        // An id cannot end the text of the script that holds it.
        assert_eq!(session_hash("a'/<"), "sessions/%61%27%2F%3C");
        let shown =
            |hash: &str| session_in(&format!("http://x/{hash}").parse().unwrap()).map(String::from);
        assert_eq!(shown("#sessions/ses_1/steps/agent"), Some("ses_1".into()));
        assert_eq!(shown("#sessions"), None);
        assert_eq!(shown(""), None);
    }
}

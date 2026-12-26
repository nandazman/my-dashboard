//! Desktop notifications. Windows only so far; another system needs its own `prepare` and `show`.

use crate::watch::{Kind, Notice};

fn texts(notice: &Notice) -> (String, String, String) {
    // A notification is XML, which cannot hold control characters.
    let clean = |text: &str| text.replace(char::is_control, " ");
    let (title, detail) = match notice.kind {
        Kind::Answer => ("Needs your answer", clean(&notice.detail)),
        Kind::Permission => ("Needs permission", String::new()),
        _ => ("Finished", String::new()),
    };
    let title = format!("{title} · {}", notice.source);
    (title, clean(&notice.session), detail)
}

#[cfg(windows)]
mod system {
    use std::{error::Error, fs, path::Path};

    use tauri_winrt_notification::Toast;
    use windows_registry::CURRENT_USER;

    /// Windows shows notifications only for an app id that it knows. An installer would register it.
    pub fn prepare(id: &str, name: &str, data: &Path) -> Result<(), Box<dyn Error>> {
        fs::create_dir_all(data)?;
        let icon = data.join("icon.png");
        fs::write(&icon, include_bytes!("../icons/icon.png"))?;
        let key = CURRENT_USER.create(format!(r"Software\Classes\AppUserModelId\{id}"))?;
        key.set_string("DisplayName", name)?;
        key.set_string("IconUri", icon.to_string_lossy())?;
        Ok(())
    }

    pub fn show(
        id: &str,
        (title, session, detail): (String, String, String),
        clicked: impl Fn() + Send + 'static,
    ) -> Result<(), Box<dyn Error>> {
        let mut toast = Toast::new(id).title(&title).text1(&session);
        if !detail.is_empty() {
            toast = toast.text2(&detail);
        }
        toast
            .on_activated(move |_| {
                clicked();
                Ok(())
            })
            .show()?;
        Ok(())
    }
}

#[cfg(not(windows))]
mod system {
    use std::{error::Error, path::Path};

    pub fn prepare(_: &str, _: &str, _: &Path) -> Result<(), Box<dyn Error>> {
        Ok(())
    }

    pub fn show(
        _: &str,
        _: (String, String, String),
        _: impl Fn() + Send + 'static,
    ) -> Result<(), Box<dyn Error>> {
        Ok(())
    }
}

pub use system::prepare;

pub fn show(id: &str, notice: &Notice, clicked: impl Fn() + Send + 'static) {
    if let Err(e) = system::show(id, texts(notice), clicked) {
        log!("no notification: {e}");
    }
}

//! The folder dialog of the desktop, like "Open Folder" in an editor. The page can only ask for it:
//! which folder it is comes from the dialog, and never from the page.

use std::process::Stdio;

use tokio::process::Command;

use crate::{Error, open_session};

#[cfg(windows)]
pub const FLAG: &str = "--pick-folder";
const TITLE: &str = "Choose a folder for the new session";

/// Shows the dialog and waits for it. None if the user cancels. Dropping this closes the dialog.
/// PICK_FOLDER_CMD, a JSON array, replaces the dialog in tests: it prints the folder, or nothing.
pub async fn ask() -> Result<Option<String>, Error> {
    let command = match open_session::command_from("PICK_FOLDER_CMD")? {
        Some(command) => command,
        None => dialog()?,
    };
    let mut process = Command::new(skills::program(&command[0])?);
    process
        .args(&command[1..])
        .stdin(Stdio::null())
        .kill_on_drop(true);
    #[cfg(windows)]
    process.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    let done = process.output().await?;
    let text = String::from_utf8(done.stdout).map_err(|_| "its name cannot be read")?;
    let text = text.strip_suffix('\n').unwrap_or(&text);
    let text = text.strip_suffix('\r').unwrap_or(text);
    match done.status.code() {
        Some(0) if !text.is_empty() => Ok(Some(text.into())),
        // zenity and kdialog end with 1 after Cancel.
        Some(0 | 1) if text.is_empty() => Ok(None),
        _ => {
            let why = String::from_utf8_lossy(&done.stderr);
            let why = why.lines().map(str::trim).rfind(|line| !line.is_empty());
            Err(why.unwrap_or("the folder dialog failed").into())
        }
    }
}

/// This program itself, see show(). The dialog loads the shell extensions of other programs, and one that
/// crashes must not take the terminals of the server with it.
#[cfg(windows)]
fn dialog() -> Result<Vec<String>, Error> {
    let own = std::env::current_exe()?;
    let own = own.to_str().ok_or("this program has an unreadable name")?;
    Ok(vec![own.into(), FLAG.into()])
}

/// The one of the desktop first.
#[cfg(unix)]
fn dialog() -> Result<Vec<String>, Error> {
    let set = |name| std::env::var_os(name).is_some_and(|v| !v.is_empty());
    // Without one both programs end like after Cancel.
    if !set("DISPLAY") && !set("WAYLAND_DISPLAY") {
        return Err("the server runs without a desktop".into());
    }
    let zenity = [
        "zenity",
        "--file-selection",
        "--directory",
        "--title",
        TITLE,
    ];
    let kdialog = ["kdialog", "--title", TITLE, "--getexistingdirectory"];
    let kde = std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|v| v.contains("KDE"));
    let order: [&[&str]; 2] = if kde {
        [&kdialog, &zenity]
    } else {
        [&zenity, &kdialog]
    };
    let found = order.iter().find(|c| skills::program(c[0]).is_ok());
    let found = found.ok_or("install zenity or kdialog, then try again")?;
    Ok(found.iter().map(|part| part.to_string()).collect())
}

/// The program behind `--pick-folder`: prints the folder, or nothing after Cancel.
#[cfg(windows)]
pub fn show() -> Result<(), Error> {
    use std::io::Write;
    if let Some(dir) = explorer::pick()? {
        std::io::stdout().write_all(dir.as_bytes())?;
    }
    Ok(())
}

/// windows-sys has no COM interfaces, so the few methods used here are called by their place in the
/// table of the interface, as in ShObjIdl_core.h.
#[cfg(windows)]
mod explorer {
    use std::{ffi::c_void, io, mem::transmute_copy, ptr};

    use windows_sys::{
        Win32::{
            Foundation::{ERROR_CANCELLED, HWND, RECT},
            System::{
                Com::{
                    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance,
                    CoInitializeEx, CoTaskMemFree,
                },
                Threading::{AttachThreadInput, GetCurrentThreadId},
            },
            UI::{
                HiDpi::{
                    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
                },
                Shell::{
                    FOS_FORCEFILESYSTEM, FOS_NOCHANGEDIR, FOS_PATHMUSTEXIST, FOS_PICKFOLDERS,
                    FileOpenDialog, SIGDN_FILESYSPATH,
                },
                WindowsAndMessaging::{
                    CreateWindowExW, GetForegroundWindow, GetWindowRect, GetWindowThreadProcessId,
                    SetForegroundWindow, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
                },
            },
        },
        core::{GUID, HRESULT},
    };

    const IFILE_OPEN_DIALOG: GUID = GUID::from_u128(0xd57c7288_d4ad_4768_be02_9d969532d960);
    const RELEASE: usize = 2;
    // IFileOpenDialog
    const SHOW: usize = 3;
    const SET_OPTIONS: usize = 9;
    const SET_TITLE: usize = 17;
    const GET_RESULT: usize = 20;
    // IShellItem
    const GET_DISPLAY_NAME: usize = 5;
    const OPTIONS: u32 =
        FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST | FOS_NOCHANGEDIR;

    /// A COM object that is released at the end.
    pub(super) struct Object(*mut c_void);

    impl Drop for Object {
        fn drop(&mut self) {
            // SAFETY: Release of IUnknown; nothing uses the object after this.
            unsafe {
                self.method::<unsafe extern "system" fn(*mut c_void) -> u32>(RELEASE)(self.0)
            };
        }
    }

    impl Object {
        /// SAFETY: `F` must be the type of the method at `place` in the interface of this object.
        unsafe fn method<F>(&self, place: usize) -> F {
            const { assert!(size_of::<F>() == size_of::<*const c_void>()) };
            unsafe {
                let table = *self.0.cast::<*const *const c_void>();
                transmute_copy(&*table.add(place))
            }
        }

        /// A method that takes one value.
        pub(super) unsafe fn call<T>(&self, place: usize, value: T) -> HRESULT {
            unsafe {
                self.method::<unsafe extern "system" fn(*mut c_void, T) -> HRESULT>(place)(
                    self.0, value,
                )
            }
        }

        /// The path of an IShellItem.
        pub(super) fn path(&self) -> io::Result<String> {
            type GetDisplayName =
                unsafe extern "system" fn(*mut c_void, i32, *mut *mut u16) -> HRESULT;
            let mut text = ptr::null_mut();
            // SAFETY: on success `text` is a string that ends in 0 and that is freed here.
            unsafe {
                let get = self.method::<GetDisplayName>(GET_DISPLAY_NAME);
                done(get(self.0, SIGDN_FILESYSPATH, &raw mut text))?;
                let length = (0..).take_while(|&i| *text.add(i) != 0).count();
                let path = String::from_utf16(std::slice::from_raw_parts(text, length));
                CoTaskMemFree(text.cast());
                path.map_err(|_| io::Error::other("its name cannot be read"))
            }
        }
    }

    pub(super) fn done(result: HRESULT) -> io::Result<()> {
        if result < 0 {
            return Err(io::Error::from_raw_os_error(result));
        }
        Ok(())
    }

    /// The dialog, not shown yet. COM must run on this thread.
    pub(super) fn dialog() -> io::Result<Object> {
        let title: Vec<u16> = super::TITLE.encode_utf16().chain([0]).collect();
        let mut dialog = ptr::null_mut();
        // SAFETY: the pointers outlive the calls, and the places are those of IFileOpenDialog.
        unsafe {
            done(CoCreateInstance(
                &FileOpenDialog,
                ptr::null_mut(),
                CLSCTX_INPROC_SERVER,
                &IFILE_OPEN_DIALOG,
                &raw mut dialog,
            ))?;
            let dialog = Object(dialog);
            done(dialog.call(SET_OPTIONS, OPTIONS))?;
            done(dialog.call(SET_TITLE, title.as_ptr()))?;
            Ok(dialog)
        }
    }

    pub(super) fn start_com() -> io::Result<()> {
        // SAFETY: takes no pointers.
        done(unsafe { CoInitializeEx(ptr::null(), COINIT_APARTMENTTHREADED as u32) })
    }

    pub fn pick() -> io::Result<Option<String>> {
        // SAFETY: takes no pointers. Without it Windows only stretches the dialog, so it looks blurred.
        unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        start_com()?;
        let dialog = dialog()?;
        let mut item = ptr::null_mut();
        // SAFETY: the places are those of IFileOpenDialog, and `item` outlives the call.
        unsafe {
            let shown = dialog.call(SHOW, owner());
            // HRESULT_FROM_WIN32(ERROR_CANCELLED)
            if shown as u32 == 0x8007_0000 | ERROR_CANCELLED {
                return Ok(None);
            }
            done(shown)?;
            done(dialog.call(GET_RESULT, &raw mut item))?;
        }
        Object(item).path().map(Some)
    }

    /// An empty window in the middle of the one in use, which is the page. Windows does not let a program
    /// in the background come to the front by itself. This window stays on top, and so does the dialog
    /// that belongs to it. It gets the keyboard through the thread of the window in use.
    fn owner() -> HWND {
        let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
        let mut place = RECT::default();
        // SAFETY: the class name ends in 0, `place` outlives the call, and a missing window only makes calls fail.
        unsafe {
            let front = GetForegroundWindow();
            GetWindowRect(front, &raw mut place);
            let owner = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                class.as_ptr(),
                ptr::null(),
                WS_POPUP | WS_VISIBLE,
                i32::midpoint(place.left, place.right),
                i32::midpoint(place.top, place.bottom),
                0,
                0,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null(),
            );
            let (own, other) = (
                GetCurrentThreadId(),
                GetWindowThreadProcessId(front, ptr::null_mut()),
            );
            let joined = AttachThreadInput(own, other, 1) != 0;
            SetForegroundWindow(owner);
            if joined {
                AttachThreadInput(own, other, 0);
            }
            owner
        }
    }

    /// All but Show, so no window opens.
    #[cfg(test)]
    #[test]
    fn the_places_in_the_tables_are_right() {
        use windows_sys::Win32::UI::Shell::SHCreateItemFromParsingName;
        const GET_OPTIONS: usize = 10;
        const SET_FOLDER: usize = 12;
        const GET_FOLDER: usize = 13;
        const ISHELL_ITEM: GUID = GUID::from_u128(0x43826d1e_e718_42ee_bc55_a1e261c37bfe);
        start_com().unwrap();
        let dialog = dialog().unwrap();
        let dir = std::env::var("SystemRoot").unwrap() + r"\System32";
        let wide: Vec<u16> = dir.encode_utf16().chain([0]).collect();
        let (mut options, mut item, mut found, mut result) = (
            0u32,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut::<c_void>(),
        );
        // SAFETY: as in dialog() and pick().
        unsafe {
            done(dialog.call(GET_OPTIONS, &raw mut options)).unwrap();
            assert_eq!(options & OPTIONS, OPTIONS);
            done(SHCreateItemFromParsingName(
                wide.as_ptr(),
                ptr::null_mut(),
                &ISHELL_ITEM,
                &raw mut item,
            ))
            .unwrap();
            let item = Object(item);
            assert_eq!(item.path().unwrap().to_lowercase(), dir.to_lowercase());
            done(dialog.call(SET_FOLDER, item.0)).unwrap();
            done(dialog.call(GET_FOLDER, &raw mut found)).unwrap();
            let found = Object(found);
            assert_eq!(found.path().unwrap().to_lowercase(), dir.to_lowercase());
            // Nothing was chosen yet.
            assert!(dialog.call(GET_RESULT, &raw mut result) < 0 && result.is_null());
        }
    }
}

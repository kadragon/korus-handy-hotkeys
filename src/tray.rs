use crate::{config::Mapping, keyboard};
use std::cell::RefCell;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyWindow, GetCursorPos,
    IDI_APPLICATION, LoadIconW, MB_ICONERROR, MB_OK, MESSAGEBOX_STYLE, MF_CHECKED, MF_STRING,
    MessageBoxW, PostMessageW, PostQuitMessage, RegisterClassW, RegisterWindowMessageW,
    SetForegroundWindow, SetTimer, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu,
    WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_CLOSE, WM_CONTEXTMENU, WM_DESTROY, WM_LBUTTONUP,
    WM_NULL, WM_RBUTTONUP, WM_TIMER, WNDCLASSW,
};
use windows::core::{Error, HSTRING, Owned, PCWSTR, Result, w};
use winreg::{
    RegKey,
    enums::{HKEY_CURRENT_USER, KEY_READ, KEY_WRITE},
};

const TITLE: PCWSTR = w!("KORUS Handy Hotkeys");
const WINDOW_CLASS: PCWSTR = w!("KorusHandyHotkeysTray");
const ICON_MESSAGE: u32 = WM_APP + 1;
const CONFIG_TIMER: usize = 1;
const PAUSE: usize = 1;
const SHORTCUTS: usize = 2;
const SIGN_IN: usize = 3;
const ABOUT: usize = 4;
const EXIT: usize = 5;
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_VALUE: &str = "KorusHandyHotkeys";

thread_local! {
    static TRAY: RefCell<Option<Tray>> = const { RefCell::new(None) };
}

struct Tray {
    icon: NOTIFYICONDATAW,
    taskbar_created: u32,
    config_file: PathBuf,
    last_read: Option<String>,
    mapping: Mapping,
    paused: bool,
    config_error: bool,
}

/// Starts the per-user notification-area application.
pub fn run_tray() -> Result<()> {
    let root = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "LOCALAPPDATA is missing"))?
        .join("KorusHandyHotkeys");
    fs::create_dir_all(&root)?;
    let Some(_instance) = lock_instance(&root.join("instance.lock"))? else {
        return Ok(());
    };
    let config_file = root.join("shortcuts.toml");
    match OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&config_file)
    {
        Ok(mut file) => file.write_all(
            toml::to_string(&Mapping::default())
                .expect("default mapping serializes")
                .as_bytes(),
        )?,
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error.into()),
    }
    let instance = HINSTANCE(unsafe { GetModuleHandleW(None)? }.0);
    let class = WNDCLASSW {
        hInstance: instance,
        lpszClassName: WINDOW_CLASS,
        lpfnWndProc: Some(window_proc),
        ..Default::default()
    };
    if unsafe { RegisterClassW(&class) } == 0 {
        return Err(Error::from_thread());
    }
    let hwnd = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            WINDOW_CLASS,
            TITLE,
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance),
            None,
        )?
    };
    let mut tray = Tray::new(hwnd, config_file)?;
    tray.reload();
    let listener = keyboard::install(tray.mapping.active(tray.paused))?;
    if !unsafe { Shell_NotifyIconW(NIM_ADD, &tray.icon) }.as_bool() {
        return Err(Error::from_thread());
    }
    if unsafe { SetTimer(Some(hwnd), CONFIG_TIMER, 1_000, None) } == 0 {
        let error = Error::from_thread();
        let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &tray.icon) };
        return Err(error);
    }
    TRAY.set(Some(tray));
    let result = keyboard::message_loop();
    drop(listener);
    if let Some(tray) = TRAY.take() {
        let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &tray.icon) };
    }
    let _ = unsafe { DestroyWindow(hwnd) };
    result
}

fn lock_instance(path: &Path) -> io::Result<Option<File>> {
    match OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(0)
        .open(path)
    {
        Ok(lock) => Ok(Some(lock)),
        Err(error) if error.raw_os_error() == Some(32) => Ok(None),
        Err(error) => Err(error),
    }
}

impl Tray {
    fn new(hwnd: HWND, config_file: PathBuf) -> Result<Self> {
        let mut icon = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 1,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: ICON_MESSAGE,
            hIcon: unsafe { LoadIconW(None, IDI_APPLICATION)? },
            ..Default::default()
        };
        for (dst, src) in icon
            .szTip
            .iter_mut()
            .zip("KORUS Handy Hotkeys".encode_utf16())
        {
            *dst = src;
        }
        Ok(Self {
            icon,
            taskbar_created: unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) },
            config_file,
            last_read: None,
            mapping: Mapping::default(),
            paused: false,
            config_error: false,
        })
    }

    fn reload(&mut self) {
        match fs::read_to_string(&self.config_file) {
            Ok(text) if self.last_read.as_ref() != Some(&text) => {
                self.config_error = self.mapping.apply(&text).is_err();
                self.last_read = Some(text);
                keyboard::set_binding(self.mapping.active(self.paused));
            }
            Ok(_) => {}
            Err(_) => {
                self.last_read = None;
                self.config_error = true;
            }
        }
    }

    fn show_menu(&mut self) -> Result<()> {
        self.reload();
        let sign_in = has_login_entry()?;
        let menu = unsafe { Owned::new(CreatePopupMenu()?) };
        unsafe {
            AppendMenuW(
                *menu,
                MF_STRING,
                PAUSE,
                if self.paused {
                    w!("Resume")
                } else {
                    w!("Pause")
                },
            )?;
            AppendMenuW(*menu, MF_STRING, SHORTCUTS, w!("Current shortcuts"))?;
            let flags = if sign_in {
                MF_STRING | MF_CHECKED
            } else {
                MF_STRING
            };
            AppendMenuW(*menu, flags, SIGN_IN, w!("Launch at sign-in"))?;
            AppendMenuW(*menu, MF_STRING, ABOUT, w!("About"))?;
            AppendMenuW(*menu, MF_STRING, EXIT, w!("Exit"))?;
        }
        let hwnd = self.icon.hWnd;
        let mut point = POINT::default();
        unsafe { GetCursorPos(&mut point)? };
        let _ = unsafe { SetForegroundWindow(hwnd) };
        let selected = unsafe {
            TrackPopupMenu(
                *menu,
                TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
                point.x,
                point.y,
                None,
                hwnd,
                None,
            )
            .0 as usize
        };
        unsafe { PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0))? };
        match selected {
            PAUSE => {
                self.paused = !self.paused;
                keyboard::set_binding(self.mapping.active(self.paused));
            }
            SHORTCUTS => {
                let binding = self.mapping.active(self.paused).map(String::from);
                let status =
                    binding
                        .as_deref()
                        .unwrap_or(if self.paused { "Paused" } else { "Disabled" });
                let note = if self.config_error {
                    "\nInvalid configuration. The last valid mapping is retained."
                } else {
                    ""
                };
                self.message(
                    &format!(
                        "Document information  {status}{note}\n\n{}",
                        self.config_file.display()
                    ),
                    MB_OK,
                );
            }
            SIGN_IN => set_login_entry(!sign_in)?,
            ABOUT => self.message(
                concat!("KORUS Handy Hotkeys ", env!("CARGO_PKG_VERSION")),
                MB_OK,
            ),
            EXIT => unsafe { PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0))? },
            _ => {}
        }
        Ok(())
    }

    fn message(&self, text: &str, style: MESSAGEBOX_STYLE) {
        unsafe { MessageBoxW(Some(self.icon.hWnd), &HSTRING::from(text), TITLE, style) };
    }
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, word: WPARAM, long: LPARAM) -> LRESULT {
    if msg == WM_DESTROY || msg == WM_CLOSE {
        unsafe { PostQuitMessage(0) };
        return LRESULT(0);
    }
    TRAY.with(|slot| {
        if let Ok(mut tray) = slot.try_borrow_mut()
            && let Some(tray) = tray.as_mut()
        {
            if msg == WM_TIMER && word.0 == CONFIG_TIMER {
                tray.reload();
                return LRESULT(0);
            }
            if msg == tray.taskbar_created && tray.taskbar_created != 0 {
                let _ = unsafe { Shell_NotifyIconW(NIM_ADD, &tray.icon) };
                return LRESULT(0);
            }
            if msg == ICON_MESSAGE
                && matches!(long.0 as u32, WM_LBUTTONUP | WM_RBUTTONUP | WM_CONTEXTMENU)
            {
                if let Err(error) = tray.show_menu() {
                    tray.message(&error.to_string(), MB_ICONERROR);
                }
                return LRESULT(0);
            }
        }
        unsafe { DefWindowProcW(hwnd, msg, word, long) }
    })
}

fn has_login_entry() -> io::Result<bool> {
    let hive = RegKey::predef(HKEY_CURRENT_USER);
    match hive
        .open_subkey_with_flags(RUN_KEY, KEY_READ)
        .and_then(|key| key.get_value::<String, _>(RUN_VALUE))
    {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

fn set_login_entry(enabled: bool) -> io::Result<()> {
    let hive = RegKey::predef(HKEY_CURRENT_USER);
    let (key, _) = hive.create_subkey_with_flags(RUN_KEY, KEY_WRITE)?;
    write_login_entry(&key, enabled, &std::env::current_exe()?)
}

fn write_login_entry(key: &RegKey, enabled: bool, executable: &Path) -> io::Result<()> {
    if enabled {
        let command = format!("\"{}\"", executable.display());
        if command.encode_utf16().count() > 260 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "The executable path is too long for a sign-in entry",
            ));
        }
        return key.set_value(RUN_VALUE, &command);
    }
    match key.delete_value(RUN_VALUE) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sign_in_is_opt_in_and_round_trips_in_an_isolated_registry_key() {
        let hive = RegKey::predef(HKEY_CURRENT_USER);
        let path = format!("Software\\KorusHandyHotkeys-Test-{}", std::process::id());
        let (key, _) = hive.create_subkey(&path).unwrap();
        let exe = Path::new(r"C:\Program Files\Handy Hotkeys\hotkeys.exe");
        assert!(key.get_value::<String, _>(RUN_VALUE).is_err());
        write_login_entry(&key, true, exe).unwrap();
        assert_eq!(
            hive.open_subkey(&path)
                .unwrap()
                .get_value::<String, _>(RUN_VALUE)
                .unwrap(),
            r#""C:\Program Files\Handy Hotkeys\hotkeys.exe""#
        );
        write_login_entry(&key, false, exe).unwrap();
        assert!(key.get_value::<String, _>(RUN_VALUE).is_err());
        drop(key);
        hive.delete_subkey(&path).unwrap();
    }
}

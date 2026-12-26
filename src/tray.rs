use crate::{
    ActionId,
    config::Mapping,
    keyboard, settings,
    tips::TipWindows,
    updates::{ExitReason, Updates},
    windows::belongs_to_foreground,
};
use std::cell::{Cell, RefCell};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
    Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyWindow,
    EVENT_OBJECT_FOCUS, EVENT_SYSTEM_DIALOGSTART, EVENT_SYSTEM_FOREGROUND, GetCursorPos,
    GetLastActivePopup, GetSystemMetrics, HICON, IDI_APPLICATION, IMAGE_ICON, LR_DEFAULTCOLOR,
    LoadIconW, LoadImageW, MB_ICONERROR, MB_OK, MESSAGEBOX_STYLE, MF_CHECKED, MF_GRAYED, MF_STRING,
    MessageBoxW, PostMessageW, PostQuitMessage, RegisterClassW, RegisterWindowMessageW,
    SM_CXSMICON, SM_CYSMICON, SM_SHUTTINGDOWN, SetForegroundWindow, SetTimer, TPM_NONOTIFY,
    TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu, WINDOW_EX_STYLE, WINDOW_STYLE,
    WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WM_APP, WM_CLOSE, WM_COMMAND, WM_CONTEXTMENU,
    WM_DESTROY, WM_ENDSESSION, WM_LBUTTONUP, WM_NULL, WM_QUERYENDSESSION, WM_RBUTTONUP, WM_TIMER,
    WNDCLASSW,
};
use windows::core::{Error, HSTRING, Owned, PCWSTR, Result, w};
use winreg::{
    RegKey,
    enums::{HKEY_CURRENT_USER, KEY_READ, KEY_WRITE},
};

const TITLE: PCWSTR = w!("KORUS Handy Hotkeys");
/// The icon resource embedded by build.rs (assets/app.rc).
pub(crate) const APP_ICON: PCWSTR = PCWSTR(1 as _);
const WINDOW_CLASS: PCWSTR = w!("KorusHandyHotkeysTray");
const ICON_MESSAGE: u32 = WM_APP + 1;
const CONFIG_TIMER: usize = 1;
const TIPS_TIMER: usize = 2;
const UPDATES_TIMER: usize = 3;
const UPDATE_INTERVAL_MS: u32 = 24 * 60 * 60 * 1_000;
const PAUSE: usize = 1;
const SHORTCUTS: usize = 2;
const SIGN_IN: usize = 3;
const ABOUT: usize = 4;
const EXIT: usize = 5;
const SETTINGS: usize = 6;
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_VALUE: &str = "KorusHandyHotkeys";

thread_local! {
    static TRAY: RefCell<Option<Tray>> = const { RefCell::new(None) };
    static TASKBAR_CREATED: Cell<u32> = const { Cell::new(0) };
    static RECREATE_ICON: Cell<bool> = const { Cell::new(false) };
    static MENU_OPEN: Cell<bool> = const { Cell::new(false) };
    static EXIT_REASON: Cell<ExitReason> = const { Cell::new(ExitReason::Other) };
    static SESSION_ENDING: Cell<bool> = const { Cell::new(false) };
}

struct Tray {
    icon: NOTIFYICONDATAW,
    keyboard: keyboard::KeyboardListener,
    tips: TipWindows,
    updates: Updates,
    icon_present: bool,
    config_file: PathBuf,
    last_read: Option<String>,
    mapping: Mapping,
    has_valid_mapping: bool,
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
    let hwnd = create_tray_window()?;
    let mut tray = Tray::new(hwnd, config_file, &root)?;
    tray.reload();
    tray.register_icon();
    if unsafe { SetTimer(Some(hwnd), CONFIG_TIMER, 1_000, None) } == 0
        || unsafe { SetTimer(Some(hwnd), TIPS_TIMER, 30, None) } == 0
        || unsafe { SetTimer(Some(hwnd), UPDATES_TIMER, UPDATE_INTERVAL_MS, None) } == 0
    {
        let error = Error::from_thread();
        let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &tray.icon) };
        return Err(error);
    }
    tray.updates.check();
    TRAY.set(Some(tray));
    let _events = [
        EVENT_SYSTEM_FOREGROUND,
        EVENT_OBJECT_FOCUS,
        EVENT_SYSTEM_DIALOGSTART,
    ]
    .map(FocusHook::install);
    let result = keyboard::message_loop();
    let exit = EXIT_REASON.replace(ExitReason::Other);
    let updates = TRAY.take().map(|tray| {
        if tray.icon_present {
            let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &tray.icon) };
        }
        tray.updates
    });
    let update_failed = result.is_ok()
        && unsafe { GetSystemMetrics(SM_SHUTTINGDOWN) } == 0
        && updates.is_some_and(|updates| updates.on_exit(exit).is_err());
    finish_tray_window(hwnd, update_failed);
    result
}

fn create_tray_window() -> Result<HWND> {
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
    unsafe {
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
        )
    }
}

fn finish_tray_window(hwnd: HWND, update_failed: bool) {
    if update_failed {
        message(hwnd, "준비된 업데이트를 시작할 수 없습니다.", MB_ICONERROR);
    }
    let _ = unsafe { DestroyWindow(hwnd) };
}

struct FocusHook(HWINEVENTHOOK);

impl FocusHook {
    fn install(event: u32) -> Self {
        Self(unsafe {
            SetWinEventHook(
                event,
                event,
                None,
                Some(focus_changed),
                0,
                0,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            )
        })
    }
}

impl Drop for FocusHook {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            let _ = unsafe { UnhookWinEvent(self.0) };
        }
    }
}

unsafe extern "system" fn focus_changed(
    _: HWINEVENTHOOK,
    event: u32,
    window: HWND,
    _: i32,
    _: i32,
    _: u32,
    _: u32,
) {
    if event != EVENT_SYSTEM_FOREGROUND && !belongs_to_foreground(window) {
        return;
    }
    TRAY.with(|slot| {
        if let Ok(mut state) = slot.try_borrow_mut()
            && let Some(tray) = state.as_mut()
        {
            tray.keyboard.invalidate_context();
            tray.tips.clear();
        }
    });
}

fn tray_icon() -> Result<HICON> {
    let instance = HINSTANCE(unsafe { GetModuleHandleW(None)? }.0);
    let size = |metric| unsafe { GetSystemMetrics(metric) };
    match unsafe {
        LoadImageW(
            Some(instance),
            APP_ICON,
            IMAGE_ICON,
            size(SM_CXSMICON),
            size(SM_CYSMICON),
            LR_DEFAULTCOLOR,
        )
    } {
        Ok(icon) => Ok(HICON(icon.0)),
        // Builds without the resource compiler (non-MSVC) carry no icon resource.
        Err(_) => unsafe { LoadIconW(None, IDI_APPLICATION) },
    }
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
    fn new(hwnd: HWND, config_file: PathBuf, root: &Path) -> Result<Self> {
        let mut icon = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 1,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: ICON_MESSAGE,
            hIcon: tray_icon()?,
            ..Default::default()
        };
        for (dst, src) in icon
            .szTip
            .iter_mut()
            .zip("KORUS Handy Hotkeys".encode_utf16())
        {
            *dst = src;
        }
        TASKBAR_CREATED.set(unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) });
        Ok(Self {
            icon,
            keyboard: keyboard::KeyboardListener::start()?,
            tips: TipWindows::default(),
            updates: Updates::new(root),
            icon_present: false,
            config_file,
            last_read: None,
            mapping: Mapping::default(),
            has_valid_mapping: false,
            paused: false,
            config_error: false,
        })
    }

    fn reload(&mut self) {
        match fs::read_to_string(&self.config_file) {
            Ok(text) if self.last_read.as_ref() != Some(&text) => {
                if let Ok(mapping) = Mapping::parse(&text) {
                    self.apply_settings(text, mapping);
                } else {
                    self.config_error = true;
                    self.last_read = Some(text);
                }
            }
            Ok(_) => {}
            Err(_) => {
                self.last_read = None;
                self.config_error = true;
            }
        }
    }

    fn apply_settings(&mut self, text: String, mapping: Mapping) {
        self.mapping = mapping;
        self.last_read = Some(text);
        self.has_valid_mapping = true;
        self.config_error = false;
        self.update_binding();
    }

    fn update_binding(&self) {
        let active = !self.paused && self.icon_present && self.has_valid_mapping;
        self.keyboard.set_bindings(active.then_some(&self.mapping));
    }

    fn register_icon(&mut self) {
        self.icon_present = unsafe { Shell_NotifyIconW(NIM_MODIFY, &self.icon) }.as_bool()
            || unsafe { Shell_NotifyIconW(NIM_ADD, &self.icon) }.as_bool();
        self.update_binding();
    }

    fn shortcut_text(&self) -> String {
        let mut lines = Vec::new();
        if self.paused {
            lines.push("일시 중지됨".into());
        }
        if self.config_error {
            lines.push(config_error_text(self.has_valid_mapping).into());
        }
        if self.has_valid_mapping {
            for &action in ActionId::ALL {
                let binding = self.mapping.binding(action);
                if let Some(key) = binding.key {
                    let status = if binding.enabled {
                        ""
                    } else {
                        " (사용 안 함)"
                    };
                    let warning = if action.may_take_effect_immediately() {
                        " (바로 실행될 수 있음)"
                    } else {
                        ""
                    };
                    lines.push(format!(
                        "{}  {}{status}{warning}",
                        action.label(),
                        String::from(key)
                    ));
                }
            }
        }
        if lines.is_empty() {
            lines.push("지정된 단축키가 없습니다.".into());
        }
        format!("{}\n\n{}", lines.join("\n"), self.config_file.display())
    }
}

fn config_error_text(has_valid_mapping: bool) -> &'static str {
    if has_valid_mapping {
        "설정 파일이 올바르지 않습니다. 마지막으로 정상이던 설정을 계속 사용합니다."
    } else {
        "설정 파일을 불러올 수 없어 단축키를 사용할 수 없습니다."
    }
}

fn show_menu(hwnd: HWND) -> Result<()> {
    let paused = TRAY.with_borrow(|slot| slot.as_ref().is_some_and(|tray| tray.paused));
    let sign_in = has_login_entry().ok();
    let menu = unsafe { Owned::new(CreatePopupMenu()?) };
    unsafe {
        AppendMenuW(
            *menu,
            MF_STRING,
            PAUSE,
            if paused {
                w!("다시 시작")
            } else {
                w!("일시 중지")
            },
        )?;
        AppendMenuW(*menu, MF_STRING, SHORTCUTS, w!("현재 단축키"))?;
        AppendMenuW(*menu, MF_STRING, SETTINGS, w!("단축키 설정"))?;
        let flags = match sign_in {
            Some(true) => MF_STRING | MF_CHECKED,
            Some(false) => MF_STRING,
            None => MF_STRING | MF_GRAYED,
        };
        AppendMenuW(*menu, flags, SIGN_IN, w!("로그인할 때 자동 실행"))?;
        AppendMenuW(*menu, MF_STRING, ABOUT, w!("프로그램 정보"))?;
        AppendMenuW(*menu, MF_STRING, EXIT, w!("종료"))?;
    }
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
            TRAY.with_borrow_mut(|slot| {
                if let Some(tray) = slot {
                    tray.paused = !tray.paused;
                    tray.update_binding();
                }
            });
        }
        SHORTCUTS => {
            let text = TRAY.with_borrow(|slot| slot.as_ref().map(Tray::shortcut_text));
            if let Some(text) = text {
                message(hwnd, &text, MB_OK);
            }
        }
        SETTINGS => open_settings(hwnd)?,
        SIGN_IN if let Some(sign_in) = sign_in => set_login_entry(!sign_in)?,
        ABOUT => {
            if let Some(text) =
                TRAY.with_borrow(|slot| slot.as_ref().map(|tray| about_text(&tray.updates)))
            {
                message(hwnd, &text, MB_OK);
            }
        }
        EXIT => {
            if !SESSION_ENDING.get() {
                EXIT_REASON.set(ExitReason::TrayExit);
            }
            unsafe { PostQuitMessage(0) };
        }
        _ => {}
    }
    Ok(())
}

fn open_settings(hwnd: HWND) -> Result<()> {
    let snapshot = TRAY.with_borrow(|slot| {
        slot.as_ref()
            .map(|tray| (tray.config_file.clone(), tray.mapping.clone()))
    });
    if let Some((path, mapping)) = snapshot {
        settings::open(hwnd, path, mapping)?;
    }
    Ok(())
}

pub(crate) fn applied_mapping() -> Mapping {
    TRAY.with_borrow(|slot| {
        let tray = slot.as_ref().expect("open tray");
        if tray.has_valid_mapping {
            tray.mapping.clone()
        } else {
            Mapping::empty()
        }
    })
}

pub(crate) fn apply_settings(text: String, mapping: Mapping) {
    TRAY.with_borrow_mut(|slot| {
        if let Some(tray) = slot {
            tray.apply_settings(text, mapping);
        }
    });
}

fn message(hwnd: HWND, text: &str, style: MESSAGEBOX_STYLE) {
    unsafe { MessageBoxW(Some(hwnd), &HSTRING::from(text), TITLE, style) };
}

fn about_text(updates: &Updates) -> String {
    format!(
        "KORUS Handy Hotkeys 버전 {}\n\n{}",
        env!("CARGO_PKG_VERSION"),
        updates.status()
    )
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, word: WPARAM, long: LPARAM) -> LRESULT {
    if msg == WM_QUERYENDSESSION {
        EXIT_REASON.set(ExitReason::Other);
        SESSION_ENDING.set(true);
        return LRESULT(1);
    }
    if msg == WM_ENDSESSION || msg == WM_DESTROY || msg == WM_CLOSE {
        EXIT_REASON.set(ExitReason::Other);
        if msg == WM_ENDSESSION && word.0 == 0 {
            SESSION_ENDING.set(false);
            return LRESULT(0);
        }
        unsafe { PostQuitMessage(0) };
        return LRESULT(0);
    }
    if msg != 0 && msg == TASKBAR_CREATED.get() {
        RECREATE_ICON.set(true);
        return LRESULT(0);
    }
    if msg == WM_TIMER && word.0 == TIPS_TIMER {
        TRAY.with(|slot| {
            if let Ok(mut state) = slot.try_borrow_mut()
                && let Some(tray) = state.as_mut()
            {
                tray.keyboard.sync_tips(hwnd, &mut tray.tips);
            }
        });
        return LRESULT(0);
    }
    if msg == WM_COMMAND && word.0 & 0xffff == SETTINGS {
        if !MENU_OPEN.replace(true) {
            if let Err(error) = open_settings(hwnd) {
                message(hwnd, &error.to_string(), MB_ICONERROR);
            }
            MENU_OPEN.set(false);
        }
        return LRESULT(0);
    }
    if msg == ICON_MESSAGE && matches!(long.0 as u32, WM_LBUTTONUP | WM_RBUTTONUP | WM_CONTEXTMENU)
    {
        if MENU_OPEN.replace(true) {
            let popup = unsafe { GetLastActivePopup(hwnd) };
            if popup != hwnd && !popup.is_invalid() {
                let _ = unsafe { SetForegroundWindow(popup) };
            }
        } else {
            if let Err(error) = show_menu(hwnd) {
                message(hwnd, &error.to_string(), MB_ICONERROR);
            }
            MENU_OPEN.set(false);
        }
        return LRESULT(0);
    }
    if msg == WM_TIMER && word.0 == CONFIG_TIMER {
        TRAY.with(|slot| {
            if let Ok(mut state) = slot.try_borrow_mut()
                && let Some(tray) = state.as_mut()
            {
                tray.reload();
                if RECREATE_ICON.replace(false) || !tray.icon_present {
                    tray.register_icon();
                }
            }
        });
        return LRESULT(0);
    }
    if msg == WM_TIMER && word.0 == UPDATES_TIMER {
        TRAY.with(|slot| {
            if let Ok(state) = slot.try_borrow()
                && let Some(tray) = state.as_ref()
            {
                tray.updates.check();
            }
        });
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(hwnd, msg, word, long) }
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
                "실행 파일 경로가 너무 길어 자동 실행에 등록할 수 없습니다.",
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
    fn invalid_startup_has_no_previous_shortcuts() {
        assert!(config_error_text(false).contains("단축키를 사용할 수 없습니다"));
        assert!(config_error_text(true).contains("계속 사용합니다"));
    }

    #[test]
    fn system_shutdown_and_window_close_cannot_keep_tray_exit_intent() {
        std::thread::spawn(|| {
            let window = HWND::default();
            EXIT_REASON.set(ExitReason::TrayExit);
            assert_eq!(
                unsafe { window_proc(window, WM_QUERYENDSESSION, WPARAM(0), LPARAM(0)) }.0,
                1
            );
            assert!(SESSION_ENDING.get());
            assert!(EXIT_REASON.get() == ExitReason::Other);
            unsafe { window_proc(window, WM_ENDSESSION, WPARAM(0), LPARAM(0)) };
            assert!(!SESSION_ENDING.get());
            EXIT_REASON.set(ExitReason::TrayExit);
            unsafe { window_proc(window, WM_CLOSE, WPARAM(0), LPARAM(0)) };
            assert!(EXIT_REASON.get() == ExitReason::Other);
        })
        .join()
        .unwrap();
    }

    #[test]
    #[ignore = "opens a synthetic About window; run on a private desktop"]
    fn shows_disabled_local_build_about_dialog() {
        let temporary = tempfile::tempdir().unwrap();
        let updates = Updates::new(temporary.path());
        let text = about_text(&updates);
        assert!(text.contains("로컬 빌드라서 자동 업데이트를 사용하지 않습니다."));
        message(HWND::default(), &text, MB_OK);
    }

    #[test]
    #[ignore = "opens a synthetic update failure dialog; run on a private desktop"]
    fn exit_failure_dialog_remains_open_after_message_loop() {
        let hwnd = create_tray_window().unwrap();
        unsafe { PostQuitMessage(0) };
        keyboard::message_loop().unwrap();
        finish_tray_window(hwnd, true);
    }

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

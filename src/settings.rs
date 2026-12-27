use crate::{
    ActionId,
    config::{AltLetter, Binding, Mapping},
    tips::DpiContext,
    tray::{APP_ICON, apply_settings, last_valid_mapping},
};
use std::cell::{Cell, RefCell};
use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::windows::ffi::OsStringExt;
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, COLOR_WINDOW, CreateFontW,
    CreateSolidBrush, DEFAULT_CHARSET, DeleteObject, EndPaint, FW_BOLD, FW_NORMAL, FillRect,
    GetMonitorInfoW, GetSysColorBrush, HBRUSH, HDC, HFONT, HMONITOR, MONITOR_DEFAULTTONEAREST,
    MONITORINFO, MonitorFromPoint, MonitorFromRect, OUT_DEFAULT_PRECIS, PAINTSTRUCT, SetBkMode,
    SetTextColor, TRANSPARENT,
};
use windows::Win32::Storage::FileSystem::{FILE_SHARE_DELETE, FILE_SHARE_READ};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::Dialogs::{
    CommDlgExtendedError, GetOpenFileNameW, GetSaveFileNameW, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR,
    OFN_OVERWRITEPROMPT, OFN_PATHMUSTEXIST, OPENFILENAMEW,
};
use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow};
use windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;
use windows::Win32::UI::WindowsAndMessaging::{
    BM_GETCHECK, BM_SETCHECK, BS_AUTOCHECKBOX, CB_ADDSTRING, CB_GETCURSEL, CB_SETCURSEL,
    CBN_SELCHANGE, CBS_DROPDOWNLIST, CreateWindowExW, DefWindowProcW, DestroyWindow,
    DispatchMessageW, ES_MULTILINE, ES_READONLY, GetClientRect, GetCursorPos, GetDlgCtrlID,
    GetDlgItem, GetMessageW, GetWindowTextW, HMENU, IDYES, IsDialogMessageW, IsWindow, LoadIconW,
    MB_DEFBUTTON2, MB_ICONWARNING, MB_YESNO, MSG, MessageBoxW, PostQuitMessage, RegisterClassW,
    SW_SHOW, SWP_NOACTIVATE, SWP_NOZORDER, SendMessageW, SetWindowPos, SetWindowTextW, ShowWindow,
    TranslateMessage, WINDOW_EX_STYLE, WINDOW_STYLE, WM_CLOSE, WM_COMMAND, WM_CTLCOLORBTN,
    WM_CTLCOLORSTATIC, WM_DPICHANGED, WM_KEYDOWN, WM_PAINT, WM_SETFONT, WNDCLASSW, WS_CAPTION,
    WS_CHILD, WS_EX_CLIENTEDGE, WS_POPUP, WS_SYSMENU, WS_TABSTOP, WS_VISIBLE, WS_VSCROLL,
};
use windows::core::{Error, HSTRING, PCWSTR, PWSTR, Result, w};

const CLASS: PCWSTR = w!("KorusHandyHotkeysSettings");
const APPLY: usize = 101;
const RESET: usize = 102;
const IMPORT: usize = 103;
const EXPORT: usize = 104;
const CLOSE: usize = 105;
const BINDING: usize = 106;
const ENABLED: usize = 107;
const STATUS: usize = 108;
const ACTION: usize = 109;
const HEADING: usize = 110;
const SUBTITLE: usize = 111;
const ACTION_LABEL: usize = 112;
const BINDING_LABEL: usize = 113;
const HINT: usize = 114;
const WARNING: usize = 115;
const NOTE: usize = 116;

// Layout in 96-DPI pixels; scaled by the window's monitor DPI.
const WIDTH: i32 = 520;
const HEIGHT: i32 = 472;
const FOOTER: i32 = 64;
const FONT: &str = "맑은 고딕";
const SS_CENTERIMAGE: WINDOW_STYLE = WINDOW_STYLE(0x200);
const ES_AUTOHSCROLL: WINDOW_STYLE = WINDOW_STYLE(0x80);

struct Control {
    id: usize,
    class: PCWSTR,
    text: PCWSTR,
    bounds: [i32; 4],
    style: WINDOW_STYLE,
}

const fn control(
    id: usize,
    class: PCWSTR,
    text: PCWSTR,
    bounds: [i32; 4],
    style: WINDOW_STYLE,
) -> Control {
    Control {
        id,
        class,
        text,
        bounds,
        style,
    }
}

const BUTTON_TOP: i32 = HEIGHT - FOOTER + 16;
const CONTROLS: [Control; 16] = [
    control(
        HEADING,
        w!("STATIC"),
        w!("단축키 설정"),
        [24, 18, 472, 32],
        WINDOW_STYLE(0),
    ),
    control(
        SUBTITLE,
        w!("STATIC"),
        w!("HANDY 문서 창에서 Alt+영문자로 실행할 기능을 지정합니다."),
        [24, 52, 472, 20],
        WINDOW_STYLE(0),
    ),
    control(
        ACTION_LABEL,
        w!("STATIC"),
        w!("기능"),
        [24, 92, 80, 28],
        SS_CENTERIMAGE,
    ),
    control(
        ACTION,
        w!("COMBOBOX"),
        w!(""),
        [112, 92, 384, 320],
        WINDOW_STYLE(WS_TABSTOP.0 | WS_VSCROLL.0 | CBS_DROPDOWNLIST as u32),
    ),
    control(
        BINDING_LABEL,
        w!("STATIC"),
        w!("단축키"),
        [24, 134, 80, 28],
        SS_CENTERIMAGE,
    ),
    control(
        BINDING,
        w!("EDIT"),
        w!(""),
        [112, 134, 140, 28],
        WINDOW_STYLE(WS_TABSTOP.0 | ES_AUTOHSCROLL.0),
    ),
    control(
        ENABLED,
        w!("BUTTON"),
        w!("사용"),
        [272, 137, 150, 22],
        WINDOW_STYLE(WS_TABSTOP.0 | BS_AUTOCHECKBOX as u32),
    ),
    control(
        HINT,
        w!("STATIC"),
        w!("예: Alt+I  (Alt+A부터 Alt+Z까지, 비워 두면 지정하지 않음)"),
        [112, 166, 384, 20],
        WINDOW_STYLE(0),
    ),
    control(
        WARNING,
        w!("STATIC"),
        w!(""),
        [24, 198, 472, 40],
        WINDOW_STYLE(0),
    ),
    control(
        NOTE,
        w!("STATIC"),
        w!(
            "다른 기능을 선택하기 전에 [적용]을 누르세요. [적용]·[초기화]·[가져오기]는 shortcuts.toml 파일에 바로 저장됩니다."
        ),
        [24, 238, 472, 40],
        WINDOW_STYLE(0),
    ),
    control(
        STATUS,
        w!("EDIT"),
        w!(""),
        [24, 280, 472, 124],
        WINDOW_STYLE(WS_TABSTOP.0 | WS_VSCROLL.0 | ES_MULTILINE as u32 | ES_READONLY as u32),
    ),
    control(
        IMPORT,
        w!("BUTTON"),
        w!("가져오기"),
        [24, BUTTON_TOP, 88, 32],
        WS_TABSTOP,
    ),
    control(
        EXPORT,
        w!("BUTTON"),
        w!("내보내기"),
        [120, BUTTON_TOP, 88, 32],
        WS_TABSTOP,
    ),
    control(
        RESET,
        w!("BUTTON"),
        w!("초기화"),
        [216, BUTTON_TOP, 88, 32],
        WS_TABSTOP,
    ),
    control(
        APPLY,
        w!("BUTTON"),
        w!("적용"),
        [312, BUTTON_TOP, 88, 32],
        WS_TABSTOP,
    ),
    control(
        CLOSE,
        w!("BUTTON"),
        w!("닫기"),
        [408, BUTTON_TOP, 88, 32],
        WS_TABSTOP,
    ),
];

#[derive(Clone, Copy)]
enum Tone {
    Normal,
    Muted,
    Caution,
    Error,
    Success,
}

impl Tone {
    fn color(self) -> COLORREF {
        let (red, green, blue) = match self {
            Self::Normal => (0x1f, 0x1f, 0x1f),
            Self::Muted => (0x5f, 0x5f, 0x5f),
            Self::Caution => (0x9d, 0x5d, 0x00),
            Self::Error => (0xc4, 0x2b, 0x1c),
            Self::Success => (0x0f, 0x7b, 0x0f),
        };
        rgb(red, green, blue)
    }
}

fn scale(value: i32, dpi: u32) -> i32 {
    value * dpi as i32 / 96
}

const fn rgb(red: u32, green: u32, blue: u32) -> COLORREF {
    COLORREF(red | green << 8 | blue << 16)
}

/// Fonts and brushes for one DPI; released when replaced or when the window closes.
struct Theme {
    dpi: u32,
    body: HFONT,
    heading: HFONT,
    footer: HBRUSH,
    rule: HBRUSH,
}

impl Theme {
    fn new(dpi: u32) -> Self {
        let font = |points: i32, weight: i32| unsafe {
            CreateFontW(
                -(points * dpi as i32 / 72),
                0,
                0,
                0,
                weight,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,
                0,
                &HSTRING::from(FONT),
            )
        };
        Self {
            dpi,
            body: font(10, FW_NORMAL.0 as i32),
            heading: font(15, FW_BOLD.0 as i32),
            footer: unsafe { CreateSolidBrush(rgb(0xf3, 0xf3, 0xf3)) },
            rule: unsafe { CreateSolidBrush(rgb(0xe5, 0xe5, 0xe5)) },
        }
    }

    fn scale(&self, value: i32) -> i32 {
        scale(value, self.dpi)
    }
}

impl Drop for Theme {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteObject(self.body.into());
            let _ = DeleteObject(self.heading.into());
            let _ = DeleteObject(self.footer.into());
            let _ = DeleteObject(self.rule.into());
        }
    }
}

struct Editor {
    action: HWND,
    binding: HWND,
    enabled: HWND,
    warning: HWND,
    status: HWND,
    path: PathBuf,
    saved: Option<Vec<u8>>,
    mapping: Mapping,
}

thread_local! {
    static EDITOR: RefCell<Option<Editor>> = const { RefCell::new(None) };
    static THEME: RefCell<Option<Theme>> = const { RefCell::new(None) };
    static WARNING_TONE: Cell<Tone> = const { Cell::new(Tone::Normal) };
    static STATUS_TONE: Cell<Tone> = const { Cell::new(Tone::Normal) };
}

pub(crate) fn open(owner: HWND, path: PathBuf, mapping: Mapping) -> Result<()> {
    let instance = HINSTANCE(unsafe { GetModuleHandleW(None)? }.0);
    let class = WNDCLASSW {
        hInstance: instance,
        lpszClassName: CLASS,
        lpfnWndProc: Some(window_proc),
        hbrBackground: HBRUSH((COLOR_WINDOW.0 + 1) as _),
        hIcon: unsafe { LoadIconW(Some(instance), APP_ICON) }.unwrap_or_default(),
        ..Default::default()
    };
    if unsafe { RegisterClassW(&class) } == 0 {
        let error = Error::from_thread();
        if error.code().0 as u32 != 0x80070582 {
            return Err(error);
        }
    }
    let dpi = DpiContext::enter()?;
    let work = cursor_work_area()?;
    let window = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            CLASS,
            w!("단축키 설정"),
            WS_POPUP | WS_CAPTION | WS_SYSMENU,
            work.left,
            work.top,
            1,
            1,
            Some(owner),
            None,
            Some(instance),
            None,
        )?
    };
    let result = initialize(window, path, mapping, work);
    drop(dpi);
    let result = result.and_then(|()| pump(window));
    EDITOR.set(None);
    if unsafe { IsWindow(Some(window)) }.as_bool() {
        let _ = unsafe { DestroyWindow(window) };
    }
    THEME.set(None);
    result
}

fn cursor_work_area() -> Result<RECT> {
    let mut point = POINT::default();
    unsafe { GetCursorPos(&mut point)? };
    work_area(unsafe { MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST) })
}

fn work_area(screen: HMONITOR) -> Result<RECT> {
    let mut monitor = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if !unsafe { GetMonitorInfoW(screen, &mut monitor) }.as_bool() {
        return Err(Error::from_thread());
    }
    Ok(monitor.rcWork)
}

fn initialize(window: HWND, path: PathBuf, mapping: Mapping, work: RECT) -> Result<()> {
    let saved = read_settings_file(&path, |path| File::open(path))?.map(|(bytes, _)| bytes);
    let stored = saved.as_deref().map(parse_mapping).transpose();
    let (mapping, error) = match stored {
        Ok(stored) => (stored.unwrap_or(mapping), None),
        Err(error) => (mapping, Some(error)),
    };
    for item in &CONTROLS {
        child(window, item)?;
    }
    let item = |id| unsafe { GetDlgItem(Some(window), id as i32) };
    let action = item(ACTION)?;
    for entry in ActionId::ALL {
        let label = HSTRING::from(entry.label());
        if unsafe {
            SendMessageW(
                action,
                CB_ADDSTRING,
                None,
                Some(LPARAM(label.as_ptr() as isize)),
            )
            .0
        } < 0
        {
            return Err(Error::empty());
        }
    }
    let initial = ActionId::ALL
        .iter()
        .position(|entry| *entry == ActionId::DocumentInformation)
        .expect("information is in the action catalog");
    unsafe { SendMessageW(action, CB_SETCURSEL, Some(WPARAM(initial)), None) };
    let dpi = unsafe { GetDpiForWindow(window) };
    layout(window, dpi, work, None)?;
    let editor = Editor {
        action,
        binding: item(BINDING)?,
        enabled: item(ENABLED)?,
        warning: item(WARNING)?,
        status: item(STATUS)?,
        path,
        saved,
        mapping,
    };
    editor.display()?;
    if let Some(error) = error {
        editor.set_status(&invalid_source(error).to_string(), Tone::Error);
    }
    EDITOR.set(Some(editor));
    let _ = unsafe { ShowWindow(window, SW_SHOW) };
    Ok(())
}

fn child(parent: HWND, item: &Control) -> Result<HWND> {
    let style_ex = if item.id == BINDING {
        WS_EX_CLIENTEDGE
    } else {
        WINDOW_EX_STYLE(0)
    };
    unsafe {
        CreateWindowExW(
            style_ex,
            item.class,
            item.text,
            WS_CHILD | WS_VISIBLE | item.style,
            0,
            0,
            0,
            0,
            Some(parent),
            Some(HMENU(item.id as _)),
            None,
            None,
        )
    }
}

fn fitted_dpi(dpi: u32, width: i32, height: i32) -> u32 {
    (dpi as i32)
        .min(width * 96 / WIDTH)
        .min(height * 96 / HEIGHT)
        .max(1) as u32
}

fn layout(window: HWND, dpi: u32, work: RECT, suggested: Option<RECT>) -> Result<()> {
    // Windows draws the frame at monitor DPI even when the content needs to shrink.
    let mut frame = RECT::default();
    unsafe {
        AdjustWindowRectExForDpi(
            &mut frame,
            WS_POPUP | WS_CAPTION | WS_SYSMENU,
            false,
            WINDOW_EX_STYLE(0),
            dpi,
        )?;
    }
    let border = frame.right - frame.left;
    let caption = frame.bottom - frame.top;
    let available_width = work.right - work.left - border;
    let available_height = work.bottom - work.top - caption;
    let theme = Theme::new(fitted_dpi(dpi, available_width, available_height));
    let width = theme.scale(WIDTH) + border;
    let height = theme.scale(HEIGHT) + caption;
    let left = (work.right - width).max(work.left);
    let top = (work.bottom - height).max(work.top);
    let (x, y) = match suggested {
        Some(rect) => (
            rect.left.clamp(work.left, left),
            rect.top.clamp(work.top, top),
        ),
        None => (
            work.left + (left - work.left) / 2,
            work.top + (top - work.top) / 2,
        ),
    };
    unsafe {
        SetWindowPos(
            window,
            None,
            x,
            y,
            width,
            height,
            SWP_NOZORDER | SWP_NOACTIVATE,
        )?;
    }
    for item in &CONTROLS {
        let control = unsafe { GetDlgItem(Some(window), item.id as i32)? };
        let font = if item.id == HEADING {
            theme.heading
        } else {
            theme.body
        };
        let [x, y, width, height] = item.bounds.map(|value| theme.scale(value));
        unsafe {
            SendMessageW(
                control,
                WM_SETFONT,
                Some(WPARAM(font.0 as usize)),
                Some(LPARAM(1)),
            );
            SetWindowPos(
                control,
                None,
                x,
                y,
                width,
                height,
                SWP_NOZORDER | SWP_NOACTIVATE,
            )?;
        }
    }
    THEME.set(Some(theme));
    Ok(())
}

fn pump(window: HWND) -> Result<()> {
    let status = unsafe { GetDlgItem(Some(window), STATUS as i32)? };
    let mut msg = MSG::default();
    while unsafe { IsWindow(Some(window)) }.as_bool() {
        match unsafe { GetMessageW(&mut msg, None, 0, 0).0 } {
            -1 => return Err(Error::from_thread()),
            0 => {
                unsafe { PostQuitMessage(msg.wParam.0 as i32) };
                break;
            }
            // A multiline edit posts WM_CLOSE on Escape, discarding pending shortcut edits.
            _ if msg.hwnd == status
                && msg.message == WM_KEYDOWN
                && msg.wParam.0 == usize::from(VK_ESCAPE.0) =>
            {
                continue;
            }
            _ if !unsafe { IsDialogMessageW(window, &msg) }.as_bool() => unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            },
            _ => {}
        }
    }
    Ok(())
}

fn paint_footer(window: HWND) {
    let mut paint = PAINTSTRUCT::default();
    let dc = unsafe { BeginPaint(window, &mut paint) };
    THEME.with_borrow(|theme| {
        let mut client = RECT::default();
        if let Some(theme) = theme
            && unsafe { GetClientRect(window, &mut client) }.is_ok()
        {
            let top = client.bottom - theme.scale(FOOTER);
            let rule = RECT {
                top,
                bottom: top + theme.scale(1).max(1),
                ..client
            };
            unsafe {
                FillRect(dc, &RECT { top, ..client }, theme.footer);
                FillRect(dc, &rule, theme.rule);
            }
        }
    });
    let _ = unsafe { EndPaint(window, &paint) };
}

fn color_static(dc: HDC, control: HWND) -> LRESULT {
    let tone = match unsafe { GetDlgCtrlID(control) } as usize {
        SUBTITLE | HINT | NOTE => Tone::Muted,
        WARNING => WARNING_TONE.get(),
        STATUS => STATUS_TONE.get(),
        _ => Tone::Normal,
    };
    unsafe {
        SetTextColor(dc, tone.color());
        SetBkMode(dc, TRANSPARENT);
        LRESULT(GetSysColorBrush(COLOR_WINDOW).0 as isize)
    }
}

unsafe extern "system" fn window_proc(
    window: HWND,
    msg: u32,
    word: WPARAM,
    long: LPARAM,
) -> LRESULT {
    let command = word.0 & 0xffff;
    match msg {
        WM_PAINT => {
            paint_footer(window);
            return LRESULT(0);
        }
        WM_CTLCOLORSTATIC => return color_static(HDC(word.0 as _), HWND(long.0 as _)),
        WM_CTLCOLORBTN => {
            if let Some(brush) = THEME.with_borrow(|theme| theme.as_ref().map(|t| t.footer)) {
                return LRESULT(brush.0 as isize);
            }
        }
        WM_DPICHANGED => {
            let suggested = unsafe { *(long.0 as *const RECT) };
            let screen = unsafe { MonitorFromRect(&suggested, MONITOR_DEFAULTTONEAREST) };
            if let Ok(work) = work_area(screen) {
                let _ = layout(window, command as u32, work, Some(suggested));
            }
            return LRESULT(0);
        }
        _ => {}
    }
    if msg == WM_CLOSE || (msg == WM_COMMAND && command == CLOSE) {
        let _ = unsafe { DestroyWindow(window) };
        return LRESULT(0);
    }
    if msg == WM_COMMAND && command == ACTION && word.0 >> 16 == CBN_SELCHANGE as usize {
        EDITOR.with_borrow(|slot| {
            if let Some(editor) = slot {
                match editor.display() {
                    Ok(()) => editor.set_status("", Tone::Normal),
                    Err(error) => editor.set_status(&error.to_string(), Tone::Error),
                }
            }
        });
        return LRESULT(0);
    }
    if msg == WM_COMMAND && matches!(command, APPLY | RESET | IMPORT | EXPORT) {
        let (text, tone) = match apply_command(window, command) {
            Ok(text) => (text, Tone::Success),
            Err(error) => (error.to_string(), Tone::Error),
        };
        EDITOR.with_borrow(|slot| {
            if let Some(editor) = slot {
                editor.set_status(&text, tone);
            }
        });
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(window, msg, word, long) }
}

impl Editor {
    fn selected(&self) -> ActionId {
        let index = unsafe { SendMessageW(self.action, CB_GETCURSEL, None, None).0 } as usize;
        ActionId::ALL
            .get(index)
            .copied()
            .unwrap_or(ActionId::DocumentInformation)
    }

    fn set_status(&self, text: &str, tone: Tone) {
        STATUS_TONE.set(tone);
        let text = text.lines().collect::<Vec<_>>().join("\r\n");
        let _ = unsafe { SetWindowTextW(self.status, &HSTRING::from(text)) };
    }

    fn display(&self) -> Result<()> {
        let action = self.selected();
        let binding = self.mapping.binding(action);
        let warning = if action.may_take_effect_immediately() {
            WARNING_TONE.set(Tone::Caution);
            w!("주의: 확인 창 없이 바로 실행될 수 있는 기능입니다. 단축키를 신중하게 지정하세요.")
        } else {
            WARNING_TONE.set(Tone::Normal);
            w!("이 기능은 문서정보 창을 엽니다.")
        };
        unsafe {
            SetWindowTextW(
                self.binding,
                &HSTRING::from(binding.key.map_or_else(String::new, String::from)),
            )?;
            SetWindowTextW(self.warning, warning)?;
            SendMessageW(
                self.enabled,
                BM_SETCHECK,
                Some(WPARAM(usize::from(binding.enabled))),
                None,
            );
        }
        Ok(())
    }

    fn read(&self) -> io::Result<Mapping> {
        let mut value = [0; 64];
        let length = unsafe { GetWindowTextW(self.binding, &mut value) } as usize;
        let action = self.selected();
        let value = String::from_utf16_lossy(&value[..length]);
        let key = (!value.is_empty())
            .then(|| AltLetter::try_from(value))
            .transpose()
            .map_err(|error| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("{}: {error}", action.label()),
                )
            })?;
        let enabled = unsafe { SendMessageW(self.enabled, BM_GETCHECK, None, None).0 } == 1;
        let mut mapping = self.mapping.clone();
        mapping
            .replace(action, Binding { key, enabled })
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
        Ok(mapping)
    }

    fn check_source(&mut self, replace_invalid: bool) -> io::Result<bool> {
        let current = read_settings_file(&self.path, |path| {
            OpenOptions::new()
                .read(true)
                .share_mode((FILE_SHARE_READ | FILE_SHARE_DELETE).0)
                .open(path)
        })?;
        let bytes = current.as_ref().map(|(bytes, _)| bytes.as_slice());
        if let Some(stored) = source_change(
            self.saved.as_deref(),
            bytes,
            &self.mapping,
            last_valid_mapping,
        ) {
            self.saved = current.map(|(bytes, _)| bytes);
            self.mapping = stored?;
            self.display().map_err(io::Error::other)?;
            return Err(io::Error::other(
                "설정 파일이 이 창 밖에서 바뀌었습니다. 최신 값을 확인한 뒤 다시 적용하세요.",
            ));
        }
        if !replace_invalid && let Some(Err(error)) = bytes.map(parse_mapping) {
            return Err(invalid_source(error));
        }
        let destination_existed = current.is_some();
        // MoveFileEx cannot replace this open destination even with delete sharing.
        drop(current);
        Ok(destination_existed)
    }

    fn commit(&mut self, mapping: Mapping, replace_invalid: bool) -> io::Result<String> {
        let (text, temporary) = prepare_mapping(&self.path, &mapping)?;
        let destination_existed = self.check_source(replace_invalid)?;
        if destination_existed {
            temporary.persist(&self.path).map_err(|error| error.error)?;
        } else {
            temporary
                .persist_noclobber(&self.path)
                .map_err(|error| error.error)?;
        }
        self.saved = Some(text.as_bytes().to_vec());
        apply_settings(text, mapping.clone());
        self.mapping = mapping;
        self.display().map_err(io::Error::other)?;
        Ok("설정을 적용했습니다.".into())
    }
}

fn apply_command(window: HWND, command: usize) -> io::Result<String> {
    let path = if matches!(command, IMPORT | EXPORT) {
        let Some(path) = pick_toml(window, command == EXPORT)? else {
            return Ok(String::new());
        };
        Some(path)
    } else {
        None
    };
    let imported = if command == IMPORT {
        path.as_deref().map(load_mapping).transpose()?
    } else {
        None
    };
    if let Some(mapping) = &imported {
        let confirmed = confirm_import(mapping, applied_mapping, |text| unsafe {
            MessageBoxW(
                Some(window),
                &HSTRING::from(text),
                w!("가져올 단축키 확인"),
                MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2,
            ) == IDYES
        });
        match confirmed {
            Ok(true) => {}
            Ok(false) => return Ok("가져오기를 취소했습니다.".into()),
            Err(error) => {
                // Refresh the editor snapshot now so the next import can succeed.
                EDITOR.with_borrow_mut(|slot| {
                    slot.as_mut().expect("open editor").check_source(true)
                })?;
                return Err(error);
            }
        }
    }
    EDITOR.with_borrow_mut(|slot| {
        let editor = slot.as_mut().expect("open editor");
        let mapping = match (command, path) {
            (EXPORT, Some(path)) => {
                if is_active_settings_file(&path, &editor.path) {
                    return Err(io::Error::other(
                        "현재 설정 파일이 아닌 다른 위치를 선택하세요.",
                    ));
                }
                save_mapping(&path, &editor.read()?)?;
                return Ok("설정을 TOML 파일로 내보냈습니다.".into());
            }
            (IMPORT, _) => imported.expect("accepted import"),
            (RESET, _) => Mapping::default(),
            _ => editor.read()?,
        };
        editor.commit(mapping, command != APPLY)
    })
}

fn is_active_settings_file(path: &Path, active: &Path) -> bool {
    let same_path = |a: &Path, b: &Path| {
        a == b
            || a.canonicalize()
                .is_ok_and(|a| b.canonicalize().is_ok_and(|b| a == b))
    };
    if same_path(path, active) {
        return true;
    }
    // A missing file has no canonical path, but its directory still does.
    path.file_name()
        .zip(active.file_name())
        .is_some_and(|(a, b)| a.eq_ignore_ascii_case(b))
        && path
            .parent()
            .zip(active.parent())
            .is_some_and(|(a, b)| same_path(a, b))
}

fn applied_mapping() -> Mapping {
    last_valid_mapping().unwrap_or_else(Mapping::empty)
}

fn confirm_import(
    imported: &Mapping,
    applied: impl Fn() -> Mapping,
    confirm: impl FnOnce(&str) -> bool,
) -> io::Result<bool> {
    let current = applied();
    if !confirm(&import_preview(&current, imported)) {
        return Ok(false);
    }
    // The modal message loop can run the tray's settings reload timer.
    if applied() != current {
        return Err(io::Error::other(
            "확인하는 동안 단축키 설정이 바뀌었습니다. 다시 가져오세요.",
        ));
    }
    Ok(true)
}

fn import_preview(current: &Mapping, imported: &Mapping) -> String {
    let changes = current.changes(imported);
    let mut text = String::from("이 TOML 파일의 내용으로 모든 단축키 설정을 바꿀까요?\n\n");
    if changes.is_empty() {
        text.push_str("가져올 파일이 현재 설정과 같습니다.");
        return text;
    }
    text.push_str("바뀌는 항목 (현재 → 가져올 값):");
    let (armed, other): (Vec<_>, Vec<_>) = changes
        .into_iter()
        .partition(|change| change.arms_immediate_action());
    for (heading, group) in [
        ("HANDY에서 바로 실행될 수 있는 기능:", armed),
        ("그 밖의 변경:", other),
    ] {
        if group.is_empty() {
            continue;
        }
        text.push_str("\n\n");
        text.push_str(heading);
        for change in group {
            text.push_str(&format!(
                "\n{}: {} → {}",
                change.action.label(),
                describe(change.current),
                describe(change.imported)
            ));
        }
    }
    text
}

fn describe(binding: Binding) -> String {
    match binding.key {
        None => "단축키 없음".into(),
        Some(key) if binding.enabled => String::from(key),
        Some(key) => format!("{} (사용 안 함)", String::from(key)),
    }
}

fn load_mapping(path: &Path) -> io::Result<Mapping> {
    parse_mapping(&std::fs::read(path)?)
}

fn source_change(
    saved: Option<&[u8]>,
    current: Option<&[u8]>,
    editing: &Mapping,
    last_valid: impl FnOnce() -> Option<Mapping>,
) -> Option<io::Result<Mapping>> {
    match current {
        Some(bytes) => (saved != current).then(|| parse_mapping(bytes).map_err(invalid_source)),
        None => {
            // Match the editor defaults if the tray has never loaded valid settings.
            let last = last_valid().unwrap_or_default();
            (saved.is_some() || editing != &last).then_some(Ok(last))
        }
    }
}

fn invalid_source(error: io::Error) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!(
            "{}\n파일을 고치거나 [초기화] 또는 [가져오기]를 사용하세요.",
            error.to_string().trim_end()
        ),
    )
}

fn parse_mapping(bytes: &[u8]) -> io::Result<Mapping> {
    let text = std::str::from_utf8(bytes).map_err(io::Error::other)?;
    Mapping::parse(text).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

fn read_settings_file(
    path: &Path,
    open: impl FnOnce(&Path) -> io::Result<File>,
) -> io::Result<Option<(Vec<u8>, File)>> {
    let mut opened = match open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let mut bytes = Vec::new();
    opened.read_to_end(&mut bytes)?;
    Ok(Some((bytes, opened)))
}

fn save_mapping(path: &Path, mapping: &Mapping) -> io::Result<()> {
    let (_text, temporary) = prepare_mapping(path, mapping)?;
    temporary.persist(path).map_err(|error| error.error)?;
    Ok(())
}

fn prepare_mapping(
    path: &Path,
    mapping: &Mapping,
) -> io::Result<(String, tempfile::NamedTempFile)> {
    let text = toml::to_string(mapping).map_err(io::Error::other)?;
    let parent = path.parent().ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidInput, "설정 폴더를 찾을 수 없습니다.")
    })?;
    let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
    temporary.write_all(text.as_bytes())?;
    temporary.as_file().sync_all()?;
    Ok((text, temporary))
}

fn pick_toml(owner: HWND, save: bool) -> io::Result<Option<PathBuf>> {
    let mut file = [0; 4096];
    let options = if save {
        OFN_OVERWRITEPROMPT
    } else {
        OFN_FILEMUSTEXIST
    };
    let mut prompt = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner,
        lpstrFilter: w!("TOML 설정 파일\0*.toml\0"),
        nFilterIndex: 1,
        lpstrFile: PWSTR(file.as_mut_ptr()),
        nMaxFile: file.len() as u32,
        lpstrDefExt: w!("toml"),
        Flags: options | OFN_NOCHANGEDIR | OFN_PATHMUSTEXIST,
        ..Default::default()
    };
    let accepted = unsafe {
        if save {
            GetSaveFileNameW(&mut prompt)
        } else {
            GetOpenFileNameW(&mut prompt)
        }
    };
    if !accepted.as_bool() {
        return if unsafe { CommDlgExtendedError().0 } == 0 {
            Ok(None)
        } else {
            Err(io::Error::other("파일 선택 창을 열 수 없습니다."))
        };
    }
    let end = file
        .iter()
        .position(|&value| value == 0)
        .unwrap_or(file.len());
    let path = PathBuf::from(OsString::from_wide(&file[..end]));
    if !path
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("toml"))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            ".toml 설정 파일을 선택하세요.",
        ));
    }
    Ok(Some(path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn export_destination_protects_missing_settings() {
        let folder = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let active = folder.path().join("shortcuts.toml");
        let variant = folder.path().join("Shortcuts.TOML");
        assert!(is_active_settings_file(&variant, &active));
        assert!(is_active_settings_file(&active, &active));
        assert!(!is_active_settings_file(
            &other.path().join("shortcuts.toml"),
            &active
        ));
        assert!(!is_active_settings_file(
            &folder.path().join("backup.toml"),
            &active
        ));

        let nested = folder.path().join("nested");
        std::fs::create_dir(&nested).unwrap();
        assert!(is_active_settings_file(
            &nested.join("../Shortcuts.toml"),
            &active
        ));

        std::fs::write(&active, "[actions]").unwrap();
        assert!(is_active_settings_file(
            &nested.join("../shortcuts.toml"),
            &active
        ));
    }

    #[test]
    fn diagnostic_precedes_recovery() {
        let error = parse_mapping(b"document_information = 'Alt+F4'").unwrap_err();
        let text = invalid_source(error).to_string();
        let advice = text.find("[초기화]").unwrap();
        assert!(text[..advice].contains("Alt+영문자"), "{text}");
        assert!(text[..advice].contains("line 1, column"), "{text}");
    }

    #[test]
    fn settings_fit_work_area() {
        let client_height = 640 - 60;
        let dpi = fitted_dpi(192, 1280 - 12, client_height);
        assert_eq!(fitted_dpi(192, 2000, 1200), 192);
        assert!(scale(WIDTH, fitted_dpi(192, 800, 1200)) <= 800);
        assert!(scale(HEIGHT, dpi) <= client_height);
        assert!(scale(BUTTON_TOP + 32, dpi) <= client_height);
    }

    #[test]
    fn replaces_valid_settings_atomically_and_reports_malformed_imports() {
        let folder = tempfile::tempdir().unwrap();
        let saved = folder.path().join("settings.toml");
        let invalid = folder.path().join("invalid.toml");
        let mapping = Mapping::parse(
            "[actions.document_information]\nkey = 'Alt+K'\n[actions.print]\nkey = 'Alt+P'\nenabled = true",
        ).unwrap();
        save_mapping(&saved, &Mapping::default()).unwrap();
        save_mapping(&saved, &mapping).unwrap();
        std::fs::write(&invalid, "document_information = 'Alt+F4'").unwrap();
        assert!(
            load_mapping(&invalid)
                .unwrap_err()
                .to_string()
                .contains("Alt+영문자")
        );
        assert_eq!(load_mapping(&saved).unwrap(), mapping);
    }

    #[test]
    fn missing_at_open_preserves_defaults_until_the_first_valid_load() {
        assert!(source_change(None, None, &Mapping::default(), || None).is_none());
        let disabled = || Some(Mapping::empty());
        assert!(source_change(None, None, &Mapping::default(), disabled).is_some());
    }

    #[test]
    fn deletion_retry_keeps_unrelated_shortcuts_disabled() {
        let saved = b"[actions.approve]\nkey='Alt+A'\nenabled=true";
        let editing = parse_mapping(saved).unwrap();
        // Deletion must interrupt the save even if the tray still has the same shortcuts.
        assert_eq!(
            source_change(Some(saved), None, &editing, || Some(editing.clone()))
                .unwrap()
                .unwrap(),
            editing
        );
        let applied =
            || Some(Mapping::parse("[actions.print]\nkey='Alt+P'\nenabled=true").unwrap());
        let mut refreshed = source_change(Some(saved), None, &editing, applied)
            .unwrap()
            .unwrap();
        assert!(source_change(None, None, &refreshed, applied).is_none());
        refreshed
            .replace(
                ActionId::DocumentInformation,
                Mapping::default().binding(ActionId::DocumentInformation),
            )
            .unwrap();
        assert_eq!(refreshed.active()[0], None);
        assert_eq!(refreshed.active()[15], Some(ActionId::Print));
        assert_eq!(
            source_change(None, None, &editing, applied)
                .unwrap()
                .unwrap(),
            applied().unwrap()
        );
    }

    #[test]
    fn source_conflicts_still_use_the_existing_file() {
        let editing = Mapping::default();
        let valid = b"[actions]";
        let applied = || panic!("existing file takes precedence");
        assert_eq!(
            source_change(None, Some(valid), &editing, applied)
                .unwrap()
                .unwrap(),
            Mapping::empty()
        );
        assert!(source_change(Some(valid), Some(valid), &editing, applied).is_none());
        assert!(
            source_change(Some(valid), Some(b"invalid"), &editing, applied)
                .unwrap()
                .is_err()
        );
    }

    #[test]
    fn confirmation_uses_applied_shortcuts_and_rejects_changes_during_the_prompt() {
        let imported = Mapping::parse("[actions.approve]\nkey='Alt+A'\nenabled=true").unwrap();
        let applied = RefCell::new(Mapping::empty());
        let current = || applied.borrow().clone();
        let cancelled = confirm_import(&imported, current, |text| {
            assert!(text.contains("승인: 단축키 없음 → Alt+A"), "{text}");
            false
        });
        assert!(!cancelled.unwrap());
        assert!(confirm_import(&imported, current, |_| true).unwrap());
        let changed = confirm_import(&imported, current, |_| {
            applied.replace(Mapping::default());
            true
        });
        assert!(changed.is_err());
    }

    #[test]
    fn previews_only_changed_shortcuts_with_immediate_commands_first() {
        let current = Mapping::parse(concat!(
            "[actions.document_information]\nkey = 'Alt+I'\nenabled = true\n",
            "[actions.print]\nkey = 'Alt+P'\nenabled = true\n",
            "[actions.recall]\nkey = 'Alt+C'\nenabled = true\n",
            "[actions.reject]\nkey = 'Alt+J'\n",
        ))
        .unwrap();
        let imported = Mapping::parse(concat!(
            "[actions.document_information]\nkey = 'Alt+I'\nenabled = true\n",
            "[actions.reject]\nkey = 'Alt+J'\n",
            "[actions.approve]\nkey = 'Alt+A'\nenabled = true\n",
            "[actions.receive]\nkey = 'Alt+R'\n",
            "[actions.recall]\nkey = 'Alt+C'\nenabled = false\n",
        ))
        .unwrap();
        assert_eq!(
            import_preview(&current, &imported),
            concat!(
                "이 TOML 파일의 내용으로 모든 단축키 설정을 바꿀까요?\n\n",
                "바뀌는 항목 (현재 → 가져올 값):\n\n",
                "HANDY에서 바로 실행될 수 있는 기능:\n",
                "승인: 단축키 없음 → Alt+A\n\n",
                "그 밖의 변경:\n",
                "인쇄: Alt+P → 단축키 없음\n",
                "회수: Alt+C → Alt+C (사용 안 함)\n",
                "접수: 단축키 없음 → Alt+R (사용 안 함)",
            )
        );
        assert!(import_preview(&current, &current).ends_with("현재 설정과 같습니다."));
    }
}

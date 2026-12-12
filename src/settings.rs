use crate::{
    config::{AltLetter, Mapping},
    tray::reload_settings,
};
use std::cell::RefCell;
use std::ffi::OsString;
use std::io::{self, Write};
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::Dialogs::{
    CommDlgExtendedError, GetOpenFileNameW, GetSaveFileNameW, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR,
    OFN_OVERWRITEPROMPT, OFN_PATHMUSTEXIST, OPENFILENAMEW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    BM_GETCHECK, BM_SETCHECK, BS_AUTOCHECKBOX, CW_USEDEFAULT, CreateWindowExW, DefWindowProcW,
    DestroyWindow, DispatchMessageW, GetMessageW, GetWindowTextW, HMENU, IsDialogMessageW,
    IsWindow, MSG, PostQuitMessage, RegisterClassW, SW_SHOW, SendMessageW, SetWindowTextW,
    ShowWindow, TranslateMessage, WINDOW_EX_STYLE, WINDOW_STYLE, WM_CLOSE, WM_COMMAND, WNDCLASSW,
    WS_CAPTION, WS_CHILD, WS_EX_CLIENTEDGE, WS_POPUP, WS_SYSMENU, WS_TABSTOP, WS_VISIBLE,
};
use windows::core::{Error, HSTRING, PCWSTR, PWSTR, Result, w};

const CLASS: PCWSTR = w!("KorusHandyHotkeysSettings");
const APPLY: usize = 101;
const RESET: usize = 102;
const IMPORT: usize = 103;
const EXPORT: usize = 104;
const CLOSE: usize = 105;

struct Editor {
    binding: HWND,
    enabled: HWND,
    status: HWND,
    path: PathBuf,
}

thread_local! {
    static EDITOR: RefCell<Option<Editor>> = const { RefCell::new(None) };
}

pub(crate) fn open(owner: HWND, path: PathBuf, mapping: Mapping) -> Result<()> {
    let instance = HINSTANCE(unsafe { GetModuleHandleW(None)? }.0);
    let class = WNDCLASSW {
        hInstance: instance,
        lpszClassName: CLASS,
        lpfnWndProc: Some(window_proc),
        hbrBackground: windows::Win32::Graphics::Gdi::HBRUSH(16 as _),
        ..Default::default()
    };
    if unsafe { RegisterClassW(&class) } == 0 {
        let error = Error::from_thread();
        if error.code().0 as u32 != 0x80070582 {
            return Err(error);
        }
    }
    let window = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            CLASS,
            w!("Shortcut settings"),
            WS_POPUP | WS_CAPTION | WS_SYSMENU,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            490,
            210,
            Some(owner),
            None,
            Some(instance),
            None,
        )?
    };
    let result = initialize(window, path, mapping).and_then(|()| pump(window));
    EDITOR.set(None);
    if unsafe { IsWindow(Some(window)) }.as_bool() {
        let _ = unsafe { DestroyWindow(window) };
    }
    result
}

fn initialize(window: HWND, path: PathBuf, mapping: Mapping) -> Result<()> {
    child(
        window,
        w!("STATIC"),
        w!("Document information shortcut"),
        [16, 16, 255, 22],
        0,
        WINDOW_STYLE(0),
    )?;
    let binding = child(
        window,
        w!("EDIT"),
        w!(""),
        [290, 12, 155, 25],
        106,
        WS_TABSTOP,
    )?;
    let enabled = child(
        window,
        w!("BUTTON"),
        w!("Enabled"),
        [16, 45, 180, 24],
        107,
        WS_TABSTOP | WINDOW_STYLE(BS_AUTOCHECKBOX as u32),
    )?;
    child(
        window,
        w!("STATIC"),
        w!("This action opens a dialog. Apply, Reset and Import take effect immediately."),
        [16, 77, 435, 35],
        0,
        WINDOW_STYLE(0),
    )?;
    for (id, label, x) in [
        (APPLY, w!("Apply"), 16),
        (RESET, w!("Reset"), 105),
        (IMPORT, w!("Import"), 194),
        (EXPORT, w!("Export"), 283),
        (CLOSE, w!("Close"), 372),
    ] {
        child(
            window,
            w!("BUTTON"),
            label,
            [x, 116, 78, 28],
            id,
            WS_TABSTOP,
        )?;
    }
    let status = child(
        window,
        w!("STATIC"),
        w!(""),
        [16, 150, 438, 24],
        108,
        WINDOW_STYLE(0),
    )?;
    let editor = Editor {
        binding,
        enabled,
        status,
        path,
    };
    editor.display(mapping)?;
    EDITOR.set(Some(editor));
    let _ = unsafe { ShowWindow(window, SW_SHOW) };
    Ok(())
}

fn child(
    parent: HWND,
    class: PCWSTR,
    text: PCWSTR,
    [x, y, width, height]: [i32; 4],
    id: usize,
    style: WINDOW_STYLE,
) -> Result<HWND> {
    let style_ex = if id == 106 {
        WS_EX_CLIENTEDGE
    } else {
        WINDOW_EX_STYLE(0)
    };
    unsafe {
        CreateWindowExW(
            style_ex,
            class,
            text,
            WS_CHILD | WS_VISIBLE | style,
            x,
            y,
            width,
            height,
            Some(parent),
            Some(HMENU(id as _)),
            None,
            None,
        )
    }
}

fn pump(window: HWND) -> Result<()> {
    let mut msg = MSG::default();
    while unsafe { IsWindow(Some(window)) }.as_bool() {
        match unsafe { GetMessageW(&mut msg, None, 0, 0).0 } {
            -1 => return Err(Error::from_thread()),
            0 => {
                unsafe { PostQuitMessage(msg.wParam.0 as i32) };
                break;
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

unsafe extern "system" fn window_proc(
    window: HWND,
    msg: u32,
    word: WPARAM,
    long: LPARAM,
) -> LRESULT {
    let command = word.0 & 0xffff;
    if msg == WM_CLOSE || (msg == WM_COMMAND && command == CLOSE) {
        let _ = unsafe { DestroyWindow(window) };
        return LRESULT(0);
    }
    if msg == WM_COMMAND && matches!(command, APPLY | RESET | IMPORT | EXPORT) {
        let result = apply_command(window, command);
        let text = result.unwrap_or_else(|error| error.to_string());
        EDITOR.with_borrow(|slot| {
            if let Some(editor) = slot {
                let _ = unsafe { SetWindowTextW(editor.status, &HSTRING::from(text)) };
            }
        });
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(window, msg, word, long) }
}

impl Editor {
    fn display(&self, mapping: Mapping) -> Result<()> {
        unsafe {
            SetWindowTextW(
                self.binding,
                &HSTRING::from(String::from(mapping.document_information)),
            )?;
            SendMessageW(
                self.enabled,
                BM_SETCHECK,
                Some(WPARAM(usize::from(mapping.enabled))),
                None,
            );
        }
        Ok(())
    }

    fn read(&self) -> io::Result<Mapping> {
        let mut value = [0; 64];
        let length = unsafe { GetWindowTextW(self.binding, &mut value) } as usize;
        let binding =
            AltLetter::try_from(String::from_utf16_lossy(&value[..length])).map_err(|error| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("Document information: {error}"),
                )
            })?;
        let enabled = unsafe { SendMessageW(self.enabled, BM_GETCHECK, None, None).0 } == 1;
        Ok(Mapping {
            document_information: binding,
            enabled,
        })
    }
}

fn apply_command(window: HWND, command: usize) -> Result<String> {
    let read_editor = || EDITOR.with_borrow(|slot| slot.as_ref().expect("open editor").read());
    let mapping = match command {
        RESET => Mapping::default(),
        IMPORT | EXPORT => {
            let Some(path) = pick_toml(window, command == EXPORT)? else {
                return Ok(String::new());
            };
            if command == IMPORT {
                load_mapping(&path)?
            } else {
                save_mapping(&path, read_editor()?)?;
                return Ok("Exported TOML settings.".into());
            }
        }
        _ => read_editor()?,
    };
    EDITOR.with_borrow(|slot| -> Result<()> {
        let editor = slot.as_ref().expect("open editor");
        save_mapping(&editor.path, mapping)?;
        editor.display(mapping)
    })?;
    reload_settings();
    Ok("Settings applied.".into())
}

fn load_mapping(path: &Path) -> io::Result<Mapping> {
    let text = std::fs::read_to_string(path)?;
    toml::from_str(&text)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error.message()))
}

fn save_mapping(path: &Path, mapping: Mapping) -> io::Result<()> {
    let text = toml::to_string(&mapping).map_err(io::Error::other)?;
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Missing settings directory"))?;
    let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
    temporary.write_all(text.as_bytes())?;
    temporary.as_file().sync_all()?;
    temporary.persist(path).map_err(|error| error.error)?;
    Ok(())
}

fn pick_toml(owner: HWND, save: bool) -> Result<Option<PathBuf>> {
    let mut file = [0; 4096];
    let options = if save {
        OFN_OVERWRITEPROMPT
    } else {
        OFN_FILEMUSTEXIST
    };
    let mut prompt = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner,
        lpstrFilter: w!("TOML settings\0*.toml\0"),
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
            Err(io::Error::other("The Windows TOML file picker could not open.").into())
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
        return Err(
            io::Error::new(io::ErrorKind::InvalidInput, "Choose a .toml settings file.").into(),
        );
    }
    Ok(Some(path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replaces_valid_settings_atomically_and_reports_malformed_imports() {
        let folder = tempfile::tempdir().unwrap();
        let saved = folder.path().join("settings.toml");
        let invalid = folder.path().join("invalid.toml");
        let mapping = Mapping {
            document_information: AltLetter::try_from(String::from("Alt+K")).unwrap(),
            enabled: false,
        };
        save_mapping(&saved, Mapping::default()).unwrap();
        save_mapping(&saved, mapping).unwrap();
        std::fs::write(&invalid, "document_information = 'Alt+F4'").unwrap();
        assert!(
            load_mapping(&invalid)
                .unwrap_err()
                .to_string()
                .contains("Alt+Letter")
        );
        assert_eq!(load_mapping(&saved).unwrap(), mapping);
    }
}

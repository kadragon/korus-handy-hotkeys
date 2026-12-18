use crate::{
    ActionId,
    config::{AltLetter, Binding, Mapping},
    tray::apply_settings,
};
use std::cell::RefCell;
use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::windows::ffi::OsStringExt;
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Storage::FileSystem::{FILE_SHARE_DELETE, FILE_SHARE_READ};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::Dialogs::{
    CommDlgExtendedError, GetOpenFileNameW, GetSaveFileNameW, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR,
    OFN_OVERWRITEPROMPT, OFN_PATHMUSTEXIST, OPENFILENAMEW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    BM_GETCHECK, BM_SETCHECK, BS_AUTOCHECKBOX, CB_ADDSTRING, CB_GETCURSEL, CB_SETCURSEL,
    CBN_SELCHANGE, CBS_DROPDOWNLIST, CW_USEDEFAULT, CreateWindowExW, DefWindowProcW, DestroyWindow,
    DispatchMessageW, GetMessageW, GetWindowTextW, HMENU, IDYES, IsDialogMessageW, IsWindow,
    MB_DEFBUTTON2, MB_ICONWARNING, MB_YESNO, MSG, MessageBoxW, PostQuitMessage, RegisterClassW,
    SW_SHOW, SendMessageW, SetWindowTextW, ShowWindow, TranslateMessage, WINDOW_EX_STYLE,
    WINDOW_STYLE, WM_CLOSE, WM_COMMAND, WNDCLASSW, WS_CAPTION, WS_CHILD, WS_EX_CLIENTEDGE,
    WS_POPUP, WS_SYSMENU, WS_TABSTOP, WS_VISIBLE, WS_VSCROLL,
};
use windows::core::{Error, HSTRING, PCWSTR, PWSTR, Result, w};

const CLASS: PCWSTR = w!("KorusHandyHotkeysSettings");
const APPLY: usize = 101;
const RESET: usize = 102;
const IMPORT: usize = 103;
const EXPORT: usize = 104;
const CLOSE: usize = 105;
const ACTION: usize = 109;
const BINDING: usize = 106;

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
            293,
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
    let saved = read_settings_file(&path, |path| File::open(path))?.map(|(bytes, _)| bytes);
    let stored = saved.as_deref().map(parse_mapping).transpose();
    let (mapping, error) = match stored {
        Ok(stored) => (stored.unwrap_or(mapping), None),
        Err(error) => (mapping, Some(error)),
    };
    child(
        window,
        w!("STATIC"),
        w!("Action"),
        [16, 16, 115, 22],
        0,
        WINDOW_STYLE(0),
    )?;
    let action = child(
        window,
        w!("COMBOBOX"),
        w!(""),
        [132, 12, 321, 240],
        ACTION,
        WS_TABSTOP | WS_VSCROLL | WINDOW_STYLE(CBS_DROPDOWNLIST as u32),
    )?;
    for item in ActionId::ALL {
        let label = HSTRING::from(item.label());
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
        .position(|item| *item == ActionId::DocumentInformation)
        .expect("information is in the action catalog");
    unsafe { SendMessageW(action, CB_SETCURSEL, Some(WPARAM(initial)), None) };
    child(
        window,
        w!("STATIC"),
        w!("Shortcut (Alt+A–Z)"),
        [16, 53, 115, 22],
        0,
        WINDOW_STYLE(0),
    )?;
    let binding = child(
        window,
        w!("EDIT"),
        w!(""),
        [132, 49, 155, 25],
        BINDING,
        WS_TABSTOP,
    )?;
    let enabled = child(
        window,
        w!("BUTTON"),
        w!("Enabled"),
        [305, 49, 150, 24],
        107,
        WS_TABSTOP | WINDOW_STYLE(BS_AUTOCHECKBOX as u32),
    )?;
    let warning = child(
        window,
        w!("STATIC"),
        w!(""),
        [16, 83, 435, 36],
        0,
        WINDOW_STYLE(0),
    )?;
    child(
        window,
        w!("STATIC"),
        w!(
            "Apply before selecting another action. Apply, Reset and Import rewrite shortcuts.toml."
        ),
        [16, 119, 435, 38],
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
            [x, 157, 78, 28],
            id,
            WS_TABSTOP,
        )?;
    }
    let status = child(
        window,
        w!("STATIC"),
        w!(""),
        [16, 193, 438, 59],
        108,
        WINDOW_STYLE(0),
    )?;
    let editor = Editor {
        action,
        binding,
        enabled,
        warning,
        status,
        path,
        saved,
        mapping,
    };
    editor.display()?;
    if let Some(error) = error {
        editor.set_status(&invalid_source(error).to_string());
    }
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
    let style_ex = if id == BINDING {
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
    if msg == WM_COMMAND && command == ACTION && word.0 >> 16 == CBN_SELCHANGE as usize {
        EDITOR.with_borrow(|slot| {
            if let Some(editor) = slot {
                let result = editor.display();
                editor.set_status(
                    &result
                        .err()
                        .map_or_else(String::new, |error| error.to_string()),
                );
            }
        });
        return LRESULT(0);
    }
    if msg == WM_COMMAND && matches!(command, APPLY | RESET | IMPORT | EXPORT) {
        let result = apply_command(window, command);
        let text = result.unwrap_or_else(|error| error.to_string());
        EDITOR.with_borrow(|slot| {
            if let Some(editor) = slot {
                editor.set_status(&text);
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

    fn set_status(&self, text: &str) {
        let _ = unsafe { SetWindowTextW(self.status, &HSTRING::from(text)) };
    }

    fn display(&self) -> Result<()> {
        let action = self.selected();
        let binding = self.mapping.binding(action);
        let warning = if action.may_take_effect_immediately() {
            w!("Unverified action. The command may take effect immediately when invoked.")
        } else {
            w!("This action opens the document information dialog.")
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

    fn commit(&mut self, mapping: Mapping, replace_invalid: bool) -> io::Result<String> {
        let (text, temporary) = prepare_mapping(&self.path, &mapping)?;
        let current = read_settings_file(&self.path, |path| {
            OpenOptions::new()
                .read(true)
                .share_mode((FILE_SHARE_READ | FILE_SHARE_DELETE).0)
                .open(path)
        })?;
        let bytes = current.as_ref().map(|(bytes, _)| bytes.as_slice());
        if bytes != self.saved.as_deref() {
            let stored = bytes.map(parse_mapping).transpose().map_err(invalid_source);
            self.saved = current.map(|(bytes, _)| bytes);
            if let Some(mapping) = stored? {
                self.mapping = mapping;
                self.display().map_err(io::Error::other)?;
            }
            return Err(io::Error::other(
                "The settings file changed outside this window. Review the latest values before applying.",
            ));
        }
        if !replace_invalid && let Some(Err(error)) = bytes.map(parse_mapping) {
            return Err(invalid_source(error));
        }
        let destination_existed = current.is_some();
        // MoveFileEx cannot replace this open destination even with delete sharing.
        drop(current);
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
        Ok("Settings applied.".into())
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
        let current =
            EDITOR.with_borrow(|slot| slot.as_ref().expect("open editor").mapping.clone());
        let text = import_preview(&current, mapping);
        // Canceling returns before commit; commit stops if the file changed during this prompt.
        let confirmed = unsafe {
            MessageBoxW(
                Some(window),
                &HSTRING::from(text),
                w!("Review imported shortcuts"),
                MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2,
            )
        } == IDYES;
        if !confirmed {
            return Ok("Import canceled.".into());
        }
    }
    EDITOR.with_borrow_mut(|slot| {
        let editor = slot.as_mut().expect("open editor");
        let mapping = match (command, path) {
            (EXPORT, Some(path)) => {
                if path == editor.path
                    || std::fs::canonicalize(&path).is_ok_and(|target| {
                        std::fs::canonicalize(&editor.path).is_ok_and(|active| target == active)
                    })
                {
                    return Err(io::Error::other(
                        "Choose an export file outside the active settings path.",
                    ));
                }
                save_mapping(&path, &editor.read()?)?;
                return Ok("Exported TOML settings.".into());
            }
            (IMPORT, _) => imported.expect("accepted import"),
            (RESET, _) => Mapping::default(),
            _ => editor.read()?,
        };
        editor.commit(mapping, command != APPLY)
    })
}

fn import_preview(current: &Mapping, imported: &Mapping) -> String {
    let changes = current.changes(imported);
    let mut text = String::from("Replace all shortcut settings with this TOML file?\n\n");
    if changes.is_empty() {
        text.push_str("The imported file matches the current settings.");
        return text;
    }
    text.push_str("Changes (current → imported):");
    let (armed, other): (Vec<_>, Vec<_>) = changes
        .into_iter()
        .partition(|change| change.arms_immediate_action());
    for (heading, group) in [
        ("May take effect immediately in HANDY:", armed),
        ("Other changes:", other),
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
        None => "no shortcut".into(),
        Some(key) if binding.enabled => String::from(key),
        Some(key) => format!("{} (disabled)", String::from(key)),
    }
}

fn load_mapping(path: &Path) -> io::Result<Mapping> {
    parse_mapping(&std::fs::read(path)?)
}

fn invalid_source(error: io::Error) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!("Invalid settings file. Repair it, Reset or Import. {error}"),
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
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Missing settings directory"))?;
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
            Err(io::Error::other(
                "The Windows TOML file picker could not open.",
            ))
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
            "Choose a .toml settings file.",
        ));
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
                .contains("Alt+Letter")
        );
        assert_eq!(load_mapping(&saved).unwrap(), mapping);
    }

    #[test]
    fn previews_only_changed_shortcuts_with_immediate_commands_first() {
        let current = Mapping::parse(concat!(
            "[actions.document_information]\nkey = 'Alt+I'\nenabled = true\n",
            "[actions.print]\nkey = 'Alt+P'\nenabled = true\n",
            "[actions.reject]\nkey = 'Alt+J'\n",
        ))
        .unwrap();
        let imported = Mapping::parse(concat!(
            "[actions.document_information]\nkey = 'Alt+I'\nenabled = true\n",
            "[actions.reject]\nkey = 'Alt+J'\n",
            "[actions.approve]\nkey = 'Alt+A'\nenabled = true\n",
            "[actions.receive]\nkey = 'Alt+R'\n",
        ))
        .unwrap();
        assert_eq!(
            import_preview(&current, &imported),
            concat!(
                "Replace all shortcut settings with this TOML file?\n\n",
                "Changes (current → imported):\n\n",
                "May take effect immediately in HANDY:\n",
                "승인: no shortcut → Alt+A\n\n",
                "Other changes:\n",
                "인쇄: Alt+P → no shortcut\n",
                "접수: no shortcut → Alt+R (disabled)",
            )
        );
        assert!(import_preview(&current, &current).ends_with("matches the current settings."));
    }
}

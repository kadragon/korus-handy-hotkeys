use crate::ActionId;
use crate::shortcut::{HeldShortcut, physical_action};
use crate::windows::{ForegroundDocument, capture_foreground, invoke_information};
use std::cell::RefCell;
use std::sync::mpsc::{SyncSender, sync_channel};
use windows::Win32::Foundation::{HINSTANCE, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT,
    KEYEVENTF_KEYUP, SendInput, VIRTUAL_KEY, VK_CONTROL, VK_LWIN, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, HC_ACTION, KBDLLHOOKSTRUCT, LLKHF_ALTDOWN,
    LLKHF_EXTENDED, LLKHF_INJECTED, LLKHF_UP, MSG, SetWindowsHookExW, WH_KEYBOARD_LL,
};
use windows::core::{Error, Owned, Result};

struct HookState {
    held: HeldShortcut,
    sender: SyncSender<(ActionId, ForegroundDocument)>,
}

thread_local! {
    static HOOK_STATE: RefCell<Option<HookState>> = const { RefCell::new(None) };
}

/// Listens for the verified physical Alt+I chord on the current Windows desktop.
pub fn run_direct_shortcuts() -> Result<()> {
    let (sender, receiver) = sync_channel(0);
    let module = unsafe { GetModuleHandleW(None)? };
    let hook = unsafe {
        Owned::new(SetWindowsHookExW(
            WH_KEYBOARD_LL,
            Some(keyboard_event),
            Some(HINSTANCE(module.0)),
            0,
        )?)
    };
    std::thread::spawn(move || {
        while let Ok((action, document)) = receiver.recv() {
            match action {
                ActionId::DocumentInformation => {
                    invoke_information(document);
                }
            }
        }
    });
    HOOK_STATE.set(Some(HookState {
        held: HeldShortcut::default(),
        sender,
    }));

    let mut message = MSG::default();
    let result = loop {
        match unsafe { GetMessageW(&mut message, None, 0, 0).0 } {
            -1 => break Err(Error::from_thread()),
            0 => break Ok(()),
            _ => unsafe {
                DispatchMessageW(&message);
            },
        }
    };
    drop(hook);
    HOOK_STATE.set(None);
    result
}

unsafe extern "system" fn keyboard_event(code: i32, word: WPARAM, pointer: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        // Windows supplies a live KBDLLHOOKSTRUCT for HC_ACTION.
        let event = unsafe { &*(pointer.0 as *const KBDLLHOOKSTRUCT) };
        if let Some(action) = action_for_event(event) {
            let down = !event.flags.contains(LLKHF_UP);
            let alt_only = event.flags.contains(LLKHF_ALTDOWN)
                && [VK_CONTROL, VK_SHIFT, VK_LWIN, VK_RWIN]
                    .iter()
                    .all(|key| unsafe { GetAsyncKeyState(i32::from(key.0)) >= 0 });
            let consumed = HOOK_STATE.with(|slot| {
                slot.try_borrow_mut().is_ok_and(|mut state| {
                    state.as_mut().is_some_and(|state| {
                        state
                            .held
                            .update(down, alt_only, capture_foreground(), |document| {
                                if !document.is_handy() || capture_foreground() != Some(document) {
                                    return false;
                                }
                                if mask_alt_menu() {
                                    let _ = state.sender.try_send((action, document));
                                }
                                true
                            })
                    })
                })
            });
            if consumed {
                return LRESULT(1);
            }
        }
    }
    unsafe { CallNextHookEx(None, code, word, pointer) }
}

fn action_for_event(event: &KBDLLHOOKSTRUCT) -> Option<ActionId> {
    if event.flags.contains(LLKHF_INJECTED) {
        return None;
    }
    physical_action(event.scanCode, event.flags.contains(LLKHF_EXTENDED))
}

fn mask_alt_menu() -> bool {
    let inputs = alt_menu_mask();
    unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) == inputs.len() as u32 }
}

fn alt_menu_mask() -> [INPUT; 2] {
    // Windows treats Alt-down/up without an intervening key as a menu tap. Use an unassigned VK.
    const UNASSIGNED_KEY: VIRTUAL_KEY = VIRTUAL_KEY(0xe8);
    [KEYBD_EVENT_FLAGS(0), KEYEVENTF_KEYUP].map(|flags| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: UNASSIGNED_KEY,
                dwFlags: flags,
                ..Default::default()
            },
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::Input::KeyboardAndMouse::{VK_I, VK_PROCESSKEY};

    #[test]
    fn english_and_ime_virtual_codes_share_the_physical_information_binding() {
        for key in [VK_I, VK_PROCESSKEY] {
            let event = KBDLLHOOKSTRUCT {
                vkCode: u32::from(key.0),
                scanCode: 0x17,
                flags: LLKHF_ALTDOWN,
                ..Default::default()
            };
            assert_eq!(
                action_for_event(&event),
                Some(ActionId::DocumentInformation)
            );
        }
    }

    #[test]
    fn ignores_injected_alt_i_and_masks_menu_with_an_unassigned_key_pair() {
        let injected = KBDLLHOOKSTRUCT {
            scanCode: 0x17,
            flags: LLKHF_ALTDOWN | LLKHF_INJECTED,
            ..Default::default()
        };
        assert_eq!(action_for_event(&injected), None);
        let [down, up] = alt_menu_mask();
        assert_eq!(down.r#type, INPUT_KEYBOARD);
        assert_eq!(up.r#type, INPUT_KEYBOARD);
        let (down, up) = unsafe { (down.Anonymous.ki, up.Anonymous.ki) };
        assert_eq!(down.wVk, VIRTUAL_KEY(0xe8));
        assert_eq!(up.wVk, down.wVk);
        assert_eq!(down.dwFlags, KEYBD_EVENT_FLAGS(0));
        assert_eq!(up.dwFlags, KEYEVENTF_KEYUP);
    }
}

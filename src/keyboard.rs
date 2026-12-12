use crate::ActionId;
use crate::shortcut::{HeldShortcut, physical_action};
use crate::windows::{ForegroundDocument, capture_foreground, invoke_information};
use std::cell::RefCell;
use std::sync::mpsc::{SyncSender, sync_channel};
use windows::Win32::Foundation::{HINSTANCE, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_CONTROL, VK_LWIN, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, HC_ACTION, KBDLLHOOKSTRUCT, LLKHF_ALTDOWN,
    LLKHF_EXTENDED, LLKHF_UP, MSG, SetWindowsHookExW, WH_KEYBOARD_LL,
};
use windows::core::{Error, Owned, Result};

struct HookState {
    held: HeldShortcut<ForegroundDocument>,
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
                                document.is_handy()
                                    && state.sender.try_send((action, document)).is_ok()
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
    physical_action(event.scanCode, event.flags.contains(LLKHF_EXTENDED))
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
}

use crate::ActionId;
use crate::config::AltLetter;
use crate::shortcut::{HeldShortcut, physical_action};
use crate::windows::{ForegroundDocument, capture_foreground, invoke_information};
use std::cell::RefCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{SyncSender, sync_channel};
use windows::Win32::Foundation::{HINSTANCE, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT,
    KEYEVENTF_KEYUP, SendInput, VIRTUAL_KEY, VK_CONTROL, VK_LWIN, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, HC_ACTION, HHOOK, KBDLLHOOKSTRUCT,
    LLKHF_ALTDOWN, LLKHF_EXTENDED, LLKHF_INJECTED, LLKHF_UP, MSG, SetWindowsHookExW,
    WH_KEYBOARD_LL,
};
use windows::core::{Error, Owned, Result};

struct HookState {
    held: HeldShortcut,
    binding: Option<AltLetter>,
    held_binding: Option<AltLetter>,
    revision: Arc<AtomicUsize>,
    sender: SyncSender<(ActionId, ForegroundDocument, usize)>,
}

thread_local! {
    static HOOK_STATE: RefCell<Option<HookState>> = const { RefCell::new(None) };
}

/// Listens for the verified physical Alt+I chord on the current Windows desktop.
pub fn run_direct_shortcuts() -> Result<()> {
    let _listener = install(Some(AltLetter::DEFAULT))?;
    message_loop()
}

pub(crate) struct KeyboardListener {
    _hook: Owned<HHOOK>,
}

impl Drop for KeyboardListener {
    fn drop(&mut self) {
        if let Some(state) = HOOK_STATE.take() {
            state.revision.fetch_add(1, Ordering::SeqCst);
        }
    }
}

pub(crate) fn install(binding: Option<AltLetter>) -> Result<KeyboardListener> {
    let (sender, receiver) = sync_channel(0);
    let revision = Arc::new(AtomicUsize::new(0));
    let worker_revision = Arc::clone(&revision);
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
        while let Ok((action, document, issued)) = receiver.recv() {
            match action {
                ActionId::DocumentInformation => {
                    invoke_information(document, &|| {
                        worker_revision.load(Ordering::SeqCst) == issued
                    });
                }
            }
        }
    });
    HOOK_STATE.set(Some(HookState {
        held: HeldShortcut::default(),
        binding,
        held_binding: None,
        revision,
        sender,
    }));
    Ok(KeyboardListener { _hook: hook })
}

pub(crate) fn set_binding(binding: Option<AltLetter>) {
    HOOK_STATE.with(|slot| {
        if let Ok(mut state) = slot.try_borrow_mut()
            && let Some(state) = state.as_mut()
            && state.binding != binding
        {
            state.binding = binding;
            state.revision.fetch_add(1, Ordering::SeqCst);
        }
    });
}

pub(crate) fn message_loop() -> Result<()> {
    let mut message = MSG::default();
    loop {
        match unsafe { GetMessageW(&mut message, None, 0, 0).0 } {
            -1 => break Err(Error::from_thread()),
            0 => break Ok(()),
            _ => unsafe {
                DispatchMessageW(&message);
            },
        }
    }
}

unsafe extern "system" fn keyboard_event(code: i32, word: WPARAM, pointer: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        // Windows supplies a live KBDLLHOOKSTRUCT for HC_ACTION.
        let event = unsafe { &*(pointer.0 as *const KBDLLHOOKSTRUCT) };
        let consumed = HOOK_STATE.with(|slot| {
            slot.try_borrow_mut().is_ok_and(|mut state| {
                state.as_mut().is_some_and(|state| {
                    let binding = state.held_binding.or(state.binding);
                    let Some(action) = action_for_event(event, binding) else {
                        return false;
                    };
                    let down = !event.flags.contains(LLKHF_UP);
                    state.held_binding = binding.filter(|_| down);
                    let alt_only = event.flags.contains(LLKHF_ALTDOWN)
                        && [VK_CONTROL, VK_SHIFT, VK_LWIN, VK_RWIN]
                            .iter()
                            .all(|key| unsafe { GetAsyncKeyState(i32::from(key.0)) >= 0 });
                    state
                        .held
                        .update(down, alt_only, capture_foreground(), |document| {
                            if !document.is_handy() || capture_foreground() != Some(document) {
                                return false;
                            }
                            if mask_alt_menu() {
                                let revision = state.revision.load(Ordering::SeqCst);
                                let _ = state.sender.try_send((action, document, revision));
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
    unsafe { CallNextHookEx(None, code, word, pointer) }
}

fn action_for_event(event: &KBDLLHOOKSTRUCT, binding: Option<AltLetter>) -> Option<ActionId> {
    if event.flags.contains(LLKHF_INJECTED) {
        return None;
    }
    physical_action(
        event.scanCode,
        event.flags.contains(LLKHF_EXTENDED),
        binding,
    )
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
                action_for_event(&event, Some(AltLetter::DEFAULT)),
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
        assert_eq!(action_for_event(&injected, Some(AltLetter::DEFAULT)), None);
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

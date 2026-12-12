use crate::ActionId;
use crate::config::AltLetter;
use crate::shortcut::{HeldShortcut, physical_action};
use crate::windows::{ForegroundDocument, capture_foreground, invoke_information};
use std::cell::RefCell;
use std::sync::mpsc::{SyncSender, sync_channel};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use windows::Win32::Foundation::{HINSTANCE, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT,
    KEYEVENTF_KEYUP, SendInput, VIRTUAL_KEY, VK_CONTROL, VK_LWIN, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, HC_ACTION, HHOOK, KBDLLHOOKSTRUCT,
    LLKHF_ALTDOWN, LLKHF_EXTENDED, LLKHF_INJECTED, LLKHF_UP, MSG, PM_NOREMOVE, PeekMessageW,
    PostThreadMessageW, SetWindowsHookExW, WH_KEYBOARD_LL, WM_QUIT,
};
use windows::core::{Error, Owned, Result};

struct HookState {
    held: HeldShortcut,
    held_binding: Option<AltLetter>,
    shared: Arc<Mutex<Binding>>,
    sender: SyncSender<(ActionId, ForegroundDocument, usize)>,
}

#[derive(Clone, Copy)]
struct Binding {
    key: Option<AltLetter>,
    revision: usize,
}

thread_local! {
    static HOOK_STATE: RefCell<Option<HookState>> = const { RefCell::new(None) };
}

/// Listens for the verified physical Alt+I chord on the current Windows desktop.
pub fn run_direct_shortcuts() -> Result<()> {
    let _listener = install(Arc::new(Mutex::new(Binding {
        key: Some(AltLetter::DEFAULT),
        revision: 0,
    })))?;
    message_loop()
}

struct Hook {
    _hook: Owned<HHOOK>,
}

impl Drop for Hook {
    fn drop(&mut self) {
        HOOK_STATE.set(None);
    }
}

pub(crate) struct KeyboardListener {
    shared: Arc<Mutex<Binding>>,
    thread: Option<JoinHandle<()>>,
    thread_id: u32,
}

impl KeyboardListener {
    pub(crate) fn start() -> Result<Self> {
        let shared = Arc::new(Mutex::new(Binding {
            key: None,
            revision: 0,
        }));
        let hook_binding = Arc::clone(&shared);
        let (started, ready) = sync_channel(1);
        let thread = std::thread::Builder::new()
            .name("handy-keyboard".into())
            .spawn(move || {
                let hook = install(hook_binding);
                match hook {
                    Ok(_hook) => {
                        // PeekMessage creates the queue before another thread can post WM_QUIT.
                        let mut message = MSG::default();
                        let _ = unsafe { PeekMessageW(&mut message, None, 0, 0, PM_NOREMOVE) };
                        if started.send(Ok(unsafe { GetCurrentThreadId() })).is_ok() {
                            let _ = message_loop();
                        }
                    }
                    Err(error) => {
                        let _ = started.send(Err(error));
                    }
                }
            })?;
        let thread_id = ready.recv().map_err(|_| Error::empty())??;
        Ok(Self {
            shared,
            thread: Some(thread),
            thread_id,
        })
    }

    pub(crate) fn set_binding(&self, binding: Option<AltLetter>) {
        if let Ok(mut current) = self.shared.lock()
            && current.key != binding
        {
            current.key = binding;
            current.revision = current.revision.wrapping_add(1);
        }
    }
}

impl Drop for KeyboardListener {
    fn drop(&mut self) {
        self.set_binding(None);
        let _ = unsafe { PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0)) };
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn install(shared: Arc<Mutex<Binding>>) -> Result<Hook> {
    let (sender, receiver) = sync_channel(0);
    let worker_binding = Arc::clone(&shared);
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
                        worker_binding.try_lock().is_ok_and(|current| {
                            current.key.is_some() && current.revision == issued
                        })
                    });
                }
            }
        }
    });
    HOOK_STATE.set(Some(HookState {
        held: HeldShortcut::default(),
        held_binding: None,
        shared,
        sender,
    }));
    Ok(Hook { _hook: hook })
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
                    let configured = state.shared.try_lock().ok().map(|current| *current);
                    let binding = state
                        .held_binding
                        .or(configured.and_then(|current| current.key));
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
                            if mask_alt_menu()
                                && let Some(current) = configured
                            {
                                let _ = state.sender.try_send((action, document, current.revision));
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

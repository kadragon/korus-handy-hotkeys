use crate::ActionId;
use crate::config::{AltLetter, Mapping};
use crate::shortcut::{AltTap, HeldShortcut};
use crate::tips::{TipLayout, TipWindows};
use crate::windows::{ForegroundDocument, TipTargets, capture_foreground, invoke_action};
use std::cell::RefCell;
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT,
    KEYEVENTF_KEYUP, SendInput, VIRTUAL_KEY, VK_CONTROL, VK_ESCAPE, VK_LMENU, VK_LWIN, VK_MENU,
    VK_RMENU, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, HC_ACTION, HHOOK, KBDLLHOOKSTRUCT,
    LLKHF_ALTDOWN, LLKHF_EXTENDED, LLKHF_INJECTED, LLKHF_UP, MSG, PM_NOREMOVE, PeekMessageW,
    PostThreadMessageW, SetWindowsHookExW, WH_KEYBOARD_LL, WM_QUIT,
};
use windows::core::{Error, Owned, Result};

struct HookState {
    held: [HeldShortcut; 26],
    escape: HeldShortcut,
    alt: AltTap<ForegroundDocument>,
    shared: Arc<Mutex<Bindings>>,
    sender: SyncSender<Work>,
    tips_enabled: bool,
}

#[derive(Default)]
struct Bindings {
    actions: [Option<ActionId>; 26],
    revision: usize,
    last_tip: usize,
    tips: Option<TipSession>,
    action_pending: bool,
}

struct TipSession {
    id: usize,
    document: ForegroundDocument,
    layout: Option<TipLayout>,
    visible: bool,
    selecting: bool,
    checked_at: Instant,
}

impl TipSession {
    fn fresh(&self) -> bool {
        self.checked_at.elapsed() <= Duration::from_millis(550)
    }
}

enum Work {
    Direct(ActionId, ForegroundDocument, usize),
    Discover(usize, ForegroundDocument),
    Select(usize, AltLetter),
}

thread_local! {
    static HOOK_STATE: RefCell<Option<HookState>> = const { RefCell::new(None) };
}

/// Listens for the verified physical Alt+I chord on the current Windows desktop.
pub fn run_direct_shortcuts() -> Result<()> {
    let _listener = install(
        Arc::new(Mutex::new(Bindings {
            actions: Mapping::default().active(),
            ..Default::default()
        })),
        false,
    )?;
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
    shared: Arc<Mutex<Bindings>>,
    thread: Option<JoinHandle<()>>,
    thread_id: u32,
}

impl KeyboardListener {
    pub(crate) fn start() -> Result<Self> {
        let shared = Arc::new(Mutex::new(Bindings::default()));
        let hook_binding = Arc::clone(&shared);
        let (started, ready) = sync_channel(1);
        let thread = std::thread::Builder::new()
            .name("handy-keyboard".into())
            .spawn(move || {
                let hook = install(hook_binding, true);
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

    pub(crate) fn set_bindings(&self, mapping: Option<&Mapping>) {
        let actions = mapping.map_or([None; 26], Mapping::active);
        if let Ok(mut current) = self.shared.lock()
            && current.actions != actions
        {
            current.actions = actions;
            current.revision = current.revision.wrapping_add(1);
            current.tips = None;
        }
    }

    pub(crate) fn sync_tips(&self, owner: HWND, windows: &mut TipWindows) {
        let layout = self.shared.lock().ok().and_then(|mut state| {
            let session = state.tips.as_ref()?;
            if capture_foreground() != Some(session.document)
                || (session.layout.is_some() && !session.fresh())
            {
                state.tips = None;
                return None;
            }
            session.layout.clone().map(|layout| (session.id, layout))
        });
        let id = layout.as_ref().map(|&(id, _)| id);
        let displayed = windows.sync(owner, layout).is_ok();
        if let Some(id) = id {
            let acknowledged = self.shared.lock().is_ok_and(|mut state| {
                if let Some(session) = state.tips.as_mut().filter(|session| session.id == id)
                    && !session.selecting
                    && displayed
                    && capture_foreground() == Some(session.document)
                {
                    session.visible = true;
                    return true;
                }
                if state
                    .tips
                    .as_ref()
                    .is_some_and(|session| session.id == id && !session.selecting)
                {
                    state.tips = None;
                }
                false
            });
            if !acknowledged {
                windows.clear();
            }
        }
    }

    pub(crate) fn cancel_tips(&self) {
        if let Ok(mut state) = self.shared.lock() {
            state.tips = None;
        }
    }
}

impl Drop for KeyboardListener {
    fn drop(&mut self) {
        self.set_bindings(None);
        let _ = unsafe { PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0)) };
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn install(shared: Arc<Mutex<Bindings>>, tips_enabled: bool) -> Result<Hook> {
    let (sender, receiver) = sync_channel(1);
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
    std::thread::spawn(move || worker(&worker_binding, receiver));
    HOOK_STATE.set(Some(HookState {
        held: std::array::from_fn(|_| HeldShortcut::default()),
        escape: HeldShortcut::default(),
        alt: AltTap::default(),
        shared,
        sender,
        tips_enabled,
    }));
    Ok(Hook { _hook: hook })
}

fn worker(shared: &Mutex<Bindings>, receiver: Receiver<Work>) {
    let mut presentation: Option<(usize, TipTargets)> = None;
    loop {
        let request = match &presentation {
            Some(_) => receiver.recv_timeout(Duration::from_millis(125)),
            None => receiver.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        match request {
            Ok(Work::Direct(action, document, issued)) => {
                presentation = None;
                invoke_action(document, action, &|| {
                    shared
                        .lock()
                        .is_ok_and(|current| current.revision == issued)
                });
                finish_action(shared, None);
            }
            Ok(Work::Discover(id, document)) => {
                presentation = None;
                if let Some(actions) = tip_actions(shared, id)
                    && let Some(targets) = TipTargets::discover(document, &actions)
                    && let Ok(mut current) = shared.lock()
                    && let Some(session) = current.tips.as_mut().filter(|session| session.id == id)
                {
                    session.layout = Some(targets.tips().collect());
                    session.checked_at = Instant::now();
                    presentation = Some((id, targets));
                } else {
                    clear_tip(shared, id);
                }
            }
            Ok(Work::Select(id, key)) => {
                if let Some((_, targets)) = presentation.take().filter(|(shown, _)| *shown == id)
                    && tip_actions(shared, id)
                        .is_some_and(|actions| targets.still_current(&actions))
                {
                    targets.invoke(key, &|| {
                        shared.lock().is_ok_and(|state| {
                            state
                                .tips
                                .as_ref()
                                .is_some_and(|tip| tip.id == id && tip.selecting)
                        })
                    });
                }
                finish_action(shared, Some(id));
            }
            Err(RecvTimeoutError::Timeout) => {
                if let Some((id, targets)) = &presentation {
                    if tip_actions(shared, *id)
                        .is_some_and(|actions| targets.still_current(&actions))
                    {
                        if let Ok(mut state) = shared.lock()
                            && let Some(tip) =
                                state.tips.as_mut().filter(|session| session.id == *id)
                        {
                            tip.checked_at = Instant::now();
                        }
                    } else {
                        clear_tip(shared, *id);
                        presentation = None;
                    }
                }
            }
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
}

fn tip_actions(shared: &Mutex<Bindings>, id: usize) -> Option<[Option<ActionId>; 26]> {
    let state = shared.lock().ok()?;
    state.tips.as_ref().filter(|session| session.id == id)?;
    Some(state.actions)
}

fn clear_tip(shared: &Mutex<Bindings>, id: usize) {
    if let Ok(mut state) = shared.lock()
        && state.tips.as_ref().is_some_and(|session| session.id == id)
    {
        state.tips = None;
    }
}

fn finish_action(shared: &Mutex<Bindings>, selection: Option<usize>) {
    if let Ok(mut state) = shared.lock() {
        state.action_pending = false;
        if state
            .tips
            .as_ref()
            .is_some_and(|session| Some(session.id) == selection)
        {
            state.tips = None;
        }
    }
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
            slot.try_borrow_mut()
                .is_ok_and(|mut state| state.as_mut().is_some_and(|state| state.handle(event)))
        });
        if consumed {
            return LRESULT(1);
        }
    }
    unsafe { CallNextHookEx(None, code, word, pointer) }
}

impl HookState {
    fn handle(&mut self, event: &KBDLLHOOKSTRUCT) -> bool {
        if event.flags.contains(LLKHF_INJECTED) {
            return false;
        }
        let down = !event.flags.contains(LLKHF_UP);
        let vk = event.vkCode;
        if self.tips_enabled && is_alt(vk) {
            self.alt_event(usize::from(vk == u32::from(VK_RMENU.0)), down);
            return false;
        }
        self.alt.interrupt();
        let alt_down = event.flags.contains(LLKHF_ALTDOWN);
        let plain = [VK_CONTROL, VK_SHIFT, VK_LWIN, VK_RWIN]
            .into_iter()
            .all(|key| !key_down(u32::from(key.0)));
        if let Some(key) = letter_for_event(event) {
            let held = &mut self.held[key.index()];
            let first = down && matches!(*held, HeldShortcut::Released);
            let work = first
                .then(|| {
                    choose_work(&self.shared, key, plain, alt_down, || {
                        capture_foreground().filter(|document| document.is_handy())
                    })
                })
                .flatten();
            return held.update(down, plain, work, |work| {
                let tip = match work {
                    Work::Select(id, _) => Some(id),
                    _ => None,
                };
                let queued = (!alt_down || mask_alt_menu()) && self.sender.try_send(work).is_ok();
                if !queued {
                    finish_action(&self.shared, tip);
                }
                queued || tip.is_none()
            });
        }
        if vk == u32::from(VK_ESCAPE.0) {
            let cancel = down
                && self.shared.lock().is_ok_and(|mut state| {
                    state.tips.take().is_some_and(|session| {
                        plain
                            && !alt_down
                            && session.visible
                            && session.fresh()
                            && capture_foreground() == Some(session.document)
                    })
                });
            return self
                .escape
                .update(down, true, cancel.then_some(()), |()| true);
        }
        if down && let Ok(mut state) = self.shared.lock() {
            state.tips = None;
        }
        false
    }

    fn alt_event(&mut self, side: usize, down: bool) {
        if down && self.alt.is_held(side) {
            return;
        }
        let (eligible, cancel) = self.shared.lock().ok().map_or((None, false), |state| {
            let eligible = state
                .actions
                .iter()
                .any(Option::is_some)
                .then(capture_foreground)
                .flatten()
                .filter(|document| document.is_handy());
            let cancel = down
                && state
                    .tips
                    .as_ref()
                    .is_some_and(|session| Some(session.document) == eligible);
            (eligible, cancel)
        });
        let eligible = eligible.filter(|_| {
            let solitary = !(0x08..0xff).any(|vk| !is_alt(vk) && key_down(vk));
            solitary && (!down || mask_alt_menu())
        });
        if let Some((document, cancel)) = self.alt.alternate(side, down, eligible, cancel)
            && let Ok(mut state) = self.shared.lock()
            && state.actions.iter().any(Option::is_some)
        {
            if cancel {
                state.tips = None;
                return;
            }
            state.last_tip = state.last_tip.wrapping_add(1);
            let id = state.last_tip;
            state.tips = Some(TipSession {
                id,
                document,
                layout: None,
                visible: false,
                selecting: false,
                checked_at: Instant::now(),
            });
            if self.sender.try_send(Work::Discover(id, document)).is_err() {
                state.tips = None;
            }
        }
    }
}

fn is_alt(vk: u32) -> bool {
    [VK_MENU, VK_LMENU, VK_RMENU]
        .iter()
        .any(|alt| u32::from(alt.0) == vk)
}

fn key_down(vk: u32) -> bool {
    unsafe { GetAsyncKeyState(vk as i32) < 0 }
}

fn choose_work(
    shared: &Mutex<Bindings>,
    key: AltLetter,
    plain: bool,
    alt_down: bool,
    foreground: impl FnOnce() -> Option<ForegroundDocument>,
) -> Option<Work> {
    let mut current = shared.lock().ok()?;
    if current.action_pending {
        return None;
    }
    let direct = current.actions[key.index()].filter(|_| plain && alt_down);
    if direct.is_none() && current.tips.is_none() {
        return None;
    }
    let document = foreground();
    if let Some(tip) = current.tips.as_mut()
        && Some(tip.document) == document
        && plain
        && tip.visible
        && tip.fresh()
        && tip
            .layout
            .as_ref()
            .is_some_and(|layout| layout.iter().any(|tip| tip.key == key))
    {
        tip.layout = None;
        tip.visible = false;
        tip.selecting = true;
        let id = tip.id;
        current.action_pending = true;
        return Some(Work::Select(id, key));
    }
    current.tips = None;
    let work = Work::Direct(direct?, document?, current.revision);
    current.action_pending = true;
    Some(work)
}

fn letter_for_event(event: &KBDLLHOOKSTRUCT) -> Option<AltLetter> {
    if event.flags.contains(LLKHF_INJECTED) {
        return None;
    }
    AltLetter::from_scan(event.scanCode, event.flags.contains(LLKHF_EXTENDED))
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
    fn selects_only_a_displayed_shortcut_in_the_original_synthetic_document() {
        use crate::tips::Tip;
        let document = ForegroundDocument::fixture(1);
        let information = AltLetter::DEFAULT;
        let print = AltLetter::from_scan(0x19, false).unwrap();
        let optional = |key| Tip {
            key,
            bounds: Default::default(),
        };
        let mapping = Mapping::parse(concat!(
            "[actions.document_information]\nkey = 'Alt+I'\nenabled = true\n",
            "[actions.print]\nkey = 'Alt+P'\nenabled = true\n",
        ))
        .unwrap();
        let scene = |visible| {
            Mutex::new(Bindings {
                actions: mapping.active(),
                tips: Some(TipSession {
                    id: 9,
                    document,
                    layout: Some(Arc::from([optional(information), optional(print)])),
                    selecting: false,
                    visible,
                    checked_at: Instant::now(),
                }),
                ..Default::default()
            })
        };
        let focused = || Some(document);
        assert!(choose_work(&scene(false), print, true, false, focused).is_none());
        assert!(
            choose_work(&scene(true), print, true, false, || Some(
                ForegroundDocument::fixture(2)
            ))
            .is_none()
        );
        assert!(choose_work(&scene(true), print, false, false, focused).is_none());

        let shared = scene(true);
        assert!(matches!(choose_work(&shared, print, true, false, focused),
            Some(Work::Select(9, key)) if key == print));
        assert!(choose_work(&shared, print, true, false, focused).is_none());
        assert!(
            matches!(choose_work(&scene(true), information, true, true, focused),
            Some(Work::Select(9, key)) if key == information)
        );
        assert!(matches!(
            choose_work(
                &Mutex::new(Bindings {
                    actions: mapping.active(),
                    ..Default::default()
                }),
                information,
                true,
                true,
                focused
            ),
            Some(Work::Direct(ActionId::DocumentInformation, _, _))
        ));
    }

    #[test]
    fn english_and_ime_virtual_codes_share_the_physical_information_binding() {
        for key in [VK_I, VK_PROCESSKEY] {
            let event = KBDLLHOOKSTRUCT {
                vkCode: u32::from(key.0),
                scanCode: 0x17,
                flags: LLKHF_ALTDOWN,
                ..Default::default()
            };
            assert_eq!(letter_for_event(&event), Some(AltLetter::DEFAULT));
        }
    }

    #[test]
    fn ignores_injected_alt_i_and_masks_menu_with_an_unassigned_key_pair() {
        let injected = KBDLLHOOKSTRUCT {
            scanCode: 0x17,
            flags: LLKHF_ALTDOWN | LLKHF_INJECTED,
            ..Default::default()
        };
        assert_eq!(letter_for_event(&injected), None);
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

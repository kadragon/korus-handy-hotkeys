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
    PostThreadMessageW, SetWindowsHookExW, WH_KEYBOARD_LL, WH_MOUSE_LL, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEHWHEEL, WM_MOUSEWHEEL, WM_QUIT,
    WM_RBUTTONDOWN, WM_RBUTTONUP, WM_XBUTTONDOWN, WM_XBUTTONUP,
};
use windows::core::{Error, Owned, Result};

struct HookState {
    held: [HeldShortcut; 26],
    escape: HeldShortcut,
    alt: AltTap<(ForegroundDocument, InputContext)>,
    shared: Arc<Mutex<Bindings>>,
    sender: SyncSender<Work>,
    tips_enabled: bool,
}

#[derive(Default)]
struct Bindings {
    actions: [Option<ActionId>; 26],
    revision: usize,
    input_context: usize,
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
        self.checked_at.elapsed() <= Duration::from_secs(1)
    }
}

enum Work {
    Direct(ActionId, ForegroundDocument, RequestStamp),
    Discover(usize, ForegroundDocument),
    Select(usize, AltLetter, RequestStamp),
}

enum KeyRoute {
    Invoke(Work),
    Suppress,
}

struct RequestStamp {
    context: InputContext,
    deadline: Instant,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct InputContext {
    revision: usize,
    generation: usize,
}

impl RequestStamp {
    fn new(state: &Bindings, issued: Instant) -> Self {
        Self {
            context: state.context(),
            deadline: issued + Duration::from_millis(750),
        }
    }

    fn valid(&self, state: &Bindings, now: Instant) -> bool {
        state.context() == self.context && now <= self.deadline
    }
}

impl Bindings {
    fn context(&self) -> InputContext {
        InputContext {
            revision: self.revision,
            generation: self.input_context,
        }
    }

    fn invalidate_context(&mut self) {
        self.input_context = self.input_context.wrapping_add(1);
        self.tips = None;
    }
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
    _mouse_hook: Option<Owned<HHOOK>>,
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
        let presentation = self.shared.lock().ok().and_then(|state| {
            let session = state.tips.as_ref()?;
            let layout = session.layout.clone()?;
            Some((session.id, session.document, session.fresh(), layout))
        });
        let Some((id, document, fresh, layout)) = presentation else {
            windows.clear();
            return;
        };
        let ready = fresh
            && capture_foreground() == Some(document)
            && windows.sync(owner, Some((id, layout))).is_ok()
            && capture_foreground() == Some(document);
        let acknowledged = self.shared.lock().is_ok_and(|mut state| {
            let Some(session) = state.tips.as_mut().filter(|session| session.id == id) else {
                return false;
            };
            if session.selecting {
                return false;
            }
            if !ready {
                state.tips = None;
                return false;
            }
            session.visible = true;
            true
        });
        if !acknowledged {
            windows.clear();
        }
    }

    pub(crate) fn invalidate_context(&self) {
        if let Ok(mut state) = self.shared.lock() {
            state.invalidate_context();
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
    let mouse_hook = if tips_enabled {
        Some(unsafe {
            Owned::new(SetWindowsHookExW(
                WH_MOUSE_LL,
                Some(mouse_event),
                Some(HINSTANCE(module.0)),
                0,
            )?)
        })
    } else {
        None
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
    Ok(Hook {
        _hook: hook,
        _mouse_hook: mouse_hook,
    })
}

fn worker(shared: &Mutex<Bindings>, receiver: Receiver<Work>) {
    let mut presentation: Option<(usize, TipTargets)> = None;
    loop {
        let request = match &presentation {
            Some(_) => receiver.recv_timeout(Duration::from_millis(125)),
            None => receiver.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        match request {
            Ok(Work::Direct(action, document, stamp)) => {
                presentation = None;
                invoke_action(document, action, &|| {
                    shared
                        .lock()
                        .is_ok_and(|current| stamp.valid(&current, Instant::now()))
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
            Ok(Work::Select(id, key, stamp)) => {
                if let Some((_, targets)) = presentation.take().filter(|(shown, _)| *shown == id)
                    && tip_actions(shared, id)
                        .is_some_and(|actions| targets.still_current(&actions))
                {
                    targets.invoke(key, &|| {
                        shared.lock().is_ok_and(|state| {
                            stamp.valid(&state, Instant::now())
                                && state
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

unsafe extern "system" fn mouse_event(code: i32, word: WPARAM, pointer: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 && is_mouse_use(word.0 as u32) {
        HOOK_STATE.with(|slot| {
            if let Ok(mut state) = slot.try_borrow_mut()
                && let Some(state) = state.as_mut()
            {
                state.cancel_for_mouse();
            }
        });
    }
    unsafe { CallNextHookEx(None, code, word, pointer) }
}

fn is_mouse_use(message: u32) -> bool {
    matches!(
        message,
        WM_LBUTTONDOWN
            | WM_LBUTTONUP
            | WM_RBUTTONDOWN
            | WM_RBUTTONUP
            | WM_MBUTTONDOWN
            | WM_MBUTTONUP
            | WM_XBUTTONDOWN
            | WM_XBUTTONUP
            | WM_MOUSEWHEEL
            | WM_MOUSEHWHEEL
    )
}

impl HookState {
    fn cancel_for_mouse(&mut self) {
        self.alt.interrupt();
        if let Ok(mut current) = self.shared.lock() {
            current.invalidate_context();
        }
    }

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
            return held.update(down, plain, work, |route| {
                let KeyRoute::Invoke(work) = route else {
                    let _ = mask_alt_menu();
                    return true;
                };
                let tip = match work {
                    Work::Select(id, _, _) => Some(id),
                    _ => None,
                };
                let queued = (!alt_down || mask_alt_menu()) && self.sender.try_send(work).is_ok();
                if !queued {
                    finish_action(&self.shared, tip);
                }
                true
            });
        }
        if vk == u32::from(VK_ESCAPE.0) {
            let focused = (down && plain && !alt_down)
                .then(capture_foreground)
                .flatten();
            let cancel = down
                && self.shared.lock().is_ok_and(|mut state| {
                    state.tips.take().is_some_and(|session| {
                        session.visible && session.fresh() && focused == Some(session.document)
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
        let context = self
            .shared
            .lock()
            .ok()
            .filter(|state| !state.action_pending && state.actions.iter().any(Option::is_some))
            .map(|state| state.context());
        let eligible = context.and_then(|context| {
            let document = capture_foreground().filter(|document| {
                document.is_handy() && !(0x01..0xff).any(|vk| !is_alt(vk) && key_down(vk))
            })?;
            if down
                && !document.has_native_menu()
                && (capture_foreground() != Some(document) || !mask_alt_menu())
            {
                return None;
            }
            Some((document, context))
        });
        let cancel = down
            && self.shared.lock().is_ok_and(|state| {
                state
                    .tips
                    .as_ref()
                    .is_some_and(|session| Some((session.document, state.context())) == eligible)
            });
        if let Some(((document, context), cancel)) =
            self.alt.alternate(side, down, eligible, cancel)
            && let Ok(mut state) = self.shared.lock()
            && !state.action_pending
            && state.context() == context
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
) -> Option<KeyRoute> {
    let issued = Instant::now();
    let (stamp, busy, direct, displayed_tip) = {
        let mut state = shared.lock().ok()?;
        let busy = state.action_pending;
        let direct = state.actions[key.index()].filter(|_| plain && alt_down);
        if busy
            && state
                .tips
                .as_ref()
                .is_some_and(|session| !session.selecting)
        {
            state.tips = None;
        }
        if state.tips.is_none() && direct.is_none() {
            return None;
        }
        let displayed_tip = state
            .tips
            .as_ref()
            .filter(|tip| tip.visible)
            .map(|tip| tip.id);
        (
            RequestStamp::new(&state, issued),
            busy,
            direct,
            displayed_tip,
        )
    };
    let document = foreground();
    let mut current = shared.lock().ok()?;
    if !stamp.valid(&current, Instant::now()) {
        return None;
    }
    if busy || current.action_pending {
        return (direct.is_some() && document.is_some()).then_some(KeyRoute::Suppress);
    }
    if let Some(tip) = current.tips.as_mut()
        && Some(tip.document) == document
        && plain
        && tip.visible
        && Some(tip.id) == displayed_tip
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
        return Some(KeyRoute::Invoke(Work::Select(id, key, stamp)));
    }
    current.tips = None;
    let work = Work::Direct(direct?, document?, stamp);
    current.action_pending = true;
    Some(KeyRoute::Invoke(work))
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

        let unlisted = AltLetter::from_scan(0x13, false).unwrap();
        assert!(choose_work(&scene(true), unlisted, true, false, focused).is_none());
        let stale = scene(true);
        stale.lock().unwrap().tips.as_mut().unwrap().checked_at -= Duration::from_secs(2);
        assert!(choose_work(&stale, print, true, false, focused).is_none());

        let shared = scene(true);
        assert!(matches!(choose_work(&shared, print, true, false, focused),
            Some(KeyRoute::Invoke(Work::Select(9, key, _))) if key == print));
        assert!(choose_work(&shared, print, true, false, focused).is_none());
        assert!(
            matches!(choose_work(&scene(true), information, true, true, focused),
            Some(KeyRoute::Invoke(Work::Select(9, key, _))) if key == information)
        );
        let direct = Mutex::new(Bindings {
            actions: mapping.active(),
            ..Default::default()
        });
        assert!(choose_work(&direct, information, false, true, focused).is_none());
        assert!(matches!(
            choose_work(&direct, information, true, true, focused),
            Some(KeyRoute::Invoke(Work::Direct(
                ActionId::DocumentInformation,
                _,
                _
            )))
        ));
        let pending = scene(false);
        pending.lock().unwrap().action_pending = true;
        assert!(choose_work(&pending, information, true, false, focused).is_none());
        assert!(pending.lock().unwrap().tips.is_none());
        assert!(matches!(
            choose_work(&pending, information, true, true, focused),
            Some(KeyRoute::Suppress)
        ));
        assert!(matches!(
            choose_work(&pending, information, true, true, || {
                pending.lock().unwrap().action_pending = false;
                Some(document)
            }),
            Some(KeyRoute::Suppress)
        ));
        assert!(choose_work(&scene(false), print, true, false, focused).is_none());
        let session_not_yet_shown = scene(false);
        assert!(
            choose_work(&session_not_yet_shown, print, true, false, || {
                session_not_yet_shown
                    .lock()
                    .unwrap()
                    .tips
                    .as_mut()
                    .unwrap()
                    .visible = true;
                Some(document)
            })
            .is_none()
        );
    }

    #[test]
    fn queued_input_expires_and_does_not_survive_leaving_and_returning() {
        let mut state = Bindings::default();
        let issued = Instant::now();
        let stamp = RequestStamp::new(&state, issued);
        assert!(stamp.valid(&state, issued));
        assert!(!stamp.valid(&state, issued + Duration::from_secs(1)));
        state.invalidate_context();
        state.invalidate_context();
        assert!(!stamp.valid(&state, issued));
    }

    #[test]
    fn foreground_lookup_cannot_adopt_a_new_context_or_mapping() {
        let original = Mapping::default();
        let shared = Mutex::new(Bindings {
            actions: original.active(),
            ..Default::default()
        });
        let document = ForegroundDocument::fixture(1);
        let key = AltLetter::DEFAULT;
        assert!(
            choose_work(&shared, key, true, true, || {
                let mut state = shared.lock().unwrap();
                state.invalidate_context();
                state.invalidate_context();
                Some(document)
            })
            .is_none()
        );
        assert!(
            choose_work(&shared, key, true, true, || {
                let mut state = shared.lock().unwrap();
                let replacement =
                    Mapping::parse("[actions.recall]\nkey = 'Alt+I'\nenabled = true").unwrap();
                state.actions = replacement.active();
                state.revision += 1;
                Some(document)
            })
            .is_none()
        );
    }

    #[test]
    fn mouse_use_cancels_the_alt_tap_and_visible_tips() {
        let (sender, _) = sync_channel(1);
        let mut hook = HookState {
            held: std::array::from_fn(|_| HeldShortcut::default()),
            escape: HeldShortcut::default(),
            alt: AltTap::default(),
            shared: Arc::new(Mutex::new(Bindings::default())),
            sender,
            tips_enabled: true,
        };
        let doc = ForegroundDocument::fixture(1);
        let context = hook.shared.lock().unwrap().context();
        for message in [WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEWHEEL, WM_MOUSEHWHEEL] {
            assert!(is_mouse_use(message));
            hook.alt.alternate(0, true, Some((doc, context)), false);
            hook.shared.lock().unwrap().tips = Some(TipSession {
                id: 1,
                document: doc,
                layout: None,
                visible: true,
                selecting: false,
                checked_at: Instant::now(),
            });
            hook.cancel_for_mouse();
            assert!(
                hook.alt
                    .alternate(0, false, Some((doc, context)), false)
                    .is_none()
            );
            assert!(hook.shared.lock().unwrap().tips.is_none());
        }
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

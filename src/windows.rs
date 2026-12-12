use super::{ActionId, Button, DocumentAutomation, OpenResult, request_action, unique_button};
use crate::config::AltLetter;
use crate::tips::{DpiContext, Tip};
use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::Path;
use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationCacheRequest, IUIAutomationCondition,
    IUIAutomationElement, IUIAutomationInvokePattern, TreeScope_Descendants,
    UIA_BoundingRectanglePropertyId, UIA_ButtonControlTypeId, UIA_ControlTypePropertyId,
    UIA_InvokePatternId, UIA_IsDialogPropertyId, UIA_IsEnabledPropertyId,
    UIA_IsOffscreenPropertyId, UIA_NamePropertyId, UIA_WindowControlTypeId,
};
use windows::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled;
use windows::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, GA_ROOT, GA_ROOTOWNER, GUI_INMENUMODE, GUI_POPUPMENUMODE, GUI_SYSTEMMENUMODE,
    GUITHREADINFO, GW_OWNER, GetAncestor, GetClassNameW, GetForegroundWindow, GetGUIThreadInfo,
    GetMenu, GetWindow, GetWindowThreadProcessId, IsWindowVisible,
};
use windows::core::{BOOL, Owned, PCWSTR, PWSTR, w};

pub(super) fn open_document_information(window_handle: isize, process_id: u32) -> OpenResult {
    let Some(document) = capture_foreground() else {
        return OpenResult::Skipped;
    };
    if document.hwnd != window_handle || document.process_id != process_id {
        return OpenResult::Skipped;
    }
    invoke_action(document, ActionId::DocumentInformation, &|| true)
}

pub(super) fn invoke_action(
    document: ForegroundDocument,
    action: ActionId,
    active: &dyn Fn() -> bool,
) -> OpenResult {
    // All COM interfaces below are released before uninitializing this thread's apartment.
    let Ok(()) = (unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok() }) else {
        return OpenResult::Skipped;
    };
    let _apartment = Apartment;
    Automation::new(document, active).map_or(OpenResult::Skipped, |automation| {
        request_action(&automation, action)
    })
}

struct Apartment;

impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

struct Automation<'a> {
    client: IUIAutomation,
    button_type: IUIAutomationCondition,
    dialog: IUIAutomationCondition,
    expected: ForegroundDocument,
    active: &'a dyn Fn() -> bool,
    pinned: Option<&'a AnchoredTarget>,
}

impl<'a> Automation<'a> {
    fn new(
        expected: ForegroundDocument,
        active: &'a dyn Fn() -> bool,
    ) -> windows::core::Result<Self> {
        unsafe {
            let client: IUIAutomation =
                CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
            let button_type = client.CreatePropertyCondition(
                UIA_ControlTypePropertyId,
                &UIA_ButtonControlTypeId.0.into(),
            )?;
            let dialog = client.CreatePropertyCondition(UIA_IsDialogPropertyId, &true.into())?;
            Ok(Self {
                client,
                button_type,
                dialog,
                expected,
                active,
                pinned: None,
            })
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct ForegroundDocument {
    hwnd: isize,
    focus: isize,
    process_id: u32,
}

impl ForegroundDocument {
    pub(super) fn is_handy(self) -> bool {
        is_handy_process(self.process_id) == Some(true)
    }

    pub(crate) fn has_native_menu(self) -> bool {
        has_native_menu(HWND(self.hwnd as _))
    }

    #[cfg(test)]
    pub(crate) fn fixture(id: isize) -> Self {
        Self {
            hwnd: id,
            focus: id,
            process_id: 1,
        }
    }
}

pub(crate) fn has_native_menu(window: HWND) -> bool {
    unsafe { !GetMenu(window).is_invalid() }
}

pub(super) fn capture_foreground() -> Option<ForegroundDocument> {
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_invalid()
            || !IsWindowVisible(hwnd).as_bool()
            || !IsWindowEnabled(hwnd).as_bool()
            || GetWindow(hwnd, GW_OWNER).is_ok()
            || !has_class(hwnd, w!("XSViewBMSWndClass"))
        {
            return None;
        }

        let mut process_id = 0;
        let thread = GetWindowThreadProcessId(hwnd, Some(&mut process_id));
        if thread == 0 {
            return None;
        }
        let mut gui = GUITHREADINFO {
            cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        GetGUIThreadInfo(thread, &mut gui).ok()?;
        let menu_flags = GUI_INMENUMODE | GUI_SYSTEMMENUMODE | GUI_POPUPMENUMODE;
        if gui.hwndActive != hwnd
            || GetAncestor(gui.hwndFocus, GA_ROOT) != hwnd
            || (gui.flags & menu_flags).0 != 0
            || GetForegroundWindow() != hwnd
            || !IsWindowEnabled(hwnd).as_bool()
        {
            return None;
        }
        Some(ForegroundDocument {
            hwnd: hwnd.0 as isize,
            focus: gui.hwndFocus.0 as isize,
            process_id,
        })
    }
}

pub(crate) fn belongs_to_foreground(window: HWND) -> bool {
    unsafe {
        let foreground = GetForegroundWindow();
        let owner = GetAncestor(foreground, GA_ROOTOWNER);
        !owner.is_invalid() && GetAncestor(window, GA_ROOTOWNER) == owner
    }
}

struct Target {
    root: IUIAutomationElement,
    toolbar: IUIAutomationElement,
    button: IUIAutomationElement,
}

struct AnchoredTarget {
    tip: Tip,
    action: ActionId,
    target: Target,
}

struct NativeToolbar {
    handle: HWND,
    bounds: RECT,
    visible: bool,
    enabled: bool,
    buttons: Vec<(IUIAutomationElement, ButtonState)>,
}

#[derive(PartialEq)]
struct ButtonState {
    bounds: RECT,
    visible: bool,
    enabled: bool,
}

pub(crate) struct TipTargets {
    automation: Automation<'static>,
    toolbars: Vec<NativeToolbar>,
    cache: IUIAutomationCacheRequest,
    targets: Vec<AnchoredTarget>,
    _apartment: Apartment,
}

impl TipTargets {
    pub(crate) fn discover(
        document: ForegroundDocument,
        actions: &[Option<ActionId>; 26],
    ) -> Option<Self> {
        let _dpi = DpiContext::enter().ok()?;
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok().ok()? };
        let apartment = Apartment;
        let automation = Automation::new(document, &|| true).ok()?;
        automation.foreground_document()?;
        let root = automation.root(document)?;
        let cache = unsafe { automation.client.CreateCacheRequest().ok()? };
        for property in [
            UIA_BoundingRectanglePropertyId,
            UIA_IsEnabledPropertyId,
            UIA_IsOffscreenPropertyId,
        ] {
            unsafe { cache.AddProperty(property).ok()? };
        }
        let toolbars = automation.toolbar_snapshot(document, &cache)?;
        let targets = automation.anchors(&root, &toolbars, document, actions);
        automation.foreground_document()?;
        (!targets.is_empty()).then_some(Self {
            automation,
            toolbars,
            cache,
            targets,
            _apartment: apartment,
        })
    }

    pub(crate) fn tips(&self) -> impl Iterator<Item = Tip> + '_ {
        self.targets.iter().map(|target| target.tip)
    }

    pub(crate) fn still_current(&self, actions: &[Option<ActionId>; 26]) -> bool {
        let Ok(_dpi) = DpiContext::enter() else {
            return false;
        };
        let automation = &self.automation;
        let Some(document) = automation.foreground_document() else {
            return false;
        };
        let Some(root) = automation.root(document) else {
            return false;
        };
        let Some(toolbars) = automation.toolbar_snapshot(document, &self.cache) else {
            return false;
        };
        if !automation.same_toolbars(&self.toolbars, &toolbars) {
            return false;
        }
        let current = automation.anchors(&root, &toolbars, document, actions);
        self.targets.len() == current.len()
            && self.targets.iter().zip(current).all(|(old, current)| {
                old.tip == current.tip && automation.same_target(&old.target, &current.target)
            })
            && automation.foreground_document() == Some(document)
    }

    pub(crate) fn invoke(&self, key: AltLetter, active: &dyn Fn() -> bool) -> OpenResult {
        let Ok(_dpi) = DpiContext::enter() else {
            return OpenResult::Skipped;
        };
        let Some(target) = self.targets.iter().find(|target| target.tip.key == key) else {
            return OpenResult::Skipped;
        };
        let Ok(mut automation) = Automation::new(self.automation.expected, active) else {
            return OpenResult::Skipped;
        };
        automation.pinned = Some(target);
        request_action(&automation, target.action)
    }
}

impl Automation<'_> {
    fn toolbar_snapshot(
        &self,
        document: ForegroundDocument,
        cache: &IUIAutomationCacheRequest,
    ) -> Option<Vec<NativeToolbar>> {
        native_toolbars(HWND(document.hwnd as _))
            .into_iter()
            .map(|handle| unsafe {
                let mut bounds = RECT::default();
                windows::Win32::UI::WindowsAndMessaging::GetWindowRect(handle, &mut bounds).ok()?;
                let toolbar = self.client.ElementFromHandle(handle).ok()?;
                let buttons = toolbar
                    .FindAllBuildCache(TreeScope_Descendants, &self.button_type, cache)
                    .ok()?;
                let buttons = (0..buttons.Length().ok()?)
                    .map(|index| {
                        let button = buttons.GetElement(index).ok()?;
                        let state = ButtonState {
                            bounds: button.CachedBoundingRectangle().ok()?,
                            enabled: button.CachedIsEnabled().ok()?.as_bool(),
                            visible: !button.CachedIsOffscreen().ok()?.as_bool(),
                        };
                        Some((button, state))
                    })
                    .collect::<Option<Vec<_>>>()?;
                Some(NativeToolbar {
                    handle,
                    bounds,
                    visible: IsWindowVisible(handle).as_bool(),
                    enabled: IsWindowEnabled(handle).as_bool(),
                    buttons,
                })
            })
            .collect()
    }

    fn same_toolbars(&self, previous: &[NativeToolbar], current: &[NativeToolbar]) -> bool {
        previous.len() == current.len()
            && previous.iter().zip(current).all(|(old, new)| {
                old.handle == new.handle
                    && old.bounds == new.bounds
                    && old.enabled == new.enabled
                    && old.visible == new.visible
                    && old.buttons.len() == new.buttons.len()
                    && old.buttons.iter().zip(&new.buttons).all(
                        |((left, left_state), (right, right_state))| {
                            left_state == right_state
                                && unsafe {
                                    self.client
                                        .CompareElements(left, right)
                                        .is_ok_and(|same| same.as_bool())
                                }
                        },
                    )
            })
    }

    fn anchors(
        &self,
        root: &IUIAutomationElement,
        toolbars: &[NativeToolbar],
        document: ForegroundDocument,
        actions: &[Option<ActionId>; 26],
    ) -> Vec<AnchoredTarget> {
        actions
            .iter()
            .copied()
            .enumerate()
            .filter_map(|(index, action)| {
                let action = action?;
                let target = self.resolve_in(
                    root,
                    toolbars.iter().map(|bar| bar.handle),
                    document,
                    action,
                )?;
                self.prepare_invocation(&target)?;
                let bounds = target.bounds()?;
                Some(AnchoredTarget {
                    tip: Tip {
                        key: AltLetter::from_index(index),
                        bounds,
                    },
                    action,
                    target,
                })
            })
            .collect()
    }

    fn root(&self, document: ForegroundDocument) -> Option<IUIAutomationElement> {
        unsafe {
            let hwnd = HWND(document.hwnd as _);
            let root = self.client.ElementFromHandle(hwnd).ok()?;
            if root.CurrentNativeWindowHandle().ok()? != hwnd
                || root.CurrentProcessId().ok()? as u32 != document.process_id
                || root.CurrentControlType().ok()? != UIA_WindowControlTypeId
                || root.CurrentIsOffscreen().ok()?.as_bool()
                || !root.CurrentIsEnabled().ok()?.as_bool()
                || root
                    .FindAll(TreeScope_Descendants, &self.dialog)
                    .ok()?
                    .Length()
                    .ok()?
                    != 0
            {
                return None;
            }
            Some(root)
        }
    }
}

impl Target {
    fn bounds(&self) -> Option<RECT> {
        let bounds = unsafe { self.button.CurrentBoundingRectangle().ok()? };
        (bounds.left < bounds.right && bounds.top < bounds.bottom).then_some(bounds)
    }
}

impl DocumentAutomation for Automation<'_> {
    type Window = ForegroundDocument;
    type Target = Target;
    type Invocation = IUIAutomationInvokePattern;

    fn foreground_document(&self) -> Option<ForegroundDocument> {
        let actual = capture_foreground()?;
        (actual == self.expected && actual.is_handy() && (self.active)()).then_some(actual)
    }

    fn resolve(&self, document: ForegroundDocument, action: ActionId) -> Option<Target> {
        let root = self.root(document)?;
        let target = self.resolve_in(
            &root,
            native_toolbars(HWND(document.hwnd as _)),
            document,
            action,
        )?;
        if let Some(pinned) = self.pinned
            && (!self.same_target(&pinned.target, &target) || target.bounds()? != pinned.tip.bounds)
        {
            return None;
        }
        Some(target)
    }

    fn prepare_invocation(&self, target: &Target) -> Option<IUIAutomationInvokePattern> {
        unsafe { target.button.GetCurrentPatternAs(UIA_InvokePatternId).ok() }
    }

    fn same_target(&self, first: &Target, current: &Target) -> bool {
        [
            (&first.root, &current.root),
            (&first.toolbar, &current.toolbar),
            (&first.button, &current.button),
        ]
        .into_iter()
        .all(|(left, right)| unsafe {
            self.client
                .CompareElements(left, right)
                .is_ok_and(|same| same.as_bool())
        })
    }

    fn invoke(&self, invocation: IUIAutomationInvokePattern) -> OpenResult {
        match unsafe { invocation.Invoke() } {
            Ok(()) => OpenResult::Invoked,
            Err(_) => OpenResult::Uncertain,
        }
    }
}

impl Automation<'_> {
    fn resolve_in(
        &self,
        root: &IUIAutomationElement,
        toolbars: impl IntoIterator<Item = HWND>,
        document: ForegroundDocument,
        action: ActionId,
    ) -> Option<Target> {
        unsafe {
            // The toolbar can be nested under a native child absent from the UIA document tree.
            // Enumerating the native toolbar class also avoids depending on control ID 2.
            let mut name = self
                .client
                .CreatePropertyCondition(UIA_NamePropertyId, &action.label().into())
                .ok()?;
            if let Some(alias) = action.alternate_label() {
                let alias = self
                    .client
                    .CreatePropertyCondition(UIA_NamePropertyId, &alias.into())
                    .ok()?;
                name = self.client.CreateOrCondition(&name, &alias).ok()?;
            }
            let condition = self
                .client
                .CreateAndCondition(&self.button_type, &name)
                .ok()?;
            let mut matches = Vec::new();
            for handle in toolbars {
                let toolbar = self.client.ElementFromHandle(handle).ok()?;
                let buttons = toolbar.FindAll(TreeScope_Descendants, &condition).ok()?;
                for button_index in 0..buttons.Length().ok()? {
                    let button = buttons.GetElement(button_index).ok()?;
                    if toolbar.CurrentProcessId().ok()? as u32 != document.process_id
                        || button.CurrentProcessId().ok()? as u32 != document.process_id
                    {
                        return None;
                    }
                    matches.push(Button {
                        visible: IsWindowVisible(handle).as_bool()
                            && !toolbar.CurrentIsOffscreen().ok()?.as_bool()
                            && !button.CurrentIsOffscreen().ok()?.as_bool(),
                        enabled: IsWindowEnabled(handle).as_bool()
                            && toolbar.CurrentIsEnabled().ok()?.as_bool()
                            && button.CurrentIsEnabled().ok()?.as_bool(),
                        target: Target {
                            root: root.clone(),
                            toolbar: toolbar.clone(),
                            button,
                        },
                    });
                }
            }
            unique_button(matches)
        }
    }
}

fn native_toolbars(parent: HWND) -> Vec<HWND> {
    unsafe extern "system" fn collect(hwnd: HWND, state: LPARAM) -> BOOL {
        if has_class(hwnd, w!("ToolbarWindow32")) {
            // EnumChildWindows invokes this procedure synchronously with our vector pointer.
            unsafe { &mut *(state.0 as *mut Vec<HWND>) }.push(hwnd);
        }
        true.into()
    }

    let mut toolbars = Vec::new();
    unsafe {
        _ = EnumChildWindows(
            Some(parent),
            Some(collect),
            LPARAM((&mut toolbars as *mut _) as isize),
        );
    }
    toolbars
}

fn has_class(hwnd: HWND, class: PCWSTR) -> bool {
    let mut name = [0; 256];
    unsafe {
        let length = GetClassNameW(hwnd, &mut name) as usize;
        length > 0 && name[..length] == *class.as_wide()
    }
}

fn is_handy_process(process_id: u32) -> Option<bool> {
    unsafe {
        let process =
            Owned::new(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process_id).ok()?);
        let mut path = [0; 32768];
        let mut length = path.len() as u32;
        QueryFullProcessImageNameW(
            *process,
            PROCESS_NAME_WIN32,
            PWSTR(path.as_mut_ptr()),
            &mut length,
        )
        .ok()?;
        let path = OsString::from_wide(&path[..length as usize]);
        Some(
            Path::new(&path)
                .file_name()?
                .eq_ignore_ascii_case("XSAppr.exe"),
        )
    }
}

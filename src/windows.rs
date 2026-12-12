use super::{Button, DocumentAutomation, OpenResult, request_information, unique_button};
use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::Path;
use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationCondition, IUIAutomationElement,
    IUIAutomationInvokePattern, TreeScope_Descendants, UIA_ButtonControlTypeId,
    UIA_ControlTypePropertyId, UIA_InvokePatternId, UIA_IsDialogPropertyId, UIA_NamePropertyId,
    UIA_WindowControlTypeId,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetLastInputInfo, IsWindowEnabled, LASTINPUTINFO,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, GA_ROOT, GUI_INMENUMODE, GUI_POPUPMENUMODE, GUI_SYSTEMMENUMODE,
    GUITHREADINFO, GW_OWNER, GetAncestor, GetClassNameW, GetForegroundWindow, GetGUIThreadInfo,
    GetWindow, GetWindowThreadProcessId, IsWindowVisible,
};
use windows::core::{BOOL, Owned, PCWSTR, PWSTR, w};

const INFORMATION_BUTTON: &str = "문서정보·결재선·수신자 지정";

pub(super) fn open_document_information(window_handle: isize, process_id: u32) -> OpenResult {
    // All COM interfaces below are released before uninitializing this thread's apartment.
    let Ok(()) = (unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok() }) else {
        return OpenResult::Skipped;
    };
    let _apartment = Apartment;
    Automation::new(HWND(window_handle as _), process_id)
        .map_or(OpenResult::Skipped, |automation| {
            request_information(&automation)
        })
}

struct Apartment;

impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

struct Automation {
    client: IUIAutomation,
    button: IUIAutomationCondition,
    dialog: IUIAutomationCondition,
    hwnd: HWND,
    process_id: u32,
}

impl Automation {
    fn new(hwnd: HWND, process_id: u32) -> windows::core::Result<Self> {
        unsafe {
            let client: IUIAutomation =
                CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
            let button_type = client.CreatePropertyCondition(
                UIA_ControlTypePropertyId,
                &UIA_ButtonControlTypeId.0.into(),
            )?;
            let button_name =
                client.CreatePropertyCondition(UIA_NamePropertyId, &INFORMATION_BUTTON.into())?;
            let button = client.CreateAndCondition(&button_type, &button_name)?;
            let dialog = client.CreatePropertyCondition(UIA_IsDialogPropertyId, &true.into())?;
            Ok(Self {
                client,
                button,
                dialog,
                hwnd,
                process_id,
            })
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct ForegroundDocument {
    hwnd: HWND,
    focus: HWND,
    process_id: u32,
    last_input: u32,
}

struct Target {
    root: IUIAutomationElement,
    toolbar: IUIAutomationElement,
    button: IUIAutomationElement,
}

impl DocumentAutomation for Automation {
    type Window = ForegroundDocument;
    type Target = Target;
    type Invocation = IUIAutomationInvokePattern;

    fn foreground_document(&self) -> Option<ForegroundDocument> {
        unsafe {
            let hwnd = GetForegroundWindow();
            if hwnd.is_invalid()
                || hwnd != self.hwnd
                || !IsWindowVisible(hwnd).as_bool()
                || !IsWindowEnabled(hwnd).as_bool()
                || GetWindow(hwnd, GW_OWNER).is_ok()
                || !has_class(hwnd, w!("XSViewBMSWndClass"))
            {
                return None;
            }

            let mut process_id = 0;
            let thread = GetWindowThreadProcessId(hwnd, Some(&mut process_id));
            if thread == 0 || process_id != self.process_id || !is_handy_process(process_id)? {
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
            let mut input = LASTINPUTINFO {
                cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
                ..Default::default()
            };
            if !GetLastInputInfo(&mut input).as_bool() {
                return None;
            }
            Some(ForegroundDocument {
                hwnd,
                focus: gui.hwndFocus,
                process_id,
                last_input: input.dwTime,
            })
        }
    }

    fn resolve(&self, document: ForegroundDocument) -> Option<Target> {
        unsafe {
            let root = self.client.ElementFromHandle(document.hwnd).ok()?;
            if root.CurrentNativeWindowHandle().ok()? != document.hwnd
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

            // The toolbar can be nested under a native child absent from the UIA document tree.
            // Enumerating the native toolbar class also avoids depending on control ID 2.
            let mut matches = Vec::new();
            for handle in native_toolbars(document.hwnd) {
                let toolbar = self.client.ElementFromHandle(handle).ok()?;
                let buttons = toolbar.FindAll(TreeScope_Descendants, &self.button).ok()?;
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

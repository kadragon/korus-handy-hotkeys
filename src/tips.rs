use crate::config::AltLetter;
use std::sync::Arc;
use windows::Win32::Foundation::{COLORREF, HWND, RECT};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONULL, MONITORINFO, MonitorFromRect,
};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow,
    SetThreadDpiAwarenessContext,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, HWND_TOPMOST, LWA_ALPHA, SET_WINDOW_POS_FLAGS, SWP_NOACTIVATE,
    SWP_NOOWNERZORDER, SWP_SHOWWINDOW, SetLayeredWindowAttributes, SetWindowPos, WINDOW_STYLE,
    WS_BORDER, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::{Error, HSTRING, Result, w};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Tip {
    pub(crate) key: AltLetter,
    pub(crate) bounds: RECT,
}

pub(crate) type TipLayout = Arc<[Tip]>;

#[derive(Default)]
pub(crate) struct TipWindows {
    shown: Option<usize>,
    windows: Vec<Badge>,
}

impl TipWindows {
    pub(crate) fn sync(&mut self, owner: HWND, layout: Option<(usize, TipLayout)>) -> Result<()> {
        if self.shown == layout.as_ref().map(|(id, _)| *id) {
            return Ok(());
        }
        self.clear();
        if let Some((id, tips)) = layout {
            let _dpi = DpiContext::enter()?;
            let mut badges = Vec::new();
            let mut placed = Vec::new();
            for &tip in tips.iter() {
                let mut badge = Badge::new(owner, tip)?;
                badge.placement = avoid_overlap(badge.placement, badge.monitor, &placed)
                    .ok_or_else(Error::empty)?;
                placed.push(badge.placement);
                badges.push(badge);
            }
            for badge in &badges {
                badge.place(SWP_SHOWWINDOW)?;
            }
            self.windows = badges;
            self.shown = Some(id);
        }
        Ok(())
    }

    pub(crate) fn clear(&mut self) {
        self.shown = None;
        self.windows.clear();
    }
}

pub(crate) struct DpiContext(DPI_AWARENESS_CONTEXT);

impl DpiContext {
    pub(crate) fn enter() -> Result<Self> {
        let previous =
            unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        if previous.is_invalid() {
            return Err(Error::from_thread());
        }
        Ok(Self(previous))
    }
}

impl Drop for DpiContext {
    fn drop(&mut self) {
        unsafe { SetThreadDpiAwarenessContext(self.0) };
    }
}

struct Badge {
    window: HWND,
    placement: RECT,
    monitor: RECT,
}

impl Badge {
    fn new(owner: HWND, tip: Tip) -> Result<Self> {
        const CENTERED_TEXT: WINDOW_STYLE = WINDOW_STYLE(0x0001 | 0x0200);
        let mut monitor = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let screen = unsafe { MonitorFromRect(&tip.bounds, MONITOR_DEFAULTTONULL) };
        if !unsafe { GetMonitorInfoW(screen, &mut monitor) }.as_bool() {
            return Err(Error::from_thread());
        }
        let window = unsafe {
            CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_LAYERED | WS_EX_TRANSPARENT,
                w!("STATIC"),
                &HSTRING::from(String::from(tip.key)),
                WS_POPUP | WS_BORDER | CENTERED_TEXT,
                tip.bounds
                    .left
                    .clamp(monitor.rcMonitor.left, monitor.rcMonitor.right - 1),
                tip.bounds
                    .top
                    .clamp(monitor.rcMonitor.top, monitor.rcMonitor.bottom - 1),
                1,
                1,
                Some(owner),
                None,
                None,
                None,
            )?
        };
        let badge = Self {
            window,
            placement: placement(tip.bounds, monitor.rcMonitor, unsafe {
                GetDpiForWindow(window)
            }),
            monitor: monitor.rcMonitor,
        };
        unsafe { SetLayeredWindowAttributes(window, COLORREF(0), 255, LWA_ALPHA)? };
        Ok(badge)
    }

    fn place(&self, visibility: SET_WINDOW_POS_FLAGS) -> Result<()> {
        let rect = self.placement;
        unsafe {
            SetWindowPos(
                self.window,
                Some(HWND_TOPMOST),
                rect.left,
                rect.top,
                rect.right - rect.left,
                rect.bottom - rect.top,
                SWP_NOACTIVATE | SWP_NOOWNERZORDER | visibility,
            )
        }
    }
}

impl Drop for Badge {
    fn drop(&mut self) {
        let _ = unsafe { DestroyWindow(self.window) };
    }
}

fn placement(anchor: RECT, monitor: RECT, dpi: u32) -> RECT {
    let scale = |at_96: u32| (at_96 * dpi.max(96) / 96) as i32;
    let width = scale(56).min(monitor.right - monitor.left);
    let height = scale(22).min(monitor.bottom - monitor.top);
    let x = anchor.left + (anchor.right - anchor.left - width) / 2;
    let left = x.clamp(monitor.left, monitor.right - width);
    let top = anchor.bottom.clamp(monitor.top, monitor.bottom - height);
    RECT {
        left,
        top,
        right: left + width,
        bottom: top + height,
    }
}

fn avoid_overlap(preferred: RECT, monitor: RECT, placed: &[RECT]) -> Option<RECT> {
    let height = preferred.bottom - preferred.top;
    let below = (preferred.top..=monitor.bottom - height).step_by(height as usize);
    let above = (monitor.top..preferred.top)
        .rev()
        .skip((height - 1) as usize)
        .step_by(height as usize);
    below.chain(above).find_map(|top| {
        let bounds = RECT {
            top,
            bottom: top + height,
            ..preferred
        };
        placed
            .iter()
            .all(|other| {
                bounds.right <= other.left
                    || bounds.left >= other.right
                    || bounds.bottom <= other.top
                    || bounds.top >= other.bottom
            })
            .then_some(bounds)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anchors_full_chords_at_different_scaling_and_clamps_to_their_monitor() {
        let monitor = RECT {
            left: -1920,
            top: -100,
            right: 0,
            bottom: 980,
        };
        let near_edge = RECT {
            left: -20,
            top: 950,
            right: 0,
            bottom: 975,
        };
        assert_eq!(
            placement(near_edge, monitor, 144),
            RECT {
                left: -84,
                top: 947,
                right: 0,
                bottom: 980,
            }
        );
        let button = RECT {
            left: -900,
            top: 0,
            right: -860,
            bottom: 30,
        };
        assert_eq!(
            placement(button, monitor, 96),
            RECT {
                left: -908,
                top: 30,
                right: -852,
                bottom: 52,
            }
        );
    }

    #[test]
    fn adjacent_chords_have_separate_badges() {
        let monitor = RECT {
            left: 0,
            top: 0,
            right: 900,
            bottom: 700,
        };
        let first = RECT {
            left: 100,
            top: 100,
            right: 156,
            bottom: 122,
        };
        let second = RECT {
            left: 125,
            right: 181,
            ..first
        };
        let placed = avoid_overlap(second, monitor, &[first]).unwrap();
        assert_eq!(
            placed,
            RECT {
                top: 122,
                bottom: 144,
                ..second
            }
        );
    }

    #[test]
    #[ignore = "uses visible synthetic windows; run on a private desktop"]
    fn renders_and_dismisses_a_native_two_key_overlay() {
        use crate::windows::has_native_menu;
        use windows::Win32::UI::WindowsAndMessaging::{
            AppendMenuW, CreateMenu, GWL_EXSTYLE, GetForegroundWindow, GetWindowLongW,
            GetWindowRect, GetWindowTextW, IsWindow, IsWindowVisible, MF_STRING, SetMenu,
            WINDOW_EX_STYLE,
        };
        use windows::core::Owned;
        let _dpi = DpiContext::enter().unwrap();
        let owner = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                w!("Synthetic toolbar"),
                WS_POPUP,
                0,
                0,
                350,
                150,
                None,
                None,
                None,
                None,
            )
            .unwrap()
        };
        let owner = Badge {
            window: owner,
            placement: RECT::default(),
            monitor: RECT::default(),
        };
        let menu = unsafe { Owned::new(CreateMenu().unwrap()) };
        assert!(!has_native_menu(owner.window));
        unsafe {
            AppendMenuW(*menu, MF_STRING, 1, w!("Synthetic menu")).unwrap();
            SetMenu(owner.window, Some(*menu)).unwrap();
        }
        assert!(has_native_menu(owner.window));
        unsafe { SetMenu(owner.window, None).unwrap() };
        let focus = unsafe { GetForegroundWindow() };
        let mut overlay = TipWindows::default();
        overlay
            .sync(
                owner.window,
                Some((
                    1,
                    Arc::from([
                        Tip {
                            key: AltLetter::DEFAULT,
                            bounds: RECT {
                                left: 100,
                                top: 100,
                                right: 132,
                                bottom: 128,
                            },
                        },
                        Tip {
                            key: AltLetter::from_index(15),
                            bounds: RECT {
                                left: 133,
                                top: 100,
                                right: 165,
                                bottom: 128,
                            },
                        },
                    ]),
                )),
            )
            .unwrap();
        let mut handles = Vec::new();
        for (index, badge) in overlay.windows.iter().enumerate() {
            let window = badge.window;
            let mut name = [0; 16];
            let length = unsafe { GetWindowTextW(window, &mut name) } as usize;
            assert_eq!(
                String::from_utf16(&name[..length]).unwrap(),
                ["Alt+I", "Alt+P"][index]
            );
            let mut actual = RECT::default();
            unsafe { GetWindowRect(window, &mut actual).unwrap() };
            assert_eq!(actual, badge.placement);
            let style = unsafe { GetWindowLongW(window, GWL_EXSTYLE) } as u32;
            let flags = (WS_EX_NOACTIVATE | WS_EX_TRANSPARENT | WS_EX_LAYERED).0;
            assert_eq!(style & flags, flags);
            assert!(unsafe { IsWindowVisible(window) }.as_bool());
            handles.push(window);
        }
        assert_eq!(handles.len(), 2);
        assert_eq!(unsafe { GetForegroundWindow() }, focus);
        overlay.sync(owner.window, None).unwrap();
        assert!(
            handles
                .into_iter()
                .all(|window| !unsafe { IsWindow(Some(window)) }.as_bool())
        );
        assert!(!unsafe { IsWindowVisible(owner.window) }.as_bool());
    }
}

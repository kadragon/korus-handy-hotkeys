mod actions;
#[cfg(any(windows, test))]
mod config;
#[cfg(windows)]
mod keyboard;
#[cfg(windows)]
mod settings;
#[cfg(any(windows, test))]
mod shortcut;
#[cfg(windows)]
mod tips;
#[cfg(windows)]
mod tray;
#[cfg(windows)]
mod updates;
#[cfg(windows)]
mod windows;

#[cfg(windows)]
pub use keyboard::run_direct_shortcuts;
#[cfg(windows)]
pub use tray::run_tray;

pub use actions::ActionId;
pub mod release_manifest;

/// The result of requesting the information dialog once.
#[derive(Debug, PartialEq, Eq)]
pub enum OpenResult {
    Skipped,
    Invoked,
    /// UI Automation reported a failure after receiving the request. Do not retry it.
    Uncertain,
}

/// Requests the information dialog if the supplied HANDY document is still foreground.
/// Call from a thread without windows or an input hook, since UI Automation can block.
#[cfg(windows)]
pub fn open_document_information(window_handle: isize, process_id: u32) -> OpenResult {
    windows::open_document_information(window_handle, process_id)
}

#[cfg(any(windows, test))]
struct Button<T> {
    target: T,
    visible: bool,
    enabled: bool,
}

#[cfg(any(windows, test))]
fn unique_button<T>(matches: impl IntoIterator<Item = Button<T>>) -> Option<T> {
    let mut matches = matches.into_iter();
    let button = matches.next()?;
    (matches.next().is_none() && button.visible && button.enabled).then_some(button.target)
}

#[cfg(any(windows, test))]
trait DocumentAutomation {
    type Window: Copy + Eq;
    type Target;
    type Invocation;

    fn foreground_document(&self) -> Option<Self::Window>;
    fn resolve(&self, window: Self::Window, action: ActionId) -> Option<Self::Target>;
    fn prepare_invocation(&self, target: &Self::Target) -> Option<Self::Invocation>;
    fn same_target(&self, first: &Self::Target, current: &Self::Target) -> bool;
    fn invoke(&self, invocation: Self::Invocation) -> OpenResult;
}

#[cfg(any(windows, test))]
fn request_action(automation: &impl DocumentAutomation, action: ActionId) -> OpenResult {
    let Some(window) = automation.foreground_document() else {
        return OpenResult::Skipped;
    };
    let Some(target) = automation.resolve(window, action) else {
        return OpenResult::Skipped;
    };
    let Some(invocation) = automation.prepare_invocation(&target) else {
        return OpenResult::Skipped;
    };
    if automation.foreground_document() != Some(window) {
        return OpenResult::Skipped;
    }
    let Some(current) = automation.resolve(window, action) else {
        return OpenResult::Skipped;
    };
    if !automation.same_target(&target, &current)
        || automation.foreground_document() != Some(window)
    {
        return OpenResult::Skipped;
    }
    automation.invoke(invocation)
}

#[cfg(test)]
mod tests;

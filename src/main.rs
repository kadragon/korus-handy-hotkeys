#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    use std::process::ExitCode;
    use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MessageBoxW};
    use windows::core::{HSTRING, w};
    match korus_handy_hotkeys::run_tray() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            unsafe {
                MessageBoxW(
                    None,
                    &HSTRING::from(error.to_string()),
                    w!("KORUS Handy Hotkeys"),
                    MB_ICONERROR,
                )
            };
            ExitCode::FAILURE
        }
    }
}

#[cfg(not(windows))]
fn main() -> std::process::ExitCode {
    eprintln!("KORUS Handy Hotkeys requires Windows.");
    std::process::ExitCode::FAILURE
}

#[cfg(windows)]
fn main() -> windows::core::Result<()> {
    korus_handy_hotkeys::run_direct_shortcuts()
}

#[cfg(not(windows))]
fn main() -> std::process::ExitCode {
    eprintln!("KORUS Handy Hotkeys requires Windows.");
    std::process::ExitCode::FAILURE
}

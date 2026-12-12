#[cfg(windows)]
fn main() -> std::process::ExitCode {
    use korus_handy_hotkeys::{OpenResult, open_document_information};
    use std::process::ExitCode;

    let arguments: Vec<_> = std::env::args().skip(1).collect();
    let [command, handle, process] = arguments.as_slice() else {
        eprintln!("Usage: open_document_info --open-document-info <window-handle> <process-id>");
        return ExitCode::FAILURE;
    };
    let (Ok(handle), Ok(process)) = (handle.parse::<isize>(), process.parse::<u32>()) else {
        eprintln!("Use a decimal window handle and process ID.");
        return ExitCode::FAILURE;
    };
    if command != "--open-document-info" || handle <= 0 || process == 0 {
        return ExitCode::FAILURE;
    }

    match open_document_information(handle, process) {
        OpenResult::Skipped => {
            println!("No verified foreground target was available.");
            ExitCode::FAILURE
        }
        OpenResult::Invoked => {
            println!("UI Automation accepted the information request.");
            ExitCode::SUCCESS
        }
        OpenResult::Uncertain => {
            eprintln!("The outcome is uncertain. Check the window before continuing.");
            ExitCode::FAILURE
        }
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("This example requires Windows.");
}

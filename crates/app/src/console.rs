//! The release exe is a windowed app, so it has no console of its own. When
//! it is started from a terminal with a command (`ngplus backup ...`), it
//! attaches to that terminal so output shows up there.

/// Attaches to the parent process's console, if there is one.
pub fn attach() {
    #[cfg(windows)]
    {
        // SAFETY: AttachConsole has no memory-safety preconditions; it fails
        // harmlessly when there is no parent console or one is attached already.
        #[allow(unsafe_code)]
        unsafe {
            windows_sys::Win32::System::Console::AttachConsole(
                windows_sys::Win32::System::Console::ATTACH_PARENT_PROCESS,
            );
        }
    }
}

/// Whether the console stderr goes to understands colour codes. Turns them
/// on in the console if it can; a file or pipe gets plain text.
pub fn stderr_supports_color() -> bool {
    use std::io::IsTerminal;
    if !std::io::stderr().is_terminal() {
        return false;
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Console::{
            ENABLE_VIRTUAL_TERMINAL_PROCESSING, GetConsoleMode, GetStdHandle, STD_ERROR_HANDLE,
            SetConsoleMode,
        };
        // SAFETY: plain calls on the process's own stderr handle; `mode` is
        // a valid out pointer.
        #[allow(unsafe_code)]
        unsafe {
            let handle = GetStdHandle(STD_ERROR_HANDLE);
            let mut mode = 0;
            if GetConsoleMode(handle, &mut mode) == 0 {
                return false;
            }
            mode & ENABLE_VIRTUAL_TERMINAL_PROCESSING != 0
                || SetConsoleMode(handle, mode | ENABLE_VIRTUAL_TERMINAL_PROCESSING) != 0
        }
    }
    #[cfg(not(windows))]
    true
}

/// Command-line arguments. `--help` and `--version` print to the console,
/// so attach first when they are present.
pub fn args_for_clap() -> Vec<std::ffi::OsString> {
    let args: Vec<std::ffi::OsString> = std::env::args_os().collect();
    if args.len() > 1 {
        attach();
    }
    args
}

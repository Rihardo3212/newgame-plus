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

/// Command-line arguments. `--help` and `--version` print to the console,
/// so attach first when they are present.
pub fn args_for_clap() -> Vec<std::ffi::OsString> {
    let args: Vec<std::ffi::OsString> = std::env::args_os().collect();
    if args.len() > 1 {
        attach();
    }
    args
}

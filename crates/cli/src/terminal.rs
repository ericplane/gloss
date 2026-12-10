//! What the terminal can show: ANSI codes in a Windows console, the width of a line, and the
//! characters its font has.

use std::sync::atomic::{AtomicBool, Ordering};

/// Whether ANSI codes on stdout and stderr show as colours; set by [`init`].
static ANSI_STDOUT: AtomicBool = AtomicBool::new(true);
static ANSI_STDERR: AtomicBool = AtomicBool::new(true);

/// Turns on ANSI codes for stdout and stderr in a Windows console; call once, first thing.
pub fn init() {
    #[cfg(windows)]
    {
        ANSI_STDOUT.store(windows::enable_ansi(&std::io::stdout()), Ordering::Relaxed);
        ANSI_STDERR.store(windows::enable_ansi(&std::io::stderr()), Ordering::Relaxed);
    }
}

/// Whether ANSI codes on stdout show as colours, when stdout is a terminal.
pub fn ansi_stdout() -> bool {
    ANSI_STDOUT.load(Ordering::Relaxed)
}

/// Whether ANSI codes on stderr show as colours, when stderr is a terminal.
pub fn ansi_stderr() -> bool {
    ANSI_STDERR.load(Ordering::Relaxed)
}

/// The width of stderr in columns: the console window's, else `COLUMNS`, else 80.
pub fn stderr_columns() -> usize {
    console_columns()
        .or_else(|| std::env::var("COLUMNS").ok().and_then(|columns| columns.trim().parse().ok()))
        .filter(|&columns| columns > 0)
        .unwrap_or(80)
}

#[cfg(windows)]
fn console_columns() -> Option<usize> {
    windows::columns(&std::io::stderr())
}

#[cfg(not(windows))]
fn console_columns() -> Option<usize> {
    None
}

/// Whether the font likely has braille and `…`: not in the Linux or classic Windows console.
pub fn unicode() -> bool {
    let set = |name: &str| std::env::var_os(name).is_some_and(|value| !value.is_empty());
    if cfg!(windows) {
        set("WT_SESSION") || set("TERM_PROGRAM") || set("TERM")
    } else {
        !std::env::var("TERM").is_ok_and(|term| term == "linux")
    }
}

#[cfg(windows)]
mod windows {
    use std::os::windows::io::AsRawHandle;

    use windows_sys::Win32::System::Console::{
        CONSOLE_SCREEN_BUFFER_INFO, ENABLE_VIRTUAL_TERMINAL_PROCESSING, GetConsoleMode, GetConsoleScreenBufferInfo,
        SetConsoleMode,
    };

    /// Turns on ANSI codes in the console `stream` writes to; false if not a console or it can't.
    pub fn enable_ansi(stream: &impl AsRawHandle) -> bool {
        let handle = stream.as_raw_handle();
        let mut mode = 0;
        // SAFETY: `handle` is our own stdout or stderr; a non-console or null one just fails.
        unsafe {
            if GetConsoleMode(handle, &mut mode) == 0 {
                return false;
            }
            mode & ENABLE_VIRTUAL_TERMINAL_PROCESSING != 0
                || SetConsoleMode(handle, mode | ENABLE_VIRTUAL_TERMINAL_PROCESSING) != 0
        }
    }

    /// The width of the console window `stream` writes to, in columns.
    pub fn columns(stream: &impl AsRawHandle) -> Option<usize> {
        let mut info = CONSOLE_SCREEN_BUFFER_INFO::default();
        // SAFETY: as in `enable_ansi`; `info` is a buffer of the type the call fills.
        let found = unsafe { GetConsoleScreenBufferInfo(stream.as_raw_handle(), &mut info) } != 0;
        let width = i32::from(info.srWindow.Right) - i32::from(info.srWindow.Left) + 1;
        usize::try_from(width).ok().filter(|_| found)
    }
}

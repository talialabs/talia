//! Not in Rune: talia's second repair, see README.md.

use std::ffi::{OsStr, OsString};

/// Puts the name of the X authority file into the environment (`XAUTHORITY`) where it is not
/// there yet: the same `$HOME/.Xauthority` libXau would use.
///
/// Without the variable libXau's `XauFileName` writes that name into one buffer of the process,
/// which it frees and allocates without a lock. Every `xcb_connect` calls it, and at the start the
/// main thread (the event loop) and `rune-gpu-warm` (the DRI3 probe, then Mesa) connect at the same
/// moment: one frees what the other writes to, and glibc ends the process a little later
/// (`malloc_consolidate(): unaligned fastbin chunk detected`). With the variable there is no buffer.
///
/// Call it first in `main`. Once the process has a second thread it does nothing, because changing
/// the environment is only sound without one.
pub fn name_authority_file() {
    if std::env::var_os("DISPLAY").is_none_or(|display| display.is_empty())
        || std::env::var_os("XAUTHORITY").is_some()
    {
        return;
    }
    let Some(home) = std::env::var_os("HOME") else {
        // libXau has no name then either, and no buffer.
        return;
    };
    if !only_thread() {
        return;
    }
    // SAFETY: this is the only thread of the process, so nothing reads the environment meanwhile.
    #[allow(unsafe_code)]
    unsafe {
        std::env::set_var("XAUTHORITY", authority_file(&home));
    }
}

/// The name as libXau's `XauFileName` makes it.
fn authority_file(home: &OsStr) -> OsString {
    let mut name = if home == "/" { OsString::new() } else { home.to_owned() };
    name.push("/.Xauthority");
    name
}

/// Whether the calling thread is the only one. `false` where the system does not say.
fn only_thread() -> bool {
    std::fs::read_dir("/proc/self/task").is_ok_and(|threads| threads.count() == 1)
}

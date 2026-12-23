//! How many files, pipes and connections one process may have open.
//!
//! The usual limit is 1,024, and more is had only by asking: the system lets a
//! process raise its own (soft) limit up to a hard one, here a million. Node
//! does so at its start, to the hard limit, and every program it starts
//! inherits that. talia asks for less and gives the programs it starts the
//! limit it was started with: one that uses `select()` cannot take a number
//! above 1,023, and one that closes every number it could have open is slow
//! with a large limit.

use std::sync::OnceLock;

use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};

/// The limits this process was started with, once it has raised its own.
static STARTED_WITH: OnceLock<Rlimit> = OnceLock::new();

/// How many this process may have open. `None` is without a limit.
#[must_use]
pub fn limit() -> Option<u64> {
    getrlimit(Resource::Nofile).current
}

/// Raises the limit of this process to `most`, or to what the system allows
/// below that, and never lowers it. Call it when no program runs yet that this
/// process started. Gives the limit there is now.
pub fn raise(most: u64) -> Option<u64> {
    let before = getrlimit(Resource::Nofile);
    let current = before.current?;
    let mut wanted = before.maximum.unwrap_or(most).min(most);
    // macOS says that there is no hard limit and then refuses a large number.
    while wanted > current {
        let new = Rlimit {
            current: Some(wanted),
            maximum: before.maximum,
        };
        if setrlimit(Resource::Nofile, new).is_ok() {
            let _ = STARTED_WITH.set(before);
            break;
        }
        wanted /= 2;
    }
    limit()
}

/// Gives a program that was just started the limit this process was started
/// with. It has run for a moment by then, but opens nothing so early that this
/// could matter. Only Linux can do it; elsewhere the program keeps the larger
/// limit, as Node's do.
pub fn give_back(child: Option<u32>) {
    #[cfg(target_os = "linux")]
    if let Some(before) = STARTED_WITH.get()
        && let Some(pid) = child
            .and_then(|pid| i32::try_from(pid).ok())
            .and_then(rustix::process::Pid::from_raw)
    {
        // It may have ended already.
        let _ = rustix::process::prlimit(Some(pid), Resource::Nofile, *before);
    }
    #[cfg(not(target_os = "linux"))]
    let _ = child;
}

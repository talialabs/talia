//! How many files the server may have open. Node raises its limit to the most
//! it may have when it starts, and what it runs inherits that; the usual 1024
//! is soon gone (a tunnel of the preview alone takes two).

use nix::errno::Errno;
use nix::sys::resource::{RLIM_INFINITY, Resource, getrlimit, rlim_t, setrlimit};

/// Where Node's search ends when no most is named.
const UNNAMED: rlim_t = 1 << 20;

/// Raises the soft limit on open files to the hard one, as Node does.
///
/// # Errors
///
/// When the system says neither the limit nor takes the new one.
pub fn raise() -> Result<(), Errno> {
    let (soft, hard) = getrlimit(Resource::RLIMIT_NOFILE)?;
    if soft == hard {
        return Ok(());
    }
    if hard != RLIM_INFINITY {
        return setrlimit(Resource::RLIMIT_NOFILE, hard, hard);
    }
    // macOS names no most and takes no "infinite": the largest it takes.
    let (mut taken, mut refused) = (soft, UNNAMED);
    while taken + 1 < refused {
        let middle = taken + (refused - taken) / 2;
        match setrlimit(Resource::RLIMIT_NOFILE, middle, hard) {
            Ok(()) => taken = middle,
            Err(_) => refused = middle,
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_server_may_open_as_many_files_as_it_is_allowed() -> Result<(), Errno> {
        raise()?;
        let (soft, hard) = getrlimit(Resource::RLIMIT_NOFILE)?;
        assert!(soft == hard || hard == RLIM_INFINITY, "{soft} of {hard}");
        Ok(())
    }
}

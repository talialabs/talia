//! Whether a browser runs, which then has cookies that are not on the disk yet (`isSourceRunning`).

use std::ffi::OsString;
use std::fs::File;
use std::io::ErrorKind;
use std::net::{IpAddr, ToSocketAddrs as _};
use std::path::Path;

use rustix::process::{Flock, FlockType, Pid, fcntl_getlk, test_kill_process};

use super::Computer;

/// `os.hostname()`.
pub(super) fn host_name() -> String {
    rustix::system::uname()
        .nodename()
        .to_string_lossy()
        .into_owned()
}

/// `HostProcess.Addresses`: those of the interfaces, and those that the computer's own name leads to
/// (on Debian 127.0.1.1, which no interface has and Firefox writes).
pub(super) fn addresses() -> Vec<IpAddr> {
    use nix::net::if_::InterfaceFlags;
    let up = InterfaceFlags::IFF_UP | InterfaceFlags::IFF_RUNNING;
    let own = nix::ifaddrs::getifaddrs().into_iter().flatten();
    let own = own.filter(|one| one.flags.contains(up)).filter_map(|one| {
        let address = one.address?;
        let v4 = address.as_sockaddr_in().map(|at| IpAddr::from(at.ip()));
        v4.or_else(|| address.as_sockaddr_in6().map(|at| IpAddr::from(at.ip())))
    });
    let mut all: Vec<IpAddr> = own.collect();
    let named = (host_name().as_str(), 0).to_socket_addrs();
    all.extend(named.into_iter().flatten().map(|at| at.ip()));
    all
}

/// Only "there is no such process" says that it is over; one that may not be asked is there. A number
/// that cannot be read counts as one that runs.
fn is_alive(pid: &str) -> bool {
    if pid.is_empty() || !pid.bytes().all(|digit| digit.is_ascii_digit()) {
        return true;
    }
    let pid = pid.parse().ok().and_then(Pid::from_raw);
    pid.is_none_or(|pid| test_kill_process(pid) != Err(rustix::io::Errno::SRCH))
}

fn link(path: &Path) -> std::io::Result<String> {
    let target = std::fs::read_link(path)?;
    Ok(OsString::from(target).to_string_lossy().into_owned())
}

/// `SingletonLock` is a link to `host-pid` for as long as a Chromium runs, and after a crash.
pub(super) fn chromium(folder: &Path, computer: &Computer) -> bool {
    match link(&folder.join("SingletonLock")) {
        // On another computer, with this home over the network, nobody can look.
        Ok(target) => target.rsplit_once('-').is_none_or(|(host, pid)| {
            host.is_empty() || host != computer.host_name || is_alive(pid)
        }),
        Err(error) => error.kind() != ErrorKind::NotFound,
    }
}

/// `lock` is a link to `address:+pid`, where there can be links; `.parentlock` stays behind, and the
/// lock on it says whether it is in use.
pub(super) fn firefox(profile: &Path, computer: &Computer) -> bool {
    let is_linked = link(&profile.join("lock")).is_ok_and(|target| {
        target.rsplit_once(':').is_none_or(|(address, pid)| {
            let is_own = { address.parse() }
                .is_ok_and(|address: IpAddr| (computer.addresses)().contains(&address));
            !is_own || is_alive(pid.strip_prefix('+').unwrap_or(pid))
        })
    });
    is_linked || is_locked(&profile.join(".parentlock"))
}

/// Asks who holds the file, without taking the lock: upstream takes it for a moment, through Python,
/// and a Firefox that starts right then would be told that it runs already.
fn is_locked(file: &Path) -> bool {
    std::fs::metadata(file).is_ok_and(|about| about.is_file())
        && File::open(file).is_ok_and(|file| {
            let whole = Flock::from(FlockType::WriteLock);
            matches!(fcntl_getlk(&file, &whole), Ok(Some(_)))
        })
}

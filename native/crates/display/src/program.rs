//! The web engine's program (`native/web-linux`), which the app carries in itself: the updater puts
//! the app in its place as one file, and this one always fits it.

use std::fs::File;
use std::io::{self, Write as _};
use std::os::fd::{AsRawFd as _, OwnedFd};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt as _;
use std::process::{Child, Command, Stdio};

use crate::Way;

static PROGRAM: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/web-engine"));

/// Whether this build has it.
#[must_use]
pub fn is_there() -> bool {
    !PROGRAM.is_empty()
}

/// Starts it with a display of its own, the one `way` goes to, and the script that runs before a page's. With
/// `is_app` the page is an MCP app. The
/// stream takes and gives lines, see `main.c`.
///
/// # Errors
/// When the system starts no program that is not on a disk.
pub fn start(way: Way, script: &str, is_app: bool) -> io::Result<(Child, UnixStream)> {
    let flags = rustix::fs::MemfdFlags::CLOEXEC;
    let mut file = File::from(rustix::fs::memfd_create("talia-web", flags)?);
    file.write_all(PROGRAM)?;
    let (ours, line) = UnixStream::pair()?;
    let mut command = Command::new(format!("/proc/self/fd/{}", file.as_raw_fd()));
    command
        .arg0("talia-web")
        .arg(script)
        .args(is_app.then_some("app"))
        .env("WAYLAND_SOCKET", "0")
        .env("GDK_BACKEND", "wayland")
        // Signs come made up, and nothing of the page is told to the desktop.
        .env("GTK_IM_MODULE", "gtk-im-context-simple")
        .env("NO_AT_BRIDGE", "1")
        .stdin(Stdio::from(OwnedFd::from(way.stream)))
        .stdout(Stdio::from(OwnedFd::from(line)));
    for other in ["DISPLAY", "WAYLAND_DISPLAY", "GTK_MODULES"] {
        command.env_remove(other);
    }
    // The program itself takes the socket first; those it starts have only the name.
    if let Some(name) = way.helpers {
        command.env("WAYLAND_DISPLAY", name);
    }
    // GDK asks for one though it is given the connection.
    if std::env::var_os("XDG_RUNTIME_DIR").is_none() {
        command.env("XDG_RUNTIME_DIR", std::env::temp_dir());
    }
    Ok((command.spawn()?, ours))
}

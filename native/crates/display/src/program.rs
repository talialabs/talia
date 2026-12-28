//! The web engine's program (`native/web-linux`), which the app carries in itself: the updater puts
//! the app in its place as one file, and this one always fits it.

use std::fs::File;
use std::io::{self, Write as _};
use std::os::fd::{AsRawFd as _, OwnedFd};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt as _;
use std::path::Path;
use std::process::{Child, Command, Stdio};

use crate::Way;

static PROGRAM: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/web-engine"));

/// Whether this build has it.
#[must_use]
pub fn is_there() -> bool {
    !PROGRAM.is_empty()
}

/// What it is started for.
#[derive(Clone, Copy, Debug)]
pub enum Does<'a> {
    /// One page, with the script that runs before the page's own. See `main.c`.
    Page(&'a str),
    /// The same for an MCP app, in the engine's sandbox or, where there is none, without.
    App(&'a str, bool),
    /// A browser's tabs (`tabs.c`), whose profile is kept in this folder, or nowhere, and whose
    /// downloads come into the other one.
    Tabs(Option<&'a Path>, &'a Path),
    /// To see whether a page has a sandbox here (`box.c`).
    Box,
}

/// Starts it with a display of its own, the one `way` goes to. The stream takes and gives lines.
///
/// # Errors
/// When the system starts no program that is not on a disk.
pub fn start(way: Way, does: Does<'_>) -> io::Result<(Child, UnixStream)> {
    let flags = rustix::fs::MemfdFlags::CLOEXEC;
    let mut file = File::from(rustix::fs::memfd_create("talia-web", flags)?);
    file.write_all(PROGRAM)?;
    let (ours, line) = UnixStream::pair()?;
    let mut command = Command::new(format!("/proc/self/fd/{}", file.as_raw_fd()));
    command.arg0("talia-web");
    match does {
        Does::Page(script) => command.arg(script),
        Does::App(script, true) => command.args([script, "app"]),
        Does::App(script, false) => command.args([script, "app", "bare"]),
        Does::Tabs(folder, downloads) => command
            .arg("tabs")
            .arg(folder.unwrap_or(Path::new("")))
            .arg(downloads),
        Does::Box => command.arg("box"),
    };
    // The engine leaves the sandbox out where this is set: nothing is run so unasked.
    command.env_remove("WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS");
    command.env_remove("WEBKIT_FORCE_SANDBOX");
    command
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

//! What a desktop app hands the server it starts (`--bootstrap-fd`): one line of
//! JSON, secrets among it, on a file descriptor the server inherits. Upstream:
//! `bootstrap.ts`, `contracts/desktopBootstrap.ts`.
//!
//! Nothing of the line is ever logged or put into a message. The descriptor is
//! closed once it is taken, so that no program the server starts gets it.

use std::fmt;
use std::fs::File;
use std::io::{self, ErrorKind, Read as _, Write as _};
use std::os::fd::RawFd;
use std::os::unix::fs::OpenOptionsExt as _;
use std::process::{Command, Stdio};
use std::time::Duration;

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::fs::OFlags;
use serde::Deserialize;
use talia_prims::Clock;

/// How long upstream waits for the line.
pub(crate) const WAIT: Duration = Duration::from_secs(1);
/// Far more than a line of these, and less than a pipe holds.
const LONGEST: usize = 60 * 1024;
/// Names the process whose standard input has the line: the one that read it,
/// run again.
const HANDED: &str = "TALIA_BOOTSTRAP_HANDED";

#[derive(Deserialize)]
enum Mode {
    #[serde(rename = "desktop")]
    Desktop,
}

/// `DesktopBackendBootstrap`, without what talia does not have: telemetry and
/// browser channels, updates of the app, a resource monitor and OTLP export.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Envelope {
    #[allow(dead_code, reason = "a line without it is not the app's")]
    mode: Mode,
    pub no_browser: bool,
    pub port: std::num::NonZeroU16,
    pub t3_home: Option<String>,
    pub host: String,
    pub desktop_bootstrap_token: String,
    pub desktop_bootstrap_secret: Option<String>,
    pub desktop_readiness_secret: Option<String>,
    pub tailscale_serve_enabled: bool,
    pub tailscale_serve_port: std::num::NonZeroU16,
}

/// The line as it came, for the program's next run.
#[derive(Clone)]
pub struct Line(String);

impl fmt::Debug for Line {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Line(<redacted>)")
    }
}

impl Line {
    /// Puts the line where `again`, which takes this process's place, reads it:
    /// the descriptor it came on is closed by then.
    pub fn hand_to(&self, again: &mut Command) -> io::Result<()> {
        let (from, mut to) = io::pipe()?;
        // The pipe holds it all before anybody reads.
        writeln!(to, "{}", self.0)?;
        again
            .stdin(Stdio::from(from))
            .env(HANDED, std::process::id().to_string());
        Ok(())
    }
}

/// The descriptor to read where `named` is asked for: standard input, when an
/// earlier run of this process put the line there.
pub(crate) fn descriptor(named: i64, env: &dyn Fn(&str) -> Option<String>) -> i64 {
    match env(HANDED) == Some(std::process::id().to_string()) {
        true => 0,
        false => named,
    }
}

/// The line on `fd`; none when the descriptor is not open, ends without one, or
/// says nothing in `wait`. It can be asked for once.
pub(crate) fn read(
    fd: i64,
    wait: Duration,
    clock: &dyn Clock,
) -> Result<Option<(Envelope, Line)>, String> {
    let Some(fd) = RawFd::try_from(fd).ok().filter(|fd| *fd >= 0) else {
        return Ok(None);
    };
    // They cannot be closed, and talia would read its own output.
    if fd == 1 || fd == 2 {
        return Err(format!(
            "File descriptor {fd} is where talia writes: no bootstrap envelope is read from it."
        ));
    }
    let Some(source) = take(fd)? else {
        return Ok(None);
    };
    let line = first_line(&source, wait, clock).map_err(|error| {
        format!("Failed to read bootstrap envelope from file descriptor {fd}: {error}")
    })?;
    let Some(line) = line else {
        return Ok(None);
    };
    // Not the reader's error, which may quote a secret.
    let envelope = talia_json::from_str(&line)
        .map_err(|_| format!("Failed to decode bootstrap envelope from file descriptor {fd}."))?;
    Ok(Some((envelope, Line(line))))
}

/// What `fd` holds, on a descriptor of talia's own, which is closed on the next
/// exec; the inherited one is gone. None when `fd` is not open.
fn take(fd: RawFd) -> Result<Option<File>, String> {
    let source = match open(fd) {
        Ok(source) => source,
        Err(error) if is_not_open(&error) => return Ok(None),
        Err(error) => {
            return Err(format!(
                "Failed to open bootstrap input stream for file descriptor {fd}: {error}"
            ));
        }
    };
    let closed = match fd {
        // Nothing may take the standard input's number.
        0 => File::open("/dev/null").and_then(|null| Ok(nix::unistd::dup2_stdin(null)?)),
        _ => nix::unistd::close(fd).map_err(io::Error::from),
    };
    closed.map_err(|error| format!("Failed to close file descriptor {fd}: {error}"))?;
    Ok(Some(source))
}

/// Linux has no name for a descriptor that is not open; a Mac says `EBADF`.
fn is_not_open(error: &io::Error) -> bool {
    let bad = rustix::io::Errno::BADF.raw_os_error();
    error.kind() == ErrorKind::NotFound || error.raw_os_error() == Some(bad)
}

fn open(fd: RawFd) -> io::Result<File> {
    // Without waiting for a writer, which a named pipe would.
    let by_name = File::options()
        .read(true)
        .custom_flags(OFlags::NONBLOCK.bits().cast_signed())
        .open(format!("/dev/fd/{fd}"));
    match by_name {
        // Linux cannot open a socket by its name, and Node, and so Electron,
        // makes one for a `stdio: "pipe"`. macOS duplicates when it opens.
        #[cfg(target_os = "linux")]
        Err(error) if not_by_name(&error) => duplicate(fd),
        by_name => by_name,
    }
}

/// The errors on which upstream reads the descriptor itself.
#[cfg(target_os = "linux")]
fn not_by_name(error: &io::Error) -> bool {
    use rustix::io::Errno;

    [Errno::NXIO, Errno::INVAL, Errno::PERM, Errno::ACCESS]
        .iter()
        .any(|errno| error.raw_os_error() == Some(errno.raw_os_error()))
}

/// A second descriptor of `fd`, which the kernel hands over.
#[cfg(target_os = "linux")]
fn duplicate(fd: RawFd) -> io::Result<File> {
    use rustix::process::{PidfdFlags, PidfdGetfdFlags, getpid, pidfd_getfd, pidfd_open};

    let own = pidfd_open(getpid(), PidfdFlags::empty())?;
    Ok(File::from(pidfd_getfd(&own, fd, PidfdGetfdFlags::empty())?))
}

/// The first line of `source`, or all it has at its end; none when it ends
/// empty, or `wait` passes first. No read is left waiting behind.
fn first_line(mut source: &File, wait: Duration, clock: &dyn Clock) -> io::Result<Option<String>> {
    let deadline = clock.monotonic() + wait;
    let mut line = Vec::new();
    let mut chunk = [0; 4096];
    while !line.contains(&b'\n') && line.len() < LONGEST {
        let left = deadline.saturating_sub(clock.monotonic());
        let left = Timespec::try_from(left).map_err(io::Error::other)?;
        match poll(&mut [PollFd::new(source, PollFlags::IN)], Some(&left)) {
            Ok(0) => return Ok(None),
            Ok(_) => {}
            Err(rustix::io::Errno::INTR) => continue,
            Err(error) => return Err(error.into()),
        }
        match source.read(&mut chunk) {
            Ok(0) => break,
            Ok(read) => line.extend(chunk.iter().take(read)),
            Err(error)
                if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {}
            Err(error) => return Err(error),
        }
    }
    if line.is_empty() {
        return Ok(None);
    }
    let end = line.iter().position(|byte| *byte == b'\n');
    line.truncate(end.unwrap_or(line.len()).min(LONGEST));
    let line = String::from_utf8(line).map_err(|_| io::Error::from(ErrorKind::InvalidData))?;
    Ok(Some(line.trim_end_matches('\r').to_owned()))
}

#[cfg(test)]
mod tests {
    use std::os::fd::{IntoRawFd as _, OwnedFd};
    use std::os::unix::net::UnixStream;

    use talia_prims::SystemClock;

    use super::*;

    const LINE: &str = r#"{"mode":"desktop","noBrowser":true,"port":3999,"host":"127.0.0.1","desktopBootstrapToken":"a-token","tailscaleServeEnabled":false,"tailscaleServePort":443,"desktopBrowserFd":7}"#;

    /// `read` of a descriptor that is given away to it.
    fn given(fd: impl Into<OwnedFd>, wait: Duration) -> Result<Option<Envelope>, String> {
        let fd = fd.into().into_raw_fd();
        let read = read(fd.into(), wait, &SystemClock::new())?;
        Ok(read.map(|(envelope, _)| envelope))
    }

    /// What `read` makes of a pipe that had `written` in it and was closed.
    fn piped(written: &str) -> Result<Option<Envelope>, String> {
        let (from, mut to) = io::pipe().unwrap();
        to.write_all(written.as_bytes()).unwrap();
        drop(to);
        given(from, Duration::from_secs(60))
    }

    #[test]
    fn the_first_line_is_the_envelope() {
        for written in [LINE.to_owned(), format!("{LINE}\r\nmore\n")] {
            let envelope = piped(&written).unwrap().unwrap();
            assert_eq!(envelope.port.get(), 3999);
            assert_eq!(envelope.desktop_bootstrap_token, "a-token");
            assert_eq!(envelope.desktop_bootstrap_secret, None);
            assert!(envelope.no_browser);
        }
    }

    #[test]
    fn a_socket_is_read_as_a_pipe_is() {
        let (theirs, mut ours) = UnixStream::pair().unwrap();
        writeln!(ours, "{LINE}").unwrap();
        // The other end stays open, as an app's does.
        let envelope = given(theirs, Duration::from_secs(60)).unwrap().unwrap();
        assert_eq!(envelope.port.get(), 3999);
    }

    #[test]
    fn a_file_is_read_and_no_longer_held() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().canonicalize().unwrap().join("envelope");
        std::fs::write(&path, LINE).unwrap();
        let file = File::open(&path).unwrap();
        assert!(given(file, WAIT).unwrap().is_some());
        if cfg!(target_os = "linux") {
            let held = std::fs::read_dir("/proc/self/fd")
                .unwrap()
                .filter_map(|entry| std::fs::read_link(entry.ok()?.path()).ok())
                .any(|held| held == path);
            assert!(!held);
        }
    }

    #[test]
    fn the_line_is_not_shown() {
        let shown = format!("{:?}", Line(LINE.to_owned()));
        assert!(!shown.contains("a-token"), "{shown}");
    }

    #[test]
    fn a_line_that_is_not_one_is_refused_without_being_quoted() {
        let wrong = [
            "\n".to_owned(),
            "a-secret".to_owned(),
            LINE.replace("\"desktop\",", "\"web\","),
            LINE.replace("\"port\":3999,", ""),
            LINE.replace("3999", "0"),
            LINE.replace("\"a-token\"", "1234"),
        ];
        for written in wrong {
            let error = piped(&written).err().unwrap();
            assert!(error.starts_with("Failed to decode"), "{error}");
            assert!(
                !error.contains("secret") && !error.contains("1234"),
                "{error}"
            );
        }
    }

    #[test]
    fn nothing_to_read_is_no_envelope() {
        let clock = SystemClock::new();
        assert!(piped("").unwrap().is_none());
        assert!(read(-1, WAIT, &clock).unwrap().is_none());
        assert!(read(987_654, WAIT, &clock).unwrap().is_none());
        assert!(read(2, WAIT, &clock).is_err());
        // Nobody writes, and nobody is waited for.
        let (from, to) = io::pipe().unwrap();
        assert!(given(from, Duration::ZERO).unwrap().is_none());
        drop(to);
    }
}

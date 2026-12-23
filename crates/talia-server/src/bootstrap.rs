//! What a desktop app hands the server it starts (`--bootstrap-fd`): one line of
//! JSON, secrets among it, on a file descriptor the server inherits. Upstream:
//! `bootstrap.ts`, `contracts/desktopBootstrap.ts`.
//!
//! Nothing of the line is ever logged or put into a message.

use std::fs::File;
use std::io::{BufRead as _, BufReader, ErrorKind, Read};
use std::sync::mpsc;
use std::time::Duration;

use serde::Deserialize;

/// How long upstream waits for the line.
pub(crate) const WAIT: Duration = Duration::from_secs(1);
/// Far more than a line of these.
const LONGEST: u64 = 64 * 1024;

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

/// The line on `fd`; none when the descriptor is not open, ends without one, or
/// says nothing in `wait`.
pub(crate) fn read(fd: i64, wait: Duration) -> Result<Option<Envelope>, String> {
    let Ok(fd) = u32::try_from(fd) else {
        return Ok(None);
    };
    // A thread, which stays behind when nothing comes: opening or reading may
    // block for good.
    let (send, receive) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = send.send(first_line(fd));
    });
    let Ok(line) = receive.recv_timeout(wait) else {
        return Ok(None);
    };
    let Some(line) = line? else {
        return Ok(None);
    };
    // Not the reader's error, which may quote a secret.
    talia_json::from_str(&line)
        .map(Some)
        .map_err(|_| format!("Failed to decode bootstrap envelope from file descriptor {fd}."))
}

fn first_line(fd: u32) -> Result<Option<String>, String> {
    // Opened again by name: taking over the number itself needs `unsafe`.
    let source: Box<dyn Read> = match File::open(format!("/dev/fd/{fd}")) {
        Ok(file) => Box::new(file),
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        // Some cannot be opened again, such as a socket, and under WSL the
        // standard input.
        Err(_) if fd == 0 => Box::new(std::io::stdin()),
        Err(error) => {
            return Err(format!(
                "Failed to open bootstrap input stream for file descriptor {fd}: {error}"
            ));
        }
    };
    let mut line = String::new();
    let read = BufReader::new(source.take(LONGEST))
        .read_line(&mut line)
        .map_err(|error| {
            format!("Failed to read bootstrap envelope from file descriptor {fd}: {error}")
        })?;
    if read == 0 {
        return Ok(None);
    }
    Ok(Some(line.trim_end_matches(['\r', '\n']).to_owned()))
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;
    use std::os::fd::AsRawFd as _;

    use super::*;

    const LINE: &str = r#"{"mode":"desktop","noBrowser":true,"port":3999,"host":"127.0.0.1","desktopBootstrapToken":"a-token","tailscaleServeEnabled":false,"tailscaleServePort":443,"desktopBrowserFd":7}"#;

    /// What `read` makes of a pipe that had `written` in it and was closed.
    fn piped(written: &str) -> Result<Option<Envelope>, String> {
        let (from, mut to) = std::io::pipe().unwrap();
        to.write_all(written.as_bytes()).unwrap();
        drop(to);
        read(from.as_raw_fd().into(), Duration::from_secs(60))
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
        assert!(piped("").unwrap().is_none());
        assert!(read(-1, WAIT).unwrap().is_none());
        assert!(read(987_654, WAIT).unwrap().is_none());
        // Nobody writes, and nobody is waited for.
        let (from, to) = std::io::pipe().unwrap();
        assert!(
            read(from.as_raw_fd().into(), Duration::ZERO)
                .unwrap()
                .is_none()
        );
        drop(to);
    }
}

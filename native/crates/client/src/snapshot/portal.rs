//! Linux (Wayland): the desktop's screenshot portal (`org.freedesktop.portal.Screenshot`). Where
//! the portal can take the front window it does; elsewhere it shows its own chooser, as the web
//! app falls back to the system's picker.

use std::collections::HashMap;
use std::io::Read as _;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use rune_dbus::{Connection, MatchRule, ObjectPath, Value, VarDict};

use super::{Ask, Desktop, Failure, Taken, png_size};

const PORTAL: &str = "org.freedesktop.portal.Desktop";
const PATH: &str = "/org/freedesktop/portal/desktop";
const SCREENSHOT: &str = "org.freedesktop.portal.Screenshot";
const REQUEST: &str = "org.freedesktop.portal.Request";
const CALL: Duration = Duration::from_secs(10);
/// How long the person has with the desktop's own dialog.
const ANSWER: Duration = Duration::from_secs(120);
const WINDOW: u32 = 8;
const LARGEST: u64 = 40 * 1024 * 1024;

#[derive(Debug)]
pub struct Portal {
    bus: String,
    answer: Duration,
}

fn failed(error: impl std::fmt::Display) -> Failure {
    Failure::Failed(error.to_string())
}

impl Portal {
    #[must_use]
    pub fn at(bus: String) -> Self {
        Self {
            bus,
            answer: ANSWER,
        }
    }

    /// Takes the front window without asking, when this portal knows how.
    fn takes_windows(connection: &Connection) -> bool {
        let property = |name: &str| {
            connection
                .get_property::<u32>(PORTAL, PATH, SCREENSHOT, name, CALL)
                .unwrap_or(0)
        };
        property("version") >= 3 && property("AvailableTargets") & WINDOW != 0
    }
}

impl Desktop for Portal {
    fn take(&self, ask: &Ask) -> Result<Taken, Failure> {
        static ASKED: AtomicU64 = AtomicU64::new(0);
        let connection = Connection::connect_address(&self.bus, CALL).map_err(failed)?;
        // Asked from inside the app, the front window is this one: the person chooses another.
        let direct = ask.not_process.is_none() && Self::takes_windows(&connection);
        let token = format!(
            "talia{}_{}",
            std::process::id(),
            ASKED.fetch_add(1, Ordering::Relaxed)
        );
        // Listened for before the call: the answer may be here before the call's own reply.
        let signals = connection
            .subscribe(
                MatchRule::signal().interface(REQUEST).member("Response"),
                CALL,
            )
            .map_err(failed)?;
        let mut options = HashMap::from([
            ("handle_token", Value::from(token)),
            ("interactive", Value::from(!direct)),
            ("modal", Value::from(false)),
        ]);
        if direct {
            options.insert("target", Value::from(WINDOW));
        }
        let handle: ObjectPath = connection
            .call(
                Some(PORTAL),
                PATH,
                Some(SCREENSHOT),
                "Screenshot",
                &("", options),
                CALL,
            )
            .map_err(failed)?;
        let deadline = Instant::now() + self.answer;
        let results = loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let signal = match connection.wait_signal(signals, Some(left), None) {
                Ok(signal) => signal,
                Err(error) => {
                    // The dialog is not left standing.
                    connection
                        .call::<_, ()>(
                            Some(PORTAL),
                            handle.as_str(),
                            Some(REQUEST),
                            "Close",
                            &(),
                            CALL,
                        )
                        .ok();
                    return Err(failed(error));
                }
            };
            if signal.header.path.as_ref() != Some(&handle) {
                continue;
            }
            let (status, results): (u32, VarDict) = signal.decode_body().map_err(failed)?;
            match status {
                0 => break results,
                1 => return Err(Failure::Cancelled),
                _ => return Err(Failure::Refused),
            }
        };
        let uri = results
            .get("uri")
            .and_then(|uri| String::try_from(uri.clone()).ok())
            .ok_or_else(|| failed("no file in the portal's answer"))?;
        Ok(Taken {
            png: read(&uri)?,
            app_name: String::new(),
            window_title: "Active window".to_owned(),
            app_identifier: None,
        })
    }
}

/// The file of a `file:` URI, percent decoding undone.
fn path(uri: &str) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStringExt as _;
    let rest = uri.strip_prefix("file://")?;
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    if !rest.starts_with('/') {
        return None;
    }
    let mut bytes = Vec::with_capacity(rest.len());
    let mut given = rest.bytes();
    while let Some(byte) = given.next() {
        if byte != b'%' {
            bytes.push(byte);
            continue;
        }
        let digits = [given.next()?, given.next()?];
        let digits = std::str::from_utf8(&digits).ok()?;
        bytes.push(u8::from_str_radix(digits, 16).ok()?);
    }
    Some(std::ffi::OsString::from_vec(bytes).into())
}

/// Reads the picture the portal wrote, through one bounded read. The file is the portal's, and
/// is never removed (`readPortalPng`).
fn read(uri: &str) -> Result<Vec<u8>, Failure> {
    let path = path(uri).ok_or_else(|| failed("not a file the portal may name"))?;
    let file = std::fs::File::open(&path).map_err(failed)?;
    if !file.metadata().map_err(failed)?.is_file() {
        return Err(failed("not a file"));
    }
    let mut png = Vec::new();
    file.take(LARGEST + 1)
        .read_to_end(&mut png)
        .map_err(failed)?;
    if png.len() as u64 > LARGEST || png_size(&png).is_none() {
        return Err(failed("not a picture"));
    }
    Ok(png)
}

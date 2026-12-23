//! Niri (`NiriSnapShot.ts`, `NiriCaptureShortcut.ts`): the picture is asked for on the
//! compositor's own socket, and the binding in its config calls the app on the session bus.
//!
//! What the compositor says of a window (its title, its app) goes into the message and nowhere
//! else: no log.

use std::io::{ErrorKind, Read as _, Write as _};
use std::os::unix::fs::DirBuilderExt as _;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rune_dbus::{
    CallContext, Connection, Decoder, EncodedBody, Interface, MethodError, PollSource, TryRecv,
    fdo, poll_until, wake_channel,
};
use serde_json::{Value, json};

use super::{CAPTURE_INTERFACE, CAPTURE_NAME, CAPTURE_PATH, Env, picture, setup, shortcut};
use crate::snapshot::{Ask, Failure, Taken};

/// The most that is kept of what the compositor sends.
const MOST: usize = 4 * 1024 * 1024;
const LIMIT: Duration = Duration::from_secs(5);
const UNTITLED: &str = "Active window";

/// One connection to the compositor: a request, or its stream of events.
struct Socket {
    stream: UnixStream,
    pending: Vec<u8>,
}

impl Socket {
    fn connect(path: &Path) -> Result<Self, String> {
        let stream = UnixStream::connect(path).map_err(|error| format!("Niri: {error}"))?;
        stream
            .set_write_timeout(Some(LIMIT))
            .map_err(|error| format!("Niri: {error}"))?;
        Ok(Self {
            stream,
            pending: Vec::new(),
        })
    }

    fn send(&mut self, request: &Value) -> Result<(), String> {
        let line = format!("{request}\n");
        self.stream
            .write_all(line.as_bytes())
            .map_err(|error| format!("Niri: {error}"))
    }

    fn line(&mut self, until: Instant) -> Result<Value, String> {
        loop {
            if let Some(end) = self.pending.iter().position(|&b| b == b'\n') {
                let line: Vec<u8> = self.pending.drain(..=end).collect();
                return serde_json::from_slice(&line[..end])
                    .map_err(|_| "Niri returned an invalid message.".to_owned());
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err("Niri snapshot timed out.".to_owned());
            }
            self.stream
                .set_read_timeout(Some(left))
                .map_err(|error| format!("Niri: {error}"))?;
            let mut chunk = [0; 8192];
            match self.stream.read(&mut chunk) {
                Ok(0) => return Err("Niri disconnected.".to_owned()),
                Ok(read) => self.pending.extend_from_slice(&chunk[..read]),
                Err(error)
                    if matches!(
                        error.kind(),
                        ErrorKind::Interrupted | ErrorKind::WouldBlock | ErrorKind::TimedOut
                    ) => {}
                Err(error) => return Err(format!("Niri: {error}")),
            }
            if self.pending.len() > MOST {
                return Err("Niri returned an oversized message.".to_owned());
            }
        }
    }

    /// The first message `select` takes, within the time a request has.
    fn wait<T>(&mut self, mut select: impl FnMut(&Value) -> Option<T>) -> Result<T, String> {
        let until = Instant::now() + LIMIT;
        loop {
            let line = self.line(until)?;
            if let Some(found) = select(&line) {
                return Ok(found);
            }
        }
    }
}

/// One request and its answer.
fn request(path: &Path, message: &Value) -> Result<Value, String> {
    let mut socket = Socket::connect(path)?;
    socket.send(message)?;
    let mut reply = socket.wait(|value| Some(value.clone()))?;
    if let Some(error) = reply.get("Err") {
        return Err(format!("Niri: {}", error.as_str().unwrap_or("refused")));
    }
    match reply.get_mut("Ok") {
        Some(ok) => Ok(ok.take()),
        None => Err("Niri returned an invalid message.".to_owned()),
    }
}

fn newer_than_25_11(version: &str) -> bool {
    let version = version.strip_prefix("niri ").unwrap_or(version);
    let mut parts = version.split('.');
    let number = |part: Option<&str>| {
        let part = part?;
        let digits = part.len() - part.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        part[..digits].parse::<u32>().ok()
    };
    let major = number(parts.next());
    let minor = number(parts.next());
    major.zip(minor).is_some_and(|version| version >= (25, 11))
}

/// Whether this Niri can take the picture (`checkNiriCaptureSupport`).
///
/// # Errors
/// The words for the page.
pub fn check(env: &Env) -> Result<(), String> {
    let path = env.niri().ok_or("This is not a Niri session.")?;
    let reply = request(path, &json!("Version"))?;
    // 25.11 brought both a path of the caller's choosing and the event that says it is written.
    if reply["Version"].as_str().is_some_and(newer_than_25_11) {
        Ok(())
    } else {
        Err("SnapShots require Niri 25.11 or newer.".to_owned())
    }
}

/// A folder of this user's alone, gone when the capture ends.
struct Private(PathBuf);

impl Private {
    fn new(within: &Path, id: &str) -> Result<Self, Failure> {
        let path = within.join(format!("talia-niri-{id}"));
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&path)
            .map_err(|error| Failure::Failed(error.to_string()))?;
        Ok(Self(path))
    }
}

impl Drop for Private {
    fn drop(&mut self) {
        // The compositor wrote only the one file we named.
        std::fs::remove_file(self.0.join("capture.png")).ok();
        std::fs::remove_dir(&self.0).ok();
    }
}

fn same(before: &Value, after: &Value) -> bool {
    ["pid", "title", "app_id"]
        .iter()
        .all(|key| before[*key] == after[*key])
        && before["layout"]["window_size"] == after["layout"]["window_size"]
}

/// Brings this app's window in front, when it has exactly one: nothing tells which of several.
fn focus(path: &Path, windows: &[Value], process: u32) {
    let mut own = windows
        .iter()
        .filter(|window| window["pid"].as_u64() == Some(u64::from(process)));
    if let (Some(window), None) = (own.next(), own.next())
        && let Some(id) = window["id"].as_u64()
        && let Err(error) = request(path, &json!({ "Action": { "FocusWindow": { "id": id } } }))
    {
        eprintln!("talia: {error}");
    }
}

/// Takes the focused window (`captureNiriWindow`).
///
/// # Errors
/// When nothing was taken.
pub fn take(env: &Env, ask: &Ask) -> Result<Taken, Failure> {
    let socket = env.niri().ok_or(Failure::NoWindow)?;
    let folder = Private::new(&ask.folder, &ask.id)?;
    let file = folder.0.join("capture.png");
    let path = file
        .to_str()
        .ok_or_else(|| Failure::Failed("a path that is not text".to_owned()))?;
    let mut events = Socket::connect(socket).map_err(Failure::Failed)?;
    events
        .send(&json!("EventStream"))
        .map_err(Failure::Failed)?;
    // The first state of the windows proves the subscription; the reply alone does not.
    events
        .wait(|value| value.get("WindowsChanged").map(|_| ()))
        .map_err(Failure::Failed)?;
    let focused = request(socket, &json!("FocusedWindow")).map_err(Failure::Failed)?;
    let window = &focused["FocusedWindow"];
    let id = window["id"].as_u64().ok_or(Failure::NoWindow)?;
    let shot = json!({ "Action": { "ScreenshotWindow": {
        "id": id, "write_to_disk": true, "show_pointer": false, "path": path,
    } } });
    request(socket, &shot).map_err(Failure::Failed)?;
    events
        .wait(|value| (value["ScreenshotCaptured"]["path"].as_str() == Some(path)).then_some(()))
        .map_err(Failure::Failed)?;
    let png = picture::read(&file)?;
    let windows = request(socket, &json!("Windows")).map_err(Failure::Failed)?;
    let windows = windows["Windows"].as_array().cloned().unwrap_or_default();
    // A changed or closed window still gives the picture, but never the text of its successor.
    let unchanged = windows
        .iter()
        .find(|after| after["id"].as_u64() == Some(id))
        .is_some_and(|after| same(window, after));
    if let Some(process) = ask.not_process {
        focus(socket, &windows, process);
    }
    let text = |key: &str| {
        let value = window[key].as_str().filter(|_| unchanged);
        value.map(str::trim).filter(|value| !value.is_empty())
    };
    let title = text("title").unwrap_or(UNTITLED);
    let app = text("app_id");
    Ok(Taken {
        png,
        app_name: app.map_or_else(
            || if unchanged { "Application" } else { UNTITLED }.to_owned(),
            str::to_owned,
        ),
        window_title: title.to_owned(),
        app_identifier: app.map(str::to_owned),
    })
}

/// What the binding calls.
struct Capture {
    events: shortcut::Events,
}

impl Interface for Capture {
    fn name(&self) -> &'static str {
        CAPTURE_INTERFACE
    }

    fn expected_method_signature(&self, member: &str) -> Option<&'static str> {
        (member == "Capture").then_some("")
    }

    fn call(
        &self,
        _ctx: &CallContext<'_>,
        member: &str,
        _args: &mut Decoder<'_>,
    ) -> Result<EncodedBody, MethodError> {
        if member != "Capture" {
            return Err(MethodError {
                name: fdo::ERR_UNKNOWN_METHOD.into(),
                message: "Only Capture is served.".to_owned(),
            });
        }
        (self.events)(shortcut::Event::Pressed);
        Ok(EncodedBody::empty())
    }

    fn introspect_methods(&self, out: &mut String) {
        out.push_str("    <method name=\"Capture\"/>\n");
    }
}

/// Takes the name the binding calls; another talia that has it keeps it.
fn own(env: &Env, events: shortcut::Events) -> Result<Connection, String> {
    let address = env.bus.as_deref().ok_or("no session bus")?;
    let bus = Connection::connect_address(address, LIMIT).map_err(|error| error.to_string())?;
    // Served before the name is taken: nothing can call in between.
    bus.serve_at(CAPTURE_PATH, Capture { events });
    let reply = bus
        .request_name(CAPTURE_NAME, fdo::REQUEST_NAME_DO_NOT_QUEUE, LIMIT)
        .map_err(|error| error.to_string())?;
    if reply == fdo::REQUEST_NAME_REPLY_PRIMARY_OWNER {
        Ok(bus)
    } else {
        Err("another instance owns the capture name".to_owned())
    }
}

fn said(registered: bool, message: &str) -> shortcut::Event {
    shortcut::Event::State(setup::Shortcut {
        action_registered: Some(registered),
        message: Some(message.to_owned()),
        ..setup::Shortcut::default()
    })
}

/// Serves the binding's call until the listener is dropped (`startNiriCaptureShortcut`).
pub(super) fn listen(env: &Env, events: shortcut::Events) -> shortcut::Listener {
    let env = env.clone();
    let Ok((stop, stopped)) = wake_channel::<()>() else {
        return shortcut::Listener::default();
    };
    let thread = std::thread::Builder::new().name("talia-niri-capture".to_owned());
    let spawned = thread.spawn(move || {
        let bus = match own(&env, events.clone()) {
            Ok(bus) => bus,
            Err(why) => {
                eprintln!("talia: the Niri capture endpoint: {why}");
                events(said(
                    false,
                    "Could not start the Niri capture endpoint. Another talia instance may be using it.",
                ));
                return;
            }
        };
        events(said(true, "Set up the shortcut to add it to your Niri config."));
        loop {
            let mut sources = [PollSource::read(bus.as_fd()), PollSource::read(stopped.as_fd())];
            if poll_until(&mut sources, None).is_err() {
                break;
            }
            if sources[1].is_readable() {
                stopped.clear_wakeup();
                if !matches!(stopped.try_recv(), TryRecv::Empty) {
                    bus.close();
                    return;
                }
            }
            if sources[0].is_readable() && bus.pump_incoming().is_err() {
                break;
            }
        }
        events(said(false, "The Niri capture endpoint disconnected. Restart talia."));
    });
    match spawned {
        Ok(_) => shortcut::Listener::new(move || {
            stop.send(()).ok();
        }),
        Err(_) => shortcut::Listener::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn niri_25_11_is_the_first_that_will_do() {
        for fine in ["25.11", "niri 25.11 (abc)", "26.1", "25.12-1"] {
            assert!(newer_than_25_11(fine), "{fine}");
        }
        for old in ["25.08", "niri 24.12", "25", "", "next"] {
            assert!(!newer_than_25_11(old), "{old}");
        }
    }
}

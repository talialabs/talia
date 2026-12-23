//! Only one app runs: a second start hands what it was given to the first and ends.
//!
//! Both sides of it lie in the app's own folder, which only its owner can look into
//! ([`Store::make_folder`] fails for a folder of somebody else). Who holds the lock of
//! `running.lock` is the app that runs; it takes requests from `running.sock`. The system lets the
//! lock go however that process ends, so a socket left behind is replaced only when nobody holds it.
//! Neither a web page nor another user of this machine reaches the socket.
//!
//! One line of JSON each way:
//! `{"version":1,"target":…|null,"activation":…|null}` and `{"version":1,"ok":true}` or
//! `{"version":1,"ok":false,"message":…}`.

use std::fs::{File, OpenOptions, TryLockError};
use std::io::{self, Read as _, Write as _};
use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::{LONGEST, Request};
use crate::Store;

/// No line is longer (`MAX_REQUEST_BYTES`).
const MOST: usize = 64 * 1024;
/// How long the running app waits for a request.
const REQUEST: Duration = Duration::from_secs(5);
/// How long a second start waits for the answer.
const ANSWER: Duration = Duration::from_secs(15);
/// How long it waits for a socket of an app that is just starting.
const STARTING: Duration = Duration::from_secs(3);

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Wire {
    version: u8,
    target: Option<String>,
    activation: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct Reply {
    version: u8,
    ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    message: Option<String>,
}

/// This process is the app that runs.
pub struct Primary {
    listener: UnixListener,
    _lock: File,
}

pub enum Claim {
    Run(Primary),
    /// Another runs: what became of handing it the request.
    Handed(Result<(), String>),
}

/// Becomes the app that runs, or hands `request` to the one that does.
///
/// # Errors
/// When there is no socket to be had here; the app then runs without one.
pub fn claim(store: &Store, request: &Request) -> io::Result<Claim> {
    store.make_folder()?;
    let lock = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(store.folder().join("running.lock"))?;
    let path = store.folder().join("running.sock");
    match lock.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => return Ok(Claim::Handed(hand_over(&path, request))),
        Err(TryLockError::Error(error)) => return Err(error),
    }
    // The lock's file was removed under a running app: whoever answers keeps the socket.
    if let Ok(stream) = UnixStream::connect(&path) {
        return Ok(Claim::Handed(send(stream, request)));
    }
    match std::fs::remove_file(&path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    let listener = UnixListener::bind(&path)?;
    std::fs::set_permissions(&path, PermissionsExt::from_mode(0o600))?;
    Ok(Claim::Run(Primary {
        listener,
        _lock: lock,
    }))
}

fn hand_over(path: &Path, request: &Request) -> Result<(), String> {
    let until = Instant::now() + STARTING;
    loop {
        match UnixStream::connect(path) {
            Ok(stream) => return send(stream, request),
            Err(_) if Instant::now() < until => std::thread::sleep(Duration::from_millis(50)),
            Err(error) => {
                return Err(format!(
                    "The app runs already and cannot be reached: {error}"
                ));
            }
        }
    }
}

fn send(mut stream: UnixStream, request: &Request) -> Result<(), String> {
    let silent = |error: io::Error| format!("The app runs already and did not answer: {error}");
    let wire = Wire {
        version: 1,
        target: request.target.clone(),
        activation: request.activation.clone(),
    };
    stream.set_write_timeout(Some(ANSWER)).map_err(silent)?;
    write_line(&mut stream, &wire).map_err(silent)?;
    let line = read_line(&mut stream, ANSWER).map_err(silent)?;
    match serde_json::from_slice::<Reply>(&line) {
        Ok(Reply { ok: true, .. }) => Ok(()),
        Ok(reply) => Err(reply.message.unwrap_or_default()),
        Err(_) => Err("The app runs already and its answer makes no sense.".to_owned()),
    }
}

fn write_line(stream: &mut UnixStream, value: &impl Serialize) -> io::Result<()> {
    let mut line = serde_json::to_vec(value)?;
    line.push(b'\n');
    stream.write_all(&line)
}

/// The first line, if it is whole within `patience` and not too long.
fn read_line(stream: &mut UnixStream, patience: Duration) -> io::Result<Vec<u8>> {
    let until = Instant::now() + patience;
    let mut line = Vec::new();
    let mut buffer = [0; 4096];
    loop {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        stream.set_read_timeout(Some(left))?;
        let read = stream.read(&mut buffer)?;
        if read == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        let end = buffer[..read].iter().position(|byte| *byte == b'\n');
        line.extend_from_slice(&buffer[..end.unwrap_or(read)]);
        if line.len() > MOST {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "too large"));
        }
        if end.is_some() {
            return Ok(line);
        }
    }
}

fn request_of(line: &[u8]) -> Option<Request> {
    let wire: Wire = serde_json::from_slice(line).ok()?;
    let fits =
        |text: &Option<String>, most: usize| text.as_ref().is_none_or(|text| text.len() <= most);
    let known = wire.version == 1 && fits(&wire.target, LONGEST) && fits(&wire.activation, 512);
    known.then_some(Request {
        target: wire.target,
        activation: wire.activation,
    })
}

impl Primary {
    /// Takes requests until the process ends. Blocks: for a thread of its own.
    pub fn serve(self, mut take: impl FnMut(Request)) {
        for stream in self.listener.incoming() {
            match stream {
                // A caller that goes away is nobody's concern.
                Ok(stream) => drop(answer(stream, &mut take)),
                Err(_) => std::thread::sleep(Duration::from_secs(1)),
            }
        }
    }
}

fn answer(mut stream: UnixStream, take: &mut impl FnMut(Request)) -> io::Result<()> {
    stream.set_write_timeout(Some(REQUEST))?;
    let request = read_line(&mut stream, REQUEST)
        .ok()
        .and_then(|line| request_of(&line));
    let reply = Reply {
        version: 1,
        ok: request.is_some(),
        message: request
            .is_none()
            .then(|| "The request is invalid.".to_owned()),
    };
    if let Some(request) = request {
        take(request);
    }
    write_line(&mut stream, &reply)
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use super::*;

    fn asking(target: &str) -> Request {
        Request {
            target: Some(target.to_owned()),
            activation: None,
        }
    }

    fn said(path: &Path, bytes: &[u8]) -> String {
        let mut stream = UnixStream::connect(path).expect("a socket");
        // The answer to what is too long comes before all of it is read.
        let _ = stream.write_all(bytes);
        let mut answer = String::new();
        let _ = stream.read_to_string(&mut answer);
        answer
    }

    #[test]
    fn a_second_start_hands_over_and_a_socket_left_behind_is_replaced() {
        let folder = tempfile::tempdir().expect("a folder");
        let store = Store::new(folder.path().join("app"));
        store.make_folder().expect("the folder");
        let socket = store.folder().join("running.sock");
        // Left behind by an app that was killed.
        drop(UnixListener::bind(&socket).expect("a socket"));

        let Ok(Claim::Run(primary)) = claim(&store, &Request::default()) else {
            panic!("the first start runs");
        };
        let mode = |path: &Path| path.metadata().expect("there").permissions().mode() & 0o777;
        assert_eq!(mode(store.folder()), 0o700);
        assert_eq!(mode(&socket), 0o600);
        let (sender, taken) = mpsc::channel();
        std::thread::spawn(move || primary.serve(move |request| drop(sender.send(request))));

        let second = claim(&store, &asking("/srv/tower")).expect("a claim");
        assert!(matches!(second, Claim::Handed(Ok(()))));
        assert_eq!(taken.recv().expect("a request"), asking("/srv/tower"));

        // With the lock's file gone, whoever answers is still the app that runs.
        std::fs::remove_file(store.folder().join("running.lock")).expect("removed");
        let third = claim(&store, &Request::default()).expect("a claim");
        assert!(matches!(third, Claim::Handed(Ok(()))));
        assert_eq!(taken.recv().expect("a request"), Request::default());

        for bad in [
            "open /srv\n".to_owned(),
            r#"{"version":2,"target":null,"activation":null}"#.to_owned() + "\n",
            r#"{"version":1,"target":null,"activation":null,"run":"sh"}"#.to_owned() + "\n",
            format!("{}\n", "a".repeat(MOST + 1)),
        ] {
            let answer = said(&socket, bad.as_bytes());
            assert!(!answer.contains("\"ok\":true"), "{answer}");
        }
        assert!(taken.try_recv().is_err());
    }
}

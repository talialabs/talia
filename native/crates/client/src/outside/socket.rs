//! Only one app runs: a second start hands what it was given to the first and ends.
//!
//! Both sides of it lie in the app's own folder, which only its owner can look into
//! ([`Store::make_folder`] fails for a folder of somebody else). Where that folder's path is longer
//! than a socket's may be, the socket alone lies in `/tmp/talia-run-<user>`, a folder that both
//! starts find to be this user's own before they use it. Who holds the lock of
//! `running.lock` is the app that runs; it takes requests from `running.sock`. The system lets the
//! lock go however that process ends, so a socket left behind is replaced only when nobody holds it.
//! Neither a web page nor another user of this machine reaches the socket.
//!
//! One line of JSON each way:
//! `{"version":1,"targets":[…],"link":…|null,"activation":…|null}` and `{"version":1,"ok":true}` or
//! `{"version":1,"ok":false,"message":…}`. `ok` means the window's thread took it, not that it was
//! queued. With `"leaving":true` the app is quitting, and the caller starts one of its own.

use std::fs::{File, OpenOptions, TryLockError};
use std::io::{self, Read as _, Write as _};
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt};
use std::os::unix::net::{SocketAddr, UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::{LONGEST_LINK, MOST_TARGETS, Request, control};
use crate::Store;

/// No line is longer: room for the longest link and what stands around it.
const MOST: usize = 192 * 1024;
/// How long the running app waits for a request.
const REQUEST: Duration = Duration::from_secs(5);
/// How long the window's thread has to take what was asked.
const TAKE: Duration = Duration::from_secs(10);
/// How long a second start waits for the answer: longer than both of the above.
const ANSWER: Duration = Duration::from_secs(20);
/// How long it waits for an app that is just starting, or for one that is quitting to be gone.
const LEAVING: Duration = Duration::from_secs(10);
/// How often either looks again.
const AGAIN: Duration = Duration::from_millis(50);

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Wire {
    version: u8,
    targets: Vec<String>,
    link: Option<String>,
    activation: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct Reply {
    version: u8,
    ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    message: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    leaving: bool,
}

impl Reply {
    fn of(done: Result<(), String>) -> Self {
        Self {
            version: 1,
            ok: done.is_ok(),
            message: done.err(),
            leaving: false,
        }
    }

    fn leaving() -> Self {
        Self {
            leaving: true,
            ..Self::of(Err("The app is closing.".to_owned()))
        }
    }
}

/// This process is the app that runs.
#[derive(Debug)]
pub struct Primary {
    /// Without a socket a second start finds the app running and cannot reach it.
    listener: io::Result<UnixListener>,
    _lock: File,
    take_within: Duration,
    quitting: Arc<AtomicBool>,
}

pub enum Claim {
    Run(Primary),
    /// Another runs: what became of handing it the request.
    Handed(Result<(), String>),
}

/// One request on its way to the window's thread.
pub struct Delivery {
    /// Set by whoever comes first: the window's thread, or the end of waiting for it.
    claimed: Arc<AtomicBool>,
    answer: Sender<Result<(), String>>,
}

impl Delivery {
    /// Does what was asked and answers with how it went, unless the caller was told already that
    /// nothing will happen.
    pub fn open(self, open: impl FnOnce() -> Result<(), String>) {
        if !self.claimed.swap(true, Ordering::SeqCst) {
            // A caller that went away is nobody's concern.
            drop(self.answer.send(open()));
        }
    }
}

/// What became of one hand-over.
enum Sent {
    Done(Result<(), String>),
    /// The app that was asked is going away without doing it.
    Leaving,
}

/// The socket of the app whose folder is `folder`, for `user`.
fn address(folder: &Path, user: u32) -> io::Result<PathBuf> {
    let own = folder.join("running.sock");
    if SocketAddr::from_pathname(&own).is_ok() {
        return Ok(own);
    }
    // Not the environment's temporary folder: two starts may be given different ones.
    let short = Path::new("/tmp").join(format!("talia-run-{user}"));
    control::prepare(&short, user)?;
    // The name the folder gives, however its path is written: two homes never meet.
    let real = std::fs::canonicalize(folder)?;
    let digest = ring::digest::digest(&ring::digest::SHA256, real.as_os_str().as_bytes());
    let name: String = digest.as_ref()[..12]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    Ok(short.join(format!("{name}.sock")))
}

/// Whether an app runs that keeps its things in `store`. Nothing is made or sent.
#[must_use]
pub fn is_running(store: &Store) -> bool {
    let lock = File::open(store.folder().join("running.lock"));
    // Shared: two that look at once are no app to each other.
    lock.is_ok_and(|lock| matches!(lock.try_lock_shared(), Err(TryLockError::WouldBlock)))
}

/// Becomes the app that runs, or hands `request` to the one that does.
///
/// # Errors
/// When there is no lock to be had here; the app then runs without one.
pub fn claim(store: &Store, request: &Request) -> io::Result<Claim> {
    store.make_folder()?;
    let lock = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(store.folder().join("running.lock"))?;
    let path = address(store.folder(), rustix::process::geteuid().as_raw());
    let until = Instant::now() + LEAVING;
    loop {
        match lock.try_lock() {
            Ok(()) => break,
            Err(TryLockError::WouldBlock) => {}
            Err(TryLockError::Error(error)) => return Err(error),
        }
        let unreachable =
            |why: &io::Error| format!("The app runs already and cannot be reached: {why}");
        let connected = match &path {
            Ok(path) => UnixStream::connect(path),
            // Waiting does not change whose the folder of the socket is.
            Err(error) => return Ok(Claim::Handed(Err(unreachable(error)))),
        };
        let why = match connected {
            Ok(stream) => match send(stream, request) {
                Sent::Done(done) => return Ok(Claim::Handed(done)),
                Sent::Leaving => "The app runs already and is closing.".to_owned(),
            },
            Err(error) => unreachable(&error),
        };
        if Instant::now() >= until {
            return Ok(Claim::Handed(Err(why)));
        }
        std::thread::sleep(AGAIN);
    }
    // The lock's file was removed under a running app: whoever answers keeps the socket.
    if let Ok(path) = &path
        && let Ok(stream) = UnixStream::connect(path)
        && let Sent::Done(done) = send(stream, request)
    {
        return Ok(Claim::Handed(done));
    }
    Ok(Claim::Run(Primary {
        listener: path.and_then(|path| listen(&path)),
        _lock: lock,
        take_within: TAKE,
        quitting: Arc::default(),
    }))
}

/// The socket, in place of one that was left behind.
fn listen(path: &Path) -> io::Result<UnixListener> {
    match std::fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    let listener = UnixListener::bind(path)?;
    std::fs::set_permissions(path, PermissionsExt::from_mode(0o600))?;
    Ok(listener)
}

fn send(mut stream: UnixStream, request: &Request) -> Sent {
    let gone = |error: &io::Error| {
        use io::ErrorKind::{BrokenPipe, ConnectionReset, InvalidInput, UnexpectedEof};
        // A Mac refuses to set a time limit on a socket whose other end is gone,
        // which reads as invalid input.
        let kind = error.kind();
        matches!(
            kind,
            BrokenPipe | ConnectionReset | UnexpectedEof | InvalidInput
        )
    };
    let wire = Wire {
        version: 1,
        targets: request.targets.clone(),
        link: request.link.clone(),
        activation: request.activation.clone(),
    };
    let line = stream
        .set_write_timeout(Some(ANSWER))
        .and_then(|()| write_line(&mut stream, &wire))
        .and_then(|()| read_line(&mut stream, ANSWER));
    let line = match line {
        Ok(line) => line,
        Err(error) if gone(&error) => return Sent::Leaving,
        Err(error) => {
            let why = format!("The app runs already and did not answer: {error}");
            return Sent::Done(Err(why));
        }
    };
    match serde_json::from_slice::<Reply>(&line) {
        Ok(Reply { leaving: true, .. }) => Sent::Leaving,
        Ok(Reply { ok: true, .. }) => Sent::Done(Ok(())),
        Ok(reply) => Sent::Done(Err(reply.message.unwrap_or_default())),
        Err(_) => {
            let why = "The app runs already and its answer makes no sense.";
            Sent::Done(Err(why.to_owned()))
        }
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
        let read = match stream.read(&mut buffer) {
            // A process that the app had started has ended: with a time limit the system does not
            // read on by itself.
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            read => read?,
        };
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
    let length = |text: &Option<String>| text.as_ref().map_or(0, String::len);
    let targets: usize = wire.targets.iter().map(String::len).sum();
    let known = wire.version == 1
        && wire.targets.len() <= MOST_TARGETS
        && targets <= LONGEST_LINK
        && length(&wire.link) <= LONGEST_LINK
        && length(&wire.activation) <= 512;
    known.then_some(Request {
        targets: wire.targets,
        link: wire.link,
        activation: wire.activation,
    })
}

impl Primary {
    /// To be set when the app begins to quit: who asks after that starts an app of its own.
    #[must_use]
    pub fn quitting(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.quitting)
    }

    /// Why a second start cannot reach this app, if it cannot.
    #[must_use]
    pub fn trouble(&self) -> Option<&io::Error> {
        self.listener.as_ref().err()
    }

    /// Takes requests until the process ends, and holds the lock as long. Blocks: for a thread of
    /// its own. `take` passes a request on to the window's thread, which opens it through the
    /// [`Delivery`].
    pub fn serve(self, mut take: impl FnMut(Request, Delivery)) {
        let Ok(listener) = &self.listener else {
            loop {
                std::thread::park();
            }
        };
        for stream in listener.incoming() {
            match stream {
                // A caller that goes away is nobody's concern.
                Ok(stream) => drop(self.answer(stream, &mut take)),
                Err(_) => std::thread::sleep(Duration::from_secs(1)),
            }
        }
    }

    fn answer(
        &self,
        mut stream: UnixStream,
        take: &mut impl FnMut(Request, Delivery),
    ) -> io::Result<()> {
        stream.set_write_timeout(Some(REQUEST))?;
        let request = read_line(&mut stream, REQUEST)
            .ok()
            .and_then(|line| request_of(&line));
        let Some(request) = request else {
            let refused = Reply::of(Err("The request is invalid.".to_owned()));
            return write_line(&mut stream, &refused);
        };
        if self.quitting.load(Ordering::SeqCst) {
            return write_line(&mut stream, &Reply::leaving());
        }
        let claimed = Arc::<AtomicBool>::default();
        let (answer, answered) = mpsc::channel();
        take(
            request,
            Delivery {
                claimed: Arc::clone(&claimed),
                answer,
            },
        );
        // The next caller does not wait for this one's answer.
        let (within, quitting) = (self.take_within, self.quitting());
        std::thread::spawn(move || {
            let reply = wait(&answered, &claimed, &quitting, within);
            drop(write_line(&mut stream, &reply));
        });
        Ok(())
    }
}

fn wait(
    answered: &Receiver<Result<(), String>>,
    claimed: &AtomicBool,
    quitting: &AtomicBool,
    within: Duration,
) -> Reply {
    let until = Instant::now() + within;
    loop {
        // Given up only if the window's thread has not begun.
        if quitting.load(Ordering::SeqCst) && !claimed.swap(true, Ordering::SeqCst) {
            return Reply::leaving();
        }
        match answered.recv_timeout(AGAIN) {
            Ok(done) => return Reply::of(done),
            // Dropped unopened: there is no window any more.
            Err(RecvTimeoutError::Disconnected) => return Reply::leaving(),
            Err(RecvTimeoutError::Timeout) => {}
        }
        if Instant::now() >= until && !claimed.swap(true, Ordering::SeqCst) {
            let why = "The app runs already and does not respond.";
            return Reply::of(Err(why.to_owned()));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use super::*;
    use crate::outside::interrupted::{PATIENCE, interrupted};

    fn asking(target: &str) -> Request {
        Request {
            targets: vec![target.to_owned()],
            ..Request::default()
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

    fn first(store: &Store) -> Primary {
        match claim(store, &Request::default()) {
            Ok(Claim::Run(primary)) => primary,
            _ => panic!("the first start runs"),
        }
    }

    /// Serves as a window's thread that takes everything at once.
    fn serving(primary: Primary) -> mpsc::Receiver<Request> {
        let (sender, taken) = mpsc::channel();
        std::thread::spawn(move || {
            primary.serve(move |request, delivery| {
                delivery.open(|| sender.send(request).map_err(|error| error.to_string()));
            });
        });
        taken
    }

    #[test]
    fn one_app_runs_also_where_no_socket_can_be() {
        let folder = tempfile::tempdir().expect("a folder");
        let store = Store::new(folder.path().join("app"));
        // A folder stands where the socket would be: none is made there.
        std::fs::create_dir_all(store.folder().join("running.sock")).expect("in its place");
        let running = first(&store);
        assert!(running.trouble().is_some());
        let second = claim(&store, &asking("/srv/tower")).expect("a claim");
        assert!(matches!(second, Claim::Handed(Err(_))));
        drop(running);
    }

    /// A second start is not lost because a process that the app had started ends meanwhile.
    #[test]
    fn a_process_that_ends_cuts_no_start_off() {
        let read = interrupted(b"half a line", b" and the rest\n", |stream| {
            read_line(stream, PATIENCE)
        });
        assert_eq!(read.expect("the line"), b"half a line and the rest");
    }

    #[test]
    fn a_hung_app_does_not_say_ok_and_opens_nothing_later() {
        let folder = tempfile::tempdir().expect("a folder");
        let store = Store::new(folder.path().join("app"));
        let mut primary = first(&store);
        primary.take_within = Duration::from_millis(100);
        // As `AppHandle::update`: queued for a thread that does not look.
        let (sender, queued) = mpsc::channel();
        std::thread::spawn(move || {
            primary.serve(move |_, delivery| drop(sender.send(delivery)));
        });
        let second = claim(&store, &asking("/srv/tower")).expect("a claim");
        assert!(matches!(second, Claim::Handed(Err(why)) if why.contains("does not respond")));
        queued
            .recv()
            .expect("queued")
            .open(|| panic!("the caller was told that nothing happens"));
    }

    #[test]
    fn a_folder_too_deep_for_a_socket_is_reached_through_one_of_this_user_s_in_tmp() {
        let folder = tempfile::tempdir().expect("a folder");
        let deep = folder.path().join("a".repeat(120));
        let store = Store::new(deep.join("app"));
        let primary = first(&store);
        let taken = serving(primary);
        let second = claim(&store, &asking("/srv/tower")).expect("a claim");
        assert!(matches!(second, Claim::Handed(Ok(()))));
        assert_eq!(taken.recv().expect("a request"), asking("/srv/tower"));

        let user = rustix::process::geteuid().as_raw();
        let socket = address(store.folder(), user).expect("an address");
        let short = Path::new("/tmp").join(format!("talia-run-{user}"));
        assert_eq!(socket.parent(), Some(short.as_path()));
        let mode = |path: &Path| path.metadata().expect("there").permissions().mode() & 0o777;
        assert_eq!(mode(&short), 0o700);
        assert_eq!(mode(&socket), 0o600);

        // Another home is another app, with a socket of its own.
        let other = Store::new(deep.join("other"));
        let _primary = first(&other);
        let others = address(other.folder(), user).expect("an address");
        assert_ne!(socket, others);
        for left in [socket, others] {
            std::fs::remove_file(left).expect("removed");
        }
    }

    #[test]
    fn a_refusal_of_the_window_reaches_the_caller() {
        let folder = tempfile::tempdir().expect("a folder");
        let store = Store::new(folder.path().join("app"));
        let primary = first(&store);
        std::thread::spawn(move || {
            primary.serve(|_, delivery| delivery.open(|| Err("Too much.".to_owned())));
        });
        let second = claim(&store, &asking("/srv/tower")).expect("a claim");
        assert!(matches!(second, Claim::Handed(Err(why)) if why == "Too much."));
    }

    #[test]
    fn a_start_beside_an_app_that_quits_becomes_the_app() {
        let folder = tempfile::tempdir().expect("a folder");
        let store = Store::new(folder.path().join("app"));
        let primary = first(&store);
        primary.quitting().store(true, Ordering::SeqCst);
        let socket = store.folder().join("running.sock");
        std::thread::spawn(move || {
            primary.serve(|_, _| panic!("nothing is taken any more"));
        });
        let answer = said(
            &socket,
            b"{\"version\":1,\"targets\":[],\"link\":null,\"activation\":null}\n",
        );
        assert!(answer.contains("\"leaving\":true"), "{answer}");
    }

    #[test]
    fn a_start_waits_for_an_app_that_goes_away() {
        let folder = tempfile::tempdir().expect("a folder");
        let store = Store::new(folder.path().join("app"));
        let primary = first(&store);
        // Takes one caller and ends without an answer, as a process that exits.
        std::thread::spawn(move || {
            let listener = primary.listener.as_ref().expect("a socket");
            drop(listener.accept());
            drop(primary);
        });
        let second = claim(&store, &asking("/srv/tower")).expect("a claim");
        assert!(matches!(second, Claim::Run(_)));
    }

    #[test]
    fn a_second_start_hands_over_and_a_socket_left_behind_is_replaced() {
        let folder = tempfile::tempdir().expect("a folder");
        let store = Store::new(folder.path().join("app"));
        store.make_folder().expect("the folder");
        let socket = store.folder().join("running.sock");
        // Left behind by an app that was killed.
        drop(UnixListener::bind(&socket).expect("a socket"));

        let primary = first(&store);
        let mode = |path: &Path| path.metadata().expect("there").permissions().mode() & 0o777;
        assert_eq!(mode(store.folder()), 0o700);
        assert_eq!(mode(&socket), 0o600);
        let taken = serving(primary);

        let second = claim(&store, &asking("/srv/tower")).expect("a claim");
        assert!(matches!(second, Claim::Handed(Ok(()))));
        assert_eq!(taken.recv().expect("a request"), asking("/srv/tower"));
        // The longest link arrives whole, and as a link.
        let long = Request {
            link: Some(format!(
                "talia://new?prompt={}",
                "a".repeat(LONGEST_LINK - 19)
            )),
            ..Request::default()
        };
        let again = claim(&store, &long).expect("a claim");
        assert!(matches!(again, Claim::Handed(Ok(()))));
        assert_eq!(taken.recv().expect("a request"), long);

        // With the lock's file gone, whoever answers is still the app that runs.
        std::fs::remove_file(store.folder().join("running.lock")).expect("removed");
        let third = claim(&store, &Request::default()).expect("a claim");
        assert!(matches!(third, Claim::Handed(Ok(()))));
        assert_eq!(taken.recv().expect("a request"), Request::default());

        for bad in [
            "open /srv\n".to_owned(),
            r#"{"version":2,"targets":[],"link":null,"activation":null}"#.to_owned() + "\n",
            r#"{"version":1,"targets":[],"link":null,"activation":null,"run":1}"#.to_owned() + "\n",
            r#"{"version":1,"targets":["","","","","","","","",""],"link":null,"activation":null}"#
                .to_owned()
                + "\n",
            format!("{}\n", "a".repeat(MOST + 1)),
        ] {
            let answer = said(&socket, bad.as_bytes());
            assert!(!answer.contains("\"ok\":true"), "{answer}");
        }
        assert!(taken.try_recv().is_err());
    }
}

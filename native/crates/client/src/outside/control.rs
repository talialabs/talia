//! `talia app [folder]`: the socket on which the command asks the running app to open a folder,
//! as upstream's desktop app listens for `t3 app` (`DesktopAppActivation.ts`,
//! `desktopAppControl.ts`, `DesktopAppActivationBroker.ts`).
//!
//! One line of JSON each way, then the connection closes. Asking changes something (a folder
//! becomes a project), so the socket gives access, and only this user has it: it lies in a folder
//! in the temporary directory that is this user's own, mode 0700 and no link, or nothing listens.
//! Another user can take the folder's name first, which only keeps `talia app` from working. What
//! is left behind at the address is replaced, a link there as itself and never what it leads to.
//! A web page cannot speak to a socket of this kind.

use std::collections::HashSet;
use std::ffi::OsString;
use std::fs::DirBuilder;
use std::io::{self, Read as _, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _, PermissionsExt as _};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use serde_json::{Value, json};
use talia_prims::js;

/// What the folder and the command are called.
pub const NAME: &str = "talia";
/// The longest path a socket can have here.
const LONGEST_PATH: usize = if cfg!(target_os = "macos") { 103 } else { 107 };
/// No request is longer (`MAX_REQUEST_BYTES`).
const MOST: usize = 64 * 1024;
/// How long a caller has to send its line.
const REQUEST: Duration = Duration::from_secs(5);
/// How long the app has to open what was asked (`REQUEST_TIMEOUT_MS`).
const ANSWER: Duration = Duration::from_secs(15);
/// How often a waiting caller is looked at.
const AGAIN: Duration = Duration::from_millis(50);
/// How often the socket is looked for (`MACOS_SOCKET_RECLAIM_INTERVAL_MS`; upstream watches the
/// folder where it can instead).
const LOOK: Duration = Duration::from_secs(1);
/// How many callers are heard at once; one more is hung up on.
const CALLERS: usize = 8;

/// Where the socket lies.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Address {
    pub directory: PathBuf,
    pub socket: PathBuf,
}

/// The address for the app whose server keeps its state in `state`, an absolute path.
#[must_use]
pub fn address(name: &str, state: &Path, temp: &Path, user: u32, longest: usize) -> Address {
    let state = normal(state);
    let digest = ring::digest::digest(&ring::digest::SHA256, state.as_os_str().as_encoded_bytes());
    let hash: String = digest.as_ref()[..12]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let file = format!("{hash}.sock");
    let folder = format!("{name}-{user}");
    let mut directory = normal(temp).join(&folder);
    if directory.join(&file).as_os_str().len() > longest {
        directory = Path::new("/tmp").join(&folder);
    }
    Address {
        socket: directory.join(file),
        directory,
    }
}

/// As Node's `path.join` writes a path: no `.`, no `..`, no doubled or closing slash.
fn normal(path: &Path) -> PathBuf {
    let mut normal = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                normal.pop();
            }
            part => normal.push(part),
        }
    }
    normal
}

/// The temporary directory as the command finds it (`os.tmpdir()`).
fn temp_dir(var: impl Fn(&str) -> Option<OsString>) -> PathBuf {
    ["TMPDIR", "TMP", "TEMP"]
        .iter()
        .find_map(|name| var(name).filter(|value| !value.is_empty()))
        .map(PathBuf::from)
        // A path from wherever the app was started is no place the command would look.
        .filter(|path| path.is_absolute())
        .unwrap_or_else(|| PathBuf::from("/tmp"))
}

fn user() -> u32 {
    rustix::process::getuid().as_raw()
}

/// Where this user's app listens, for the server whose state is in `state`.
#[must_use]
pub fn here(state: &Path) -> Address {
    let temp = temp_dir(|name| std::env::var_os(name));
    address(NAME, state, &temp, user(), LONGEST_PATH)
}

/// Why a request came to nothing (`DesktopAppActivationErrorCode`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Code {
    InvalidRequest,
    RendererUnavailable,
    EnvironmentUnavailable,
    PlatformMismatch,
    ProjectCreateFailed,
    ThreadOpenFailed,
    RequestTimeout,
    InternalError,
}

impl Code {
    const fn as_str(self) -> &'static str {
        match self {
            Self::InvalidRequest => "invalid-request",
            Self::RendererUnavailable => "renderer-unavailable",
            Self::EnvironmentUnavailable => "environment-unavailable",
            Self::PlatformMismatch => "platform-mismatch",
            Self::ProjectCreateFailed => "project-create-failed",
            Self::ThreadOpenFailed => "thread-open-failed",
            Self::RequestTimeout => "request-timeout",
            Self::InternalError => "internal-error",
        }
    }
}

fn refusal(request_id: &str, code: Code, message: &str) -> String {
    let reply = json!({
        "version": 1,
        "requestId": request_id,
        "ok": false,
        "code": code.as_str(),
        "message": message,
    });
    talia_json::stringify(&reply) + "\n"
}

fn success(request_id: &str, project: &str, thread: &str) -> String {
    let reply = json!({
        "version": 1,
        "requestId": request_id,
        "ok": true,
        "projectId": project,
        "threadId": thread,
    });
    talia_json::stringify(&reply) + "\n"
}

/// One `open-workspace` request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub request_id: String,
    pub workspace_root: String,
    /// The system of the folder's path, as a server names its own: `darwin`, `linux`, `windows`.
    pub platform: &'static str,
}

/// The request of a line, or what to answer instead.
fn request_of(line: &[u8]) -> Result<Request, String> {
    let invalid = |id: &str, message: &str| refusal(id, Code::InvalidRequest, message);
    let Ok(value) = serde_json::from_str::<Value>(&String::from_utf8_lossy(line)) else {
        return Err(invalid(
            "invalid-request",
            "The desktop app request is not valid JSON.",
        ));
    };
    let filled = |key: &str| {
        value[key]
            .as_str()
            .filter(|text| !js::trim(text).is_empty())
    };
    let platform = match value["platform"].as_str() {
        Some("darwin") => Some("darwin"),
        Some("linux") => Some("linux"),
        Some("win32") => Some("windows"),
        _ => None,
    };
    if value["version"].as_f64() == Some(1.0)
        && value["type"] == "open-workspace"
        && let (Some(request_id), Some(root), Some(platform)) =
            (filled("requestId"), filled("workspaceRoot"), platform)
    {
        return Ok(Request {
            request_id: request_id.to_owned(),
            // As the server reads the path of a project.
            workspace_root: js::trim(root).to_owned(),
            platform,
        });
    }
    let id = filled("requestId").unwrap_or("invalid-request");
    Err(invalid(id, "The desktop app request is invalid."))
}

/// The answer to one request, owed to its caller. Dropped without one, the caller is told that the
/// app is going.
pub struct Answer {
    request_id: String,
    reply: Sender<String>,
    gone: Arc<AtomicBool>,
}

impl Answer {
    /// Whether the caller was answered or went away: nothing more is to be done for it.
    #[must_use]
    pub fn gone(&self) -> bool {
        self.gone.load(Ordering::SeqCst)
    }

    pub fn done(self, project: &str, thread: &str) {
        let line = success(&self.request_id, project, thread);
        // A caller that went away is nobody's concern.
        drop(self.reply.send(line));
    }

    pub fn refuse(self, code: Code, message: &str) {
        let line = refusal(&self.request_id, code, message);
        drop(self.reply.send(line));
    }
}

/// The socket while this app has it.
pub struct Socket {
    address: Address,
    user: u32,
    /// The inode of what was bound; none once the app is closing.
    bound: Mutex<Option<u64>>,
    closing: AtomicBool,
}

impl Socket {
    /// Takes the socket away, unless what is at its address by now is another's.
    pub fn close(&self) {
        self.closing.store(true, Ordering::SeqCst);
        if let Some(inode) = self.bound().take()
            && inode_of(&self.address.socket).is_ok_and(|found| found == inode)
        {
            drop(std::fs::remove_file(&self.address.socket));
        }
    }

    fn bound(&self) -> MutexGuard<'_, Option<u64>> {
        self.bound.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn closing(&self) -> bool {
        self.closing.load(Ordering::SeqCst)
    }
}

/// The socket is there to be served.
pub struct Control {
    listener: UnixListener,
    socket: Arc<Socket>,
    answer_within: Duration,
    look_every: Duration,
}

/// Binds the socket, in place of one that an app left behind or still holds.
///
/// # Errors
/// When the folder is not this user's own, or nothing can be bound in it.
pub fn listen(address: Address) -> io::Result<Control> {
    listen_as(address, user())
}

fn listen_as(address: Address, user: u32) -> io::Result<Control> {
    let (listener, inode) = bind(&address, user, false)?;
    let socket = Arc::new(Socket {
        address,
        user,
        bound: Mutex::new(Some(inode)),
        closing: AtomicBool::new(false),
    });
    Ok(Control {
        listener,
        socket,
        answer_within: ANSWER,
        look_every: LOOK,
    })
}

/// The folder, made this user's own.
fn prepare(directory: &Path, user: u32) -> io::Result<()> {
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(directory)?;
    let found = std::fs::symlink_metadata(directory)?;
    let refused = |why: &str| {
        let why = format!("{} {why}", directory.display());
        Err(io::Error::new(io::ErrorKind::PermissionDenied, why))
    };
    if !found.is_dir() {
        return refused("is not a directory.");
    }
    if found.uid() != user {
        return refused("is owned by another user.");
    }
    std::fs::set_permissions(directory, std::fs::Permissions::from_mode(0o700))
}

fn inode_of(path: &Path) -> io::Result<u64> {
    std::fs::symlink_metadata(path).map(|found| found.ino())
}

/// Binds under a name of its own and then moves to the address: over what is there, or only where
/// nothing is.
fn bind(address: &Address, user: u32, only_free: bool) -> io::Result<(UnixListener, u64)> {
    static TIMES: AtomicU32 = AtomicU32::new(0);
    prepare(&address.directory, user)?;
    let times = TIMES.fetch_add(1, Ordering::Relaxed);
    let staging = address
        .directory
        .join(format!("{:x}-{times:x}.tmp", std::process::id()));
    match std::fs::remove_file(&staging) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    let listener = UnixListener::bind(&staging)?;
    let place = || -> io::Result<u64> {
        std::fs::set_permissions(&staging, std::fs::Permissions::from_mode(0o600))?;
        let inode = inode_of(&staging)?;
        if only_free {
            std::fs::hard_link(&staging, &address.socket)?;
            std::fs::remove_file(&staging)?;
        } else {
            std::fs::rename(&staging, &address.socket)?;
        }
        listener.set_nonblocking(true)?;
        Ok(inode)
    };
    match place() {
        Ok(inode) => Ok((listener, inode)),
        Err(error) => {
            drop(std::fs::remove_file(&staging));
            Err(error)
        }
    }
}

impl Control {
    #[must_use]
    pub fn socket(&self) -> Arc<Socket> {
        Arc::clone(&self.socket)
    }

    /// Takes requests until the socket is closed. Blocks: for a thread of its own. `take` passes a
    /// request on to the window's thread.
    pub fn serve(mut self, take: impl Fn(Request, Answer) + Clone + Send + 'static) {
        let pending = Arc::new(Mutex::new(HashSet::new()));
        let callers = Arc::new(());
        let mut looked = Instant::now();
        while !self.socket.closing() {
            self.wait_for_a_caller();
            match self.listener.accept() {
                Ok((stream, _)) => {
                    let seat = Arc::clone(&callers);
                    if Arc::strong_count(&callers) > CALLERS + 1 {
                        continue;
                    }
                    let caller = Caller {
                        socket: self.socket(),
                        pending: Arc::clone(&pending),
                        answer_within: self.answer_within,
                    };
                    let take = take.clone();
                    std::thread::spawn(move || {
                        let _seat = seat;
                        // A caller that goes away is nobody's concern.
                        drop(caller.hear(stream, take));
                    });
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                Err(_) => std::thread::sleep(Duration::from_secs(1)),
            }
            if looked.elapsed() >= self.look_every {
                looked = Instant::now();
                self.reclaim();
            }
        }
    }

    fn wait_for_a_caller(&self) {
        let Ok(patience) = Timespec::try_from(self.look_every) else {
            return;
        };
        let mut listening = [PollFd::new(&self.listener, PollFlags::IN)];
        // Interrupted or failed, the loop comes round again.
        let _ = poll(&mut listening, Some(&patience));
    }

    /// Binds anew if the socket went, and leaves alone whatever another put there.
    fn reclaim(&mut self) {
        let mut bound = self.socket.bound();
        let address = &self.socket.address;
        let went =
            inode_of(&address.socket).is_err_and(|error| error.kind() == io::ErrorKind::NotFound);
        if bound.is_some()
            && went
            && let Ok((listener, inode)) = bind(address, self.socket.user, true)
        {
            self.listener = listener;
            *bound = Some(inode);
        }
    }
}

/// What a caller's line came to.
enum Heard {
    Line(Vec<u8>),
    TooLong,
}

struct Caller {
    socket: Arc<Socket>,
    /// The ids that wait for an answer.
    pending: Arc<Mutex<HashSet<String>>>,
    answer_within: Duration,
}

impl Caller {
    fn hear(&self, mut stream: UnixStream, take: impl Fn(Request, Answer)) -> io::Result<()> {
        let arrived = Instant::now();
        // A Mac hands down that the listener does not wait.
        stream.set_nonblocking(false)?;
        stream.set_write_timeout(Some(REQUEST))?;
        let request = match read_line(&mut stream, arrived + REQUEST)? {
            Heard::Line(line) => request_of(&line),
            Heard::TooLong => Err(refusal(
                "invalid-request",
                Code::InvalidRequest,
                "The desktop app request is too large.",
            )),
        };
        let request = match request {
            Ok(request) => request,
            Err(reply) => return stream.write_all(reply.as_bytes()),
        };
        let id = request.request_id.clone();
        let refused = |code: Code, message: &str| refusal(&id, code, message);
        if self.socket.closing() {
            let reply = refused(Code::RendererUnavailable, "T3 Code is shutting down.");
            return stream.write_all(reply.as_bytes());
        }
        if !self.pending().insert(id.clone()) {
            let reply = refused(Code::InvalidRequest, "The request id is already in use.");
            return stream.write_all(reply.as_bytes());
        }
        let (reply, replied) = mpsc::channel();
        let gone = Arc::<AtomicBool>::default();
        take(
            request,
            Answer {
                request_id: id.clone(),
                reply,
                gone: Arc::clone(&gone),
            },
        );
        let reply = self.wait(
            &mut stream,
            &replied,
            arrived + self.answer_within,
            &refused,
        );
        gone.store(true, Ordering::SeqCst);
        self.pending().remove(&id);
        match reply {
            Some(reply) => stream.write_all(reply.as_bytes()),
            None => Ok(()),
        }
    }

    fn pending(&self) -> MutexGuard<'_, HashSet<String>> {
        self.pending.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The line to send back, or none if the caller went away.
    fn wait(
        &self,
        stream: &mut UnixStream,
        replied: &Receiver<String>,
        until: Instant,
        refused: &impl Fn(Code, &str) -> String,
    ) -> Option<String> {
        let shutting = || refused(Code::RendererUnavailable, "T3 Code is shutting down.");
        stream.set_read_timeout(Some(AGAIN)).ok()?;
        let mut more = [0; 512];
        loop {
            match replied.try_recv() {
                Ok(reply) => return Some(reply),
                Err(TryRecvError::Disconnected) => return Some(shutting()),
                Err(TryRecvError::Empty) => {}
            }
            if self.socket.closing() {
                return Some(shutting());
            }
            if Instant::now() >= until {
                return Some(refused(
                    Code::RequestTimeout,
                    "The desktop app did not finish opening the project in time.",
                ));
            }
            match stream.read(&mut more) {
                Ok(0) => return None,
                // What follows the line says nothing.
                Ok(_) => std::thread::sleep(AGAIN),
                Err(error) if waits(&error) => {}
                Err(_) => return None,
            }
        }
    }
}

/// Whether a read only found nothing yet.
fn waits(error: &io::Error) -> bool {
    use io::ErrorKind::{Interrupted, TimedOut, WouldBlock};
    matches!(error.kind(), WouldBlock | TimedOut | Interrupted)
}

/// The first line, if it is whole by `until`. The line and what came with it may not be longer
/// than [`MOST`].
fn read_line(stream: &mut UnixStream, until: Instant) -> io::Result<Heard> {
    let mut read = Vec::new();
    let mut buffer = [0; 4096];
    loop {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        stream.set_read_timeout(Some(left))?;
        let count = stream.read(&mut buffer)?;
        if count == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        let start = read.len();
        read.extend_from_slice(&buffer[..count]);
        if read.len() > MOST {
            return Ok(Heard::TooLong);
        }
        if let Some(end) = buffer[..count].iter().position(|byte| *byte == b'\n') {
            read.truncate(start + end);
            return Ok(Heard::Line(read));
        }
    }
}

#[cfg(test)]
mod tests;

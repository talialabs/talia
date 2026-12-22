//! One program in a pseudo terminal, with a thread that reads what it prints,
//! one that writes what clients type and one that waits for its end. Reads and
//! writes of a terminal block, so none of them runs on an async worker.

use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc};
use std::time::Duration;

use portable_pty::{CommandBuilder, MasterPty, PtySize, native_pty_system};
use rustix::process::{Pid, Signal};
use tokio::sync::watch;

use crate::shell::Environment;

/// How long output may still arrive after the program ended, when something
/// else keeps the terminal open. As node-pty waits.
const DRAIN_AFTER_EXIT: Duration = Duration::from_millis(200);
const READ_BYTES: usize = 64 * 1024;

#[derive(Clone, Copy, Debug)]
pub struct Command<'a> {
    pub program: &'a Path,
    pub args: &'a [&'a str],
    pub cwd: &'a Path,
    pub env: &'a Environment,
    pub cols: u16,
    pub rows: u16,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PtyEvent {
    Output(String),
    /// The last event. As node-pty reports it: a process a signal ended has
    /// exit code 0, and `signal` is 0 for one that exited by itself.
    Exit {
        code: i32,
        signal: i32,
    },
}

type Sink = Box<dyn Fn(PtyEvent) + Send>;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The running program.
pub struct PtyProcess {
    pid: i32,
    device: Option<PathBuf>,
    master: Mutex<Box<dyn MasterPty + Send>>,
    input: mpsc::Sender<Vec<u8>>,
    exited: watch::Receiver<bool>,
}

impl std::fmt::Debug for PtyProcess {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PtyProcess")
            .field("pid", &self.pid)
            .finish_non_exhaustive()
    }
}

/// What a spawned program prints, held back until somebody listens.
pub struct Events {
    reader: Box<dyn Read + Send>,
    child: std::process::Child,
    device: Option<PathBuf>,
    exited: watch::Sender<bool>,
}

impl std::fmt::Debug for Events {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Events").finish_non_exhaustive()
    }
}

fn other(error: impl std::fmt::Display) -> io::Error {
    io::Error::other(error.to_string())
}

/// The settings node-pty gives a terminal beyond the kernel's own.
fn tune(device: &Path) -> io::Result<()> {
    use rustix::fs::{Mode, OFlags};
    use rustix::termios::{InputModes, OptionalActions, tcgetattr, tcsetattr};

    let flags = OFlags::RDWR | OFlags::NOCTTY | OFlags::CLOEXEC;
    let slave = rustix::fs::open(device, flags, Mode::empty())?;
    let mut settings = tcgetattr(&slave)?;
    settings.input_modes |=
        InputModes::IXANY | InputModes::IMAXBEL | InputModes::BRKINT | InputModes::IUTF8;
    tcsetattr(&slave, OptionalActions::Now, &settings)?;
    Ok(())
}

/// Starts a program as the leader of a new session with a terminal of its own.
pub fn spawn(command: Command<'_>) -> io::Result<(PtyProcess, Events)> {
    let size = PtySize {
        cols: command.cols,
        rows: command.rows,
        pixel_width: 0,
        pixel_height: 0,
    };
    let pair = native_pty_system().openpty(size).map_err(other)?;
    let device = pair.master.tty_name();
    if let Some(device) = &device {
        tune(device)?;
    }

    let mut builder = CommandBuilder::new(command.program);
    builder.args(command.args);
    builder.cwd(command.cwd);
    builder.env_clear();
    for (name, value) in command.env {
        builder.env(name, value);
    }
    builder.env("PWD", command.cwd);
    builder.env("TERM", "xterm-256color");

    let reader = pair.master.try_clone_reader().map_err(other)?;
    let mut writer = pair.master.take_writer().map_err(other)?;
    let child: Box<dyn portable_pty::Child> = pair.slave.spawn_command(builder).map_err(other)?;
    // Without this the terminal never ends: the server would hold it open too.
    drop(pair.slave);
    let child = child
        .downcast::<std::process::Child>()
        .map_err(|_| other("the terminal's child is not a process"))?;
    talia_prims::descriptors::give_back(Some(child.id()));
    let pid = i32::try_from(child.id()).map_err(other)?;

    let (input, typed) = mpsc::channel::<Vec<u8>>();
    std::thread::Builder::new()
        .name("talia-pty-write".into())
        .spawn(move || {
            while let Ok(bytes) = typed.recv() {
                if writer.write_all(&bytes).is_err() {
                    break;
                }
            }
        })?;

    let (exited_sender, exited) = watch::channel(false);
    let process = PtyProcess {
        pid,
        device: device.clone(),
        master: Mutex::new(pair.master),
        input,
        exited,
    };
    let events = Events {
        reader,
        child: *child,
        device,
        exited: exited_sender,
    };
    Ok((process, events))
}

/// Unblocks a read of a terminal that something else still holds open.
fn wake(device: &Path) {
    use rustix::fs::{Mode, OFlags};
    use rustix::termios::{Action, tcflow};

    let flags = OFlags::WRONLY | OFlags::NOCTTY | OFlags::NONBLOCK | OFlags::CLOEXEC;
    let Ok(slave) = rustix::fs::open(device, flags, Mode::empty()) else {
        return;
    };
    // Output the user stopped with ^S would otherwise hold the byte back.
    let _ = tcflow(&slave, Action::OOn);
    let _ = rustix::io::write(&slave, &[0]);
}

impl Events {
    /// Delivers everything the program prints and then its end, in order, from
    /// threads of its own.
    pub fn start(self, sink: impl Fn(PtyEvent) + Send + 'static) -> io::Result<()> {
        let Events {
            mut reader,
            mut child,
            device,
            exited,
        } = self;
        let sink: Arc<Mutex<Option<Sink>>> = Arc::new(Mutex::new(Some(Box::new(sink))));
        let stop = Arc::new(AtomicBool::new(false));
        let (done, drained) = mpsc::channel::<()>();

        let output = Arc::clone(&sink);
        let stopped = Arc::clone(&stop);
        std::thread::Builder::new()
            .name("talia-pty-read".into())
            .spawn(move || {
                let deliver = |text: String| match &*lock(&output) {
                    Some(sink) => {
                        if !text.is_empty() {
                            sink(PtyEvent::Output(text));
                        }
                        true
                    }
                    None => false,
                };
                let mut decoder = Utf8Decoder::default();
                let mut buffer = vec![0; READ_BYTES];
                loop {
                    let read = match reader.read(&mut buffer) {
                        Ok(0) => break,
                        Ok(read) => read,
                        Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                        Err(_) => break,
                    };
                    let stopping = stopped.load(Ordering::SeqCst);
                    let mut bytes = &buffer[..read];
                    if stopping {
                        bytes = bytes.strip_suffix(&[0]).unwrap_or(bytes);
                    }
                    if !deliver(decoder.decode(bytes)) || stopping {
                        break;
                    }
                }
                deliver(decoder.finish());
                let _ = done.send(());
            })?;

        std::thread::Builder::new()
            .name("talia-pty-wait".into())
            .spawn(move || {
                use std::os::unix::process::ExitStatusExt;

                let (code, signal) = match child.wait() {
                    Ok(status) => (status.code().unwrap_or(0), status.signal().unwrap_or(0)),
                    Err(error) => {
                        tracing::warn!(%error, "could not wait for a terminal's process");
                        (1, 0)
                    }
                };
                exited.send_replace(true);
                if drained.recv_timeout(DRAIN_AFTER_EXIT).is_err() {
                    stop.store(true, Ordering::SeqCst);
                    if let Some(device) = &device {
                        wake(device);
                    }
                    let _ = drained.recv_timeout(DRAIN_AFTER_EXIT);
                }
                let sink = lock(&sink).take();
                if let Some(sink) = sink {
                    sink(PtyEvent::Exit { code, signal });
                }
            })?;
        Ok(())
    }
}

impl PtyProcess {
    #[must_use]
    pub fn pid(&self) -> i32 {
        self.pid
    }

    /// Path of the terminal device the program reads.
    #[must_use]
    pub fn device(&self) -> Option<&Path> {
        self.device.as_deref()
    }

    /// Queues input. Never waits for the program to read it.
    pub fn write(&self, bytes: Vec<u8>) -> io::Result<()> {
        self.input
            .send(bytes)
            .map_err(|_| other("the terminal no longer takes input"))
    }

    pub fn resize(&self, cols: u16, rows: u16) -> io::Result<()> {
        lock(&self.master)
            .resize(PtySize {
                cols,
                rows,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(other)
    }

    #[must_use]
    pub fn has_exited(&self) -> bool {
        *self.exited.borrow()
    }

    /// Resolves once the program has ended.
    pub async fn exited(&self) {
        let mut exited = self.exited.clone();
        // An error means the waiting thread is gone, and with it the program.
        let _ = exited.wait_for(|exited| *exited).await;
    }

    /// Signals the program unless it has ended: its number may be another's by
    /// then.
    pub fn signal(&self, signal: Signal) {
        if let Some(pid) = Pid::from_raw(self.pid).filter(|_| !self.has_exited()) {
            let _ = rustix::process::kill_process(pid, signal);
        }
    }
}

/// UTF-8 split across reads, decoded as Node's `StringDecoder` decodes it: what
/// is not UTF-8 becomes U+FFFD, an unfinished character waits for the rest.
#[derive(Debug, Default)]
pub struct Utf8Decoder {
    pending: Vec<u8>,
}

impl Utf8Decoder {
    pub fn decode(&mut self, bytes: &[u8]) -> String {
        self.pending.extend_from_slice(bytes);
        let mut text = String::with_capacity(self.pending.len());
        let mut used = 0;
        for chunk in self.pending.utf8_chunks() {
            let invalid = chunk.invalid();
            text.push_str(chunk.valid());
            used += chunk.valid().len();
            if invalid.is_empty() {
                continue;
            }
            // Only the last bytes of the input can be an unfinished character.
            let at_end = used + invalid.len() == self.pending.len();
            let unfinished = at_end
                && std::str::from_utf8(invalid).is_err_and(|error| error.error_len().is_none());
            if unfinished {
                break;
            }
            text.push('\u{fffd}');
            used += invalid.len();
        }
        self.pending.drain(..used);
        text
    }

    /// What an unfinished character becomes when nothing more can follow.
    pub fn finish(&mut self) -> String {
        if std::mem::take(&mut self.pending).is_empty() {
            String::new()
        } else {
            "\u{fffd}".to_owned()
        }
    }
}

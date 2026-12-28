//! The app's side of the worker of a PDF, a workbook or a presentation: one process for each open document, asked
//! one thing at a time, and killed when it takes too long or the document is closed.
//!
//! The process protects the app against a crash, a hang and a file that wants all the memory. It
//! is no sandbox: it runs as the person does, so a parser that a file had taken over could read
//! what they can read and use the network.

use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError, TryRecvError};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime};

use rune::Waker;

use super::wire::{Ask, Said};

/// Why there are no more answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lost {
    /// The worker took too long, and was killed.
    Slow,
    /// It ended over a question, or said what no worker says.
    Crashed,
    /// It had answered, and had ended before it was asked again.
    Gone,
}

/// What a worker said, with the number of its document.
pub type Heard<T = Pdf> = (u64, Result<<T as Talk>::Said, Lost>);

/// What is said with a kind of worker.
pub trait Talk: 'static {
    type Ask: Send + Sync + 'static;
    type Said: Send + 'static;
    /// What the program is started with to be this worker.
    const KIND: &'static str;
    /// The variables of the app's environment that it needs.
    const KEEP: &'static [&'static str];

    /// # Errors
    /// When the worker is gone.
    fn send(ask: &Self::Ask, to: &mut impl Write) -> io::Result<()>;
    /// # Errors
    /// When the worker is gone, or says what no worker says.
    fn receive(from: &mut impl Read) -> io::Result<Self::Said>;
    /// Whether the answer is one to the question.
    fn fits(ask: &Self::Ask, said: &Self::Said) -> bool;
    fn limit(ask: &Self::Ask, patience: &Patience) -> Duration;
}

/// The worker that reads a PDF.
pub struct Pdf;

impl Talk for Pdf {
    type Ask = Ask;
    type Said = Said;
    const KIND: &'static str = "--pdf-worker";
    const KEEP: &'static [&'static str] = &[];

    fn send(ask: &Ask, to: &mut impl Write) -> io::Result<()> {
        ask.send(to)
    }

    fn receive(from: &mut impl Read) -> io::Result<Said> {
        Said::receive(from)
    }

    fn fits(ask: &Ask, said: &Said) -> bool {
        fits(ask, said)
    }

    fn limit(ask: &Ask, patience: &Patience) -> Duration {
        match ask {
            Ask::Open { .. } => patience.open,
            Ask::Draw { .. } => patience.draw,
            Ask::Text { .. } => patience.text,
        }
    }
}

/// How long the answer to each question may take, the sending of the question with it.
#[derive(Clone, Copy, Debug)]
pub struct Patience {
    pub open: Duration,
    pub draw: Duration,
    pub text: Duration,
}

impl Default for Patience {
    fn default() -> Self {
        Self {
            open: Duration::from_secs(30),
            draw: Duration::from_secs(20),
            text: Duration::from_secs(10),
        }
    }
}

/// When a program's file was written and how long it is.
pub type Stamp = Option<(SystemTime, u64)>;

#[must_use]
pub fn stamp(path: &Path) -> Stamp {
    let file = std::fs::metadata(path).ok()?;
    Some((file.modified().ok()?, file.len()))
}

/// The stamp of this program, to be taken when the app begins.
#[must_use]
pub fn own_stamp() -> Stamp {
    std::env::current_exe().ok().and_then(|path| stamp(&path))
}

/// This program, to start the worker from. A newer one in its place need not speak as this one
/// does.
///
/// # Errors
/// With words for the person, when it cannot be had.
pub fn this_program(began: Stamp) -> Result<PathBuf, &'static str> {
    if cfg!(target_os = "linux") {
        // The program that runs, also when its file was replaced or removed.
        return Ok("/proc/self/exe".into());
    }
    let path = std::env::current_exe().map_err(|_| "Unable to open PDF.")?;
    unchanged(path, began)
}

fn unchanged(path: PathBuf, began: Stamp) -> Result<PathBuf, &'static str> {
    if stamp(&path) == began {
        Ok(path)
    } else {
        Err("The app was changed on disk. Restart it to show PDFs.")
    }
}

/// `program --pdf-worker`, or another `kind` of worker, with nothing of the app's environment,
/// which may hold keys, but the variables named in `keep`, and away from its folder.
pub(crate) fn command(program: &Path, kind: &str, keep: &[&str]) -> Command {
    let mut command = Command::new(program);
    command.arg(kind).env_clear();
    // What the system needs to start a program at all.
    for name in ["LD_LIBRARY_PATH", "SystemRoot"].iter().chain(keep) {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.arg0("talia-native").current_dir("/");
    }
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    command
}

/// Whether the answer is one to the question.
fn fits(ask: &Ask, said: &Said) -> bool {
    match (ask, said) {
        (Ask::Open { .. }, Said::Pages { .. } | Said::Locked | Said::Broken) => true,
        (
            Ask::Draw { page, scale },
            Said::Drawn {
                page: of,
                scale: at,
                ..
            },
        ) => of == page && at.to_bits() == scale.to_bits(),
        (Ask::Draw { page, .. }, Said::Failed { page: of, text })
        | (Ask::Text { page }, Said::Failed { page: of, text }) => {
            of == page && *text == matches!(ask, Ask::Text { .. })
        }
        (Ask::Text { page }, Said::Text { page: of, .. }) => of == page,
        _ => false,
    }
}

/// Asks one thing and waits for the answer to it.
fn put<T: Talk>(
    ask: T::Ask,
    write: &mpsc::SyncSender<Arc<T::Ask>>,
    answered: &mpsc::Receiver<T::Said>,
    limit: Duration,
) -> Result<T::Said, Lost> {
    let ask = Arc::new(ask);
    write.send(Arc::clone(&ask)).map_err(|_| Lost::Crashed)?;
    match answered.recv_timeout(limit) {
        Ok(said) if T::fits(&ask, &said) => Ok(said),
        Ok(_) | Err(RecvTimeoutError::Disconnected) => Err(Lost::Crashed),
        Err(RecvTimeoutError::Timeout) => Err(Lost::Slow),
    }
}

fn lock(child: &Mutex<Child>) -> MutexGuard<'_, Child> {
    child.lock().unwrap_or_else(PoisonError::into_inner)
}

fn end(child: &Mutex<Child>) {
    let mut child = lock(child);
    // Either may have happened already.
    let _ = child.kill();
    let _ = child.wait();
}

/// A running worker. Dropping it kills the process.
pub struct Worker<T: Talk = Pdf> {
    asks: mpsc::Sender<T::Ask>,
    child: Arc<Mutex<Child>>,
}

impl<T: Talk> Worker<T> {
    /// Starts `program` as this kind of worker. Each answer goes to `heard` with `number`, and
    /// `waker` wakes the window for it.
    ///
    /// # Errors
    /// When the process cannot be started.
    pub fn start(
        program: &Path,
        number: u64,
        patience: Patience,
        heard: mpsc::Sender<Heard<T>>,
        waker: Option<Waker>,
    ) -> io::Result<Self> {
        let mut child = command(program, T::KIND, T::KEEP).spawn()?;
        let (Some(input), Some(output)) = (child.stdin.take(), child.stdout.take()) else {
            return Err(io::ErrorKind::BrokenPipe.into());
        };
        let child = Arc::new(Mutex::new(child));
        // One answer and no more waits here: a worker that says more than it is asked for is
        // held back by its pipe, and does not fill the app's memory.
        let (answers, answered) = mpsc::sync_channel(1);
        std::thread::spawn(move || {
            let mut output = BufReader::new(output);
            while let Ok(said) = T::receive(&mut output) {
                if answers.send(said).is_err() {
                    break;
                }
            }
        });
        // Writing is a thread of its own, so that the time limit holds for a worker that does not
        // read. It ends when the worker is killed or the questions end.
        let (write, writes) = mpsc::sync_channel::<Arc<T::Ask>>(1);
        std::thread::spawn(move || {
            let mut input = BufWriter::new(input);
            while let Ok(ask) = writes.recv() {
                if T::send(&ask, &mut input).is_err() {
                    break;
                }
            }
        });
        let (asks, asked) = mpsc::channel::<T::Ask>();
        let running = Arc::clone(&child);
        std::thread::spawn(move || {
            let mut worked = false;
            while let Ok(ask) = asked.recv() {
                let limit = T::limit(&ask, &patience);
                let ended = lock(&running).try_wait().is_ok_and(|at| at.is_some());
                let said = match answered.try_recv() {
                    _ if worked && ended => Err(Lost::Gone),
                    Err(TryRecvError::Disconnected) if worked => Err(Lost::Gone),
                    // An answer to nothing.
                    Ok(_) => Err(Lost::Crashed),
                    Err(_) => put::<T>(ask, &write, &answered, limit),
                };
                worked = true;
                let lost = said.is_err();
                if lost {
                    end(&running);
                }
                if heard.send((number, said)).is_err() {
                    break;
                }
                if let Some(waker) = &waker {
                    waker();
                }
                if lost {
                    break;
                }
            }
        });
        Ok(Self { asks, child })
    }

    pub fn ask(&self, ask: T::Ask) {
        // A worker that is gone has said so already.
        let _ = self.asks.send(ask);
    }

    /// The process, for a test to see that it ends.
    #[must_use]
    pub fn id(&self) -> u32 {
        lock(&self.child).id()
    }
}

impl<T: Talk> Drop for Worker<T> {
    fn drop(&mut self) {
        end(&self.child);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_to_something_else_is_no_answer() {
        let draw = Ask::Draw {
            page: 2,
            scale: 1.5,
        };
        let drawn = |page, scale| Said::Drawn {
            page,
            scale,
            width: 1,
            height: 1,
            rgba: vec![0; 4],
        };
        let failed = |page, text| Said::Failed { page, text };
        let text = |page| Said::Text {
            page,
            runs: Vec::new(),
        };
        assert!(fits(&draw, &drawn(2, 1.5)) && fits(&draw, &failed(2, false)));
        for said in [drawn(1, 1.5), drawn(2, 1.0), failed(2, true), text(2)] {
            assert!(!fits(&draw, &said), "{said:?}");
        }
        let read = Ask::Text { page: 2 };
        assert!(fits(&read, &text(2)) && fits(&read, &failed(2, true)));
        for said in [text(1), failed(2, false), drawn(2, 1.5), Said::Locked] {
            assert!(!fits(&read, &said), "{said:?}");
        }
    }

    #[test]
    fn a_program_file_that_was_changed_is_not_started() {
        let folder = tempfile::tempdir().expect("a folder");
        let path = folder.path().join("app");
        std::fs::write(&path, "old").expect("a file");
        let began = stamp(&path);
        assert_eq!(unchanged(path.clone(), began), Ok(path.clone()));
        std::fs::write(&path, "newer").expect("a file");
        assert!(unchanged(path.clone(), began).is_err());
        std::fs::remove_file(&path).expect("removes");
        assert!(unchanged(path, began).is_err());
    }

    #[test]
    fn the_worker_gets_none_of_the_apps_environment() {
        let command = command(Path::new("/app"), "--pdf-worker", &[]);
        let kept: Vec<_> = command
            .get_envs()
            .filter(|(_, value)| value.is_some())
            .collect();
        assert!(
            (kept.iter()).all(|(name, _)| *name == "LD_LIBRARY_PATH" || *name == "SystemRoot"),
            "{kept:?}"
        );
        #[cfg(unix)]
        assert_eq!(command.get_current_dir(), Some(Path::new("/")));
    }
}

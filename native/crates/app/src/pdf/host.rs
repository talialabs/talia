//! The app's side of a PDF's worker: one process for each open document, asked one thing at a
//! time, and killed when it takes too long or the document is closed.

use std::io::{self, BufReader, BufWriter};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use rune::Waker;

use super::wire::{Ask, Said};

/// Why there are no more answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lost {
    /// The worker took too long, and was killed.
    Slow,
    /// It ended, or said what no worker says.
    Crashed,
}

/// What a worker said, with the number of its document.
pub type Heard = (u64, Result<Said, Lost>);

/// How long the answer to each question may take.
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
pub struct Worker {
    asks: mpsc::Sender<Ask>,
    child: Arc<Mutex<Child>>,
}

impl Worker {
    /// Starts `program --pdf-worker`. Each answer goes to `heard` with `number`, and `waker`
    /// wakes the window for it.
    ///
    /// # Errors
    /// When the process cannot be started.
    pub fn start(
        program: &Path,
        number: u64,
        patience: Patience,
        heard: mpsc::Sender<Heard>,
        waker: Option<Waker>,
    ) -> io::Result<Self> {
        let mut child = Command::new(program)
            .arg("--pdf-worker")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let (Some(input), Some(output)) = (child.stdin.take(), child.stdout.take()) else {
            return Err(io::ErrorKind::BrokenPipe.into());
        };
        let child = Arc::new(Mutex::new(child));
        let (answers, answered) = mpsc::channel();
        std::thread::spawn(move || {
            let mut output = BufReader::new(output);
            while let Ok(said) = Said::receive(&mut output) {
                if answers.send(said).is_err() {
                    break;
                }
            }
        });
        let (asks, asked) = mpsc::channel::<Ask>();
        let running = Arc::clone(&child);
        std::thread::spawn(move || {
            let mut input = BufWriter::new(input);
            while let Ok(ask) = asked.recv() {
                let limit = match ask {
                    Ask::Open { .. } => patience.open,
                    Ask::Draw { .. } => patience.draw,
                    Ask::Text { .. } => patience.text,
                };
                let said = match ask.send(&mut input) {
                    Ok(()) => answered.recv_timeout(limit).map_err(|error| match error {
                        RecvTimeoutError::Timeout => Lost::Slow,
                        RecvTimeoutError::Disconnected => Lost::Crashed,
                    }),
                    Err(_) => Err(Lost::Crashed),
                };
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

    pub fn ask(&self, ask: Ask) {
        // A worker that is gone has said so already.
        let _ = self.asks.send(ask);
    }

    /// The process, for a test to see that it ends.
    #[must_use]
    pub fn id(&self) -> u32 {
        lock(&self.child).id()
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        end(&self.child);
    }
}

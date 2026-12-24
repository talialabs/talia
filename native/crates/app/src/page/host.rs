//! The app's side of the page worker: one process for all pages, killed when it takes too long.
//! What it says is kept here until the app looks, and only the newest of it, so that a page that
//! moves all the time fills nothing while the app is busy or hidden.
//!
//! The process protects the app against a crash, a hang and a page that wants all the memory. It
//! is no sandbox: what keeps a page from reading files and the network is that its scripts have
//! nothing to do so with.

use std::collections::{BTreeMap, VecDeque};
use std::io::{self, BufReader, BufWriter};
use std::ops::Range;
use std::path::Path;
use std::process::{Child, Stdio};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, mpsc};
use std::time::{Duration, Instant};

use rune::Waker;

use super::wire::{Ask, Said};
use crate::pdf::host::command;

/// How long the worker may take over one question.
pub const PATIENCE: Duration = Duration::from_secs(10);

/// What a system needs to find the person's fonts.
const FONT_VARIABLES: [&str; 6] = [
    "HOME",
    "FONTCONFIG_FILE",
    "FONTCONFIG_PATH",
    "XDG_CONFIG_HOME",
    "XDG_DATA_DIRS",
    "XDG_DATA_HOME",
];

/// So many wishes of pages are kept until the app looks.
const MOST_TOLD: usize = 1_000;

/// The worker is gone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lost {
    /// The page it was busy with, if it was with one.
    pub over: Option<u64>,
    /// It took too long, and was killed.
    pub slow: bool,
}

/// What the worker has said since the app last looked, the newest of each kind.
#[derive(Default)]
struct Inbox {
    laid: BTreeMap<u64, Said>,
    drawn: BTreeMap<(u64, u32), Said>,
    /// Wishes and refusals, in their order.
    told: Vec<Said>,
    /// The strips each page is asked for; no others are kept.
    held: BTreeMap<u64, Range<u32>>,
    lost: Option<Lost>,
}

impl Inbox {
    fn is_empty(&self) -> bool {
        self.laid.is_empty() && self.drawn.is_empty() && self.told.is_empty() && self.lost.is_none()
    }

    fn put(&mut self, said: Said) {
        match &said {
            Said::Done => {}
            Said::Laid { page, .. } => {
                if self.held.contains_key(page) {
                    self.laid.insert(*page, said);
                }
            }
            Said::Drawn { page, strip, .. } => {
                if self.held.get(page).is_some_and(|held| held.contains(strip)) {
                    self.drawn.insert((*page, *strip), said);
                }
            }
            Said::Told { .. } | Said::Refused { .. } => {
                if self.told.len() < MOST_TOLD {
                    self.told.push(said);
                }
            }
        }
    }

    /// Follows what the app asks, so that nothing arrives that it no longer wants.
    fn asked(&mut self, ask: &Ask) {
        match ask {
            Ask::Open { page, .. } => {
                self.held.insert(*page, 0..0);
            }
            Ask::Hold { page, strips } => {
                self.held.insert(*page, strips.clone());
                self.drawn
                    .retain(|(of, strip), _| of != page || strips.contains(strip));
            }
            Ask::Close { page } => {
                self.held.remove(page);
                self.laid.remove(page);
                self.drawn.retain(|(of, _), _| of != page);
            }
            Ask::Resize { .. } | Ask::Act { .. } => {}
        }
    }
}

#[derive(Default)]
struct State {
    inbox: Inbox,
    /// The pages of the questions not answered yet, and since when the worker is at the first.
    open: VecDeque<u64>,
    since: Option<Instant>,
    ended: bool,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    /// A question was asked or answered, or it is over.
    changed: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Notes the end, once.
    fn lose(&self, slow: bool) {
        let mut state = self.lock();
        if !state.ended {
            state.ended = true;
            let over = state.open.front().copied();
            state.inbox.lost = Some(Lost { over, slow });
        }
        drop(state);
        self.changed.notify_all();
    }

    /// Waits until the worker has taken too long, and says so; or until it is over.
    fn is_slow(&self, patience: Duration) -> bool {
        let mut state = self.lock();
        loop {
            if state.ended {
                return false;
            }
            let left = state
                .since
                .map(|since| patience.saturating_sub(since.elapsed()));
            state = match left {
                Some(Duration::ZERO) => return true,
                Some(left) => {
                    let waited = self.changed.wait_timeout(state, left);
                    waited.unwrap_or_else(PoisonError::into_inner).0
                }
                None => {
                    let waited = self.changed.wait(state);
                    waited.unwrap_or_else(PoisonError::into_inner)
                }
            };
        }
    }
}

fn end(child: &Mutex<Child>) {
    let mut child = child.lock().unwrap_or_else(PoisonError::into_inner);
    // Either may have happened already.
    let _ = child.kill();
    let _ = child.wait();
}

/// A running worker. Dropping it kills the process.
pub struct Worker {
    asks: mpsc::Sender<Ask>,
    child: Arc<Mutex<Child>>,
    shared: Arc<Shared>,
}

impl Worker {
    /// Starts `program --page-worker`. `waker` wakes the window when there is something to take.
    ///
    /// # Errors
    /// When the process cannot be started.
    pub fn start(program: &Path, patience: Duration, waker: Option<Waker>) -> io::Result<Self> {
        let mut command = command(program, "--page-worker", &FONT_VARIABLES);
        command.stdin(Stdio::piped()).stdout(Stdio::piped());
        let mut child = command.spawn()?;
        let (Some(input), Some(output)) = (child.stdin.take(), child.stdout.take()) else {
            return Err(io::ErrorKind::BrokenPipe.into());
        };
        let child = Arc::new(Mutex::new(child));
        let shared = Arc::<Shared>::default();
        let hears = Arc::clone(&shared);
        let running = Arc::clone(&child);
        std::thread::spawn(move || {
            let mut output = BufReader::new(output);
            let wake = || {
                if let Some(waker) = &waker {
                    waker();
                }
            };
            while let Ok(said) = Said::receive(&mut output) {
                let mut state = hears.lock();
                if matches!(said, Said::Done) {
                    // An answer to nothing: this is no worker of the app's.
                    if state.open.pop_front().is_none() {
                        break;
                    }
                    state.since = (!state.open.is_empty()).then(Instant::now);
                    drop(state);
                    hears.changed.notify_all();
                    continue;
                }
                let was_empty = state.inbox.is_empty();
                state.inbox.put(said);
                let wakes = was_empty && !state.inbox.is_empty();
                drop(state);
                if wakes {
                    wake();
                }
            }
            hears.lose(false);
            end(&running);
            wake();
        });
        let watched = Arc::clone(&shared);
        let running = Arc::clone(&child);
        std::thread::spawn(move || {
            if watched.is_slow(patience) {
                watched.lose(true);
                end(&running);
            }
        });
        // Writing is a thread of its own, so that a worker that does not read holds up nobody. It
        // ends when the worker is killed or the questions end.
        let (asks, asked) = mpsc::channel::<Ask>();
        std::thread::spawn(move || {
            let mut input = BufWriter::new(input);
            while let Ok(ask) = asked.recv() {
                if ask.send(&mut input).is_err() {
                    break;
                }
            }
        });
        Ok(Self {
            asks,
            child,
            shared,
        })
    }

    pub fn ask(&self, ask: Ask) {
        let mut state = self.shared.lock();
        if state.ended {
            return;
        }
        state.inbox.asked(&ask);
        state.open.push_back(ask.page());
        state.since.get_or_insert_with(Instant::now);
        drop(state);
        self.shared.changed.notify_all();
        // A worker that is gone says so itself.
        let _ = self.asks.send(ask);
    }

    /// What it said since the last time, and whether it is gone.
    #[must_use]
    pub fn take(&self) -> (Vec<Said>, Option<Lost>) {
        let mut state = self.shared.lock();
        let inbox = &mut state.inbox;
        let laid = std::mem::take(&mut inbox.laid).into_values();
        let mut said: Vec<Said> = laid.collect();
        said.extend(std::mem::take(&mut inbox.drawn).into_values());
        said.append(&mut inbox.told);
        (said, inbox.lost.take())
    }

    /// The process, for a test to see that it ends.
    #[must_use]
    pub fn id(&self) -> u32 {
        let child = self.child.lock().unwrap_or_else(PoisonError::into_inner);
        child.id()
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        let mut state = self.shared.lock();
        state.ended = true;
        state.inbox = Inbox::default();
        drop(state);
        self.shared.changed.notify_all();
        end(&self.child);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drawn(page: u64, strip: u32, shade: u8) -> Said {
        Said::Drawn {
            page,
            strip,
            size: (1, 1),
            rgba: vec![shade; 4],
        }
    }

    #[test]
    fn only_the_newest_of_what_is_wanted_is_kept() {
        let mut inbox = Inbox::default();
        inbox.asked(&Ask::Hold {
            page: 1,
            strips: 0..2,
        });
        for said in [
            drawn(1, 0, 1),
            drawn(1, 0, 2),
            drawn(1, 1, 3),
            drawn(1, 5, 4),
            drawn(2, 0, 5),
        ] {
            inbox.put(said);
        }
        let kept: Vec<Said> = inbox.drawn.values().cloned().collect();
        assert_eq!(kept, [drawn(1, 0, 2), drawn(1, 1, 3)]);
        inbox.asked(&Ask::Hold {
            page: 1,
            strips: 1..3,
        });
        assert_eq!(inbox.drawn.len(), 1);
        inbox.asked(&Ask::Close { page: 1 });
        assert!(inbox.is_empty());
    }

    #[test]
    fn the_page_the_worker_was_busy_with_is_named() {
        let shared = Shared::default();
        shared.lock().open.extend([7, 8]);
        shared.lose(false);
        shared.lose(true);
        let lost = Lost {
            over: Some(7),
            slow: false,
        };
        assert_eq!(shared.lock().inbox.lost, Some(lost));
    }
}

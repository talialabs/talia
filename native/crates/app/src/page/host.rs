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

use talia_native_page::Told;

use super::wire::{Ask, Said};
use crate::pdf::host::command;

/// How long the worker may be busy without a word.
pub const PATIENCE: Duration = Duration::from_secs(10);

/// What a system needs to find the person's fonts.
pub(crate) const FONT_VARIABLES: [&str; 6] = [
    "HOME",
    "FONTCONFIG_FILE",
    "FONTCONFIG_PATH",
    "XDG_CONFIG_HOME",
    "XDG_DATA_DIRS",
    "XDG_DATA_HOME",
];

/// So many wishes of pages are kept until the app looks, and so many bytes of what they say.
const MOST_TOLD: usize = 1_000;
const MOST_WORDS: usize = 32 * 1024 * 1024;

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
    /// What pages lack. It is said before a page's size, and the app hears it before.
    lacks: Vec<Said>,
    laid: BTreeMap<u64, Said>,
    drawn: BTreeMap<(u64, u32), Said>,
    /// Wishes and refusals, in their order.
    told: Vec<Said>,
    /// How long the wishes among them are.
    words: usize,
    /// The strips each page is asked for; no others are kept.
    held: BTreeMap<u64, Range<u32>>,
    lost: Option<Lost>,
}

impl Inbox {
    fn is_empty(&self) -> bool {
        self.lacks.is_empty()
            && self.laid.is_empty()
            && self.drawn.is_empty()
            && self.told.is_empty()
            && self.lost.is_none()
    }

    fn put(&mut self, said: Said) {
        match &said {
            Said::Done | Said::At { .. } | Said::Rest => {}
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
            Said::Told { told, .. } => {
                let words = self.words + length(told);
                if self.told.len() < MOST_TOLD && words <= MOST_WORDS {
                    self.words = words;
                    self.told.push(said);
                }
            }
            // It comes once.
            Said::Lacks { page, .. } => {
                if self.held.contains_key(page) {
                    self.lacks.push(said);
                }
            }
            // Never left out: the page would be waited for without end. It comes once.
            Said::Refused { page, .. } | Said::Wants { page, .. } => {
                if self.held.remove(page).is_some() {
                    self.told.push(said);
                }
            }
        }
    }

    fn take(&mut self) -> Vec<Said> {
        let mut said = std::mem::take(&mut self.lacks);
        said.extend(std::mem::take(&mut self.laid).into_values());
        said.extend(std::mem::take(&mut self.drawn).into_values());
        said.append(&mut self.told);
        self.words = 0;
        said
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

fn length(told: &Told) -> usize {
    match told {
        Told::Cursor(words) | Told::Link(words) | Told::Copy(words) => words.len(),
        Told::Hint(words) => words.as_ref().map_or(0, String::len),
        Told::Paste | Told::Typing(_) | Told::Keys(_) | Told::Found(_) => 0,
    }
}

#[derive(Default)]
struct State {
    inbox: Inbox,
    /// The pages of the questions not answered yet.
    open: VecDeque<u64>,
    /// The page the worker says it is busy with.
    at: Option<u64>,
    /// When it last said something, or was asked while it rested. None: it has nothing to do.
    since: Option<Instant>,
    ended: bool,
}

impl State {
    /// Follows what the worker says. False when it answers what nobody asked: that is no worker
    /// of the app's.
    fn hear(&mut self, said: Said, now: Instant) -> bool {
        match said {
            Said::Done => {
                if self.open.pop_front().is_none() {
                    return false;
                }
            }
            Said::At { page } => self.at = Some(page),
            Said::Rest => self.at = None,
            said => self.inbox.put(said),
        }
        let is_busy = self.at.is_some() || !self.open.is_empty();
        self.since = is_busy.then_some(now);
        true
    }

    /// The page the worker is busy with, if it is with one.
    fn over(&self) -> Option<u64> {
        self.at.or_else(|| self.open.front().copied())
    }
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
            let over = state.over();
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
                let was_empty = state.inbox.is_empty();
                let was_resting = state.since.is_none();
                if !state.hear(said, Instant::now()) {
                    break;
                }
                let wakes = was_empty && !state.inbox.is_empty();
                let begins = was_resting && state.since.is_some();
                drop(state);
                if begins {
                    hears.changed.notify_all();
                }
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
        (inbox.take(), inbox.lost.take())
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
    fn what_a_page_lacks_is_heard_before_its_size() {
        let mut inbox = Inbox::default();
        inbox.asked(&Ask::Hold {
            page: 1,
            strips: 0..2,
        });
        let lacks = Said::Lacks {
            page: 1,
            why: "it needs a video".to_owned(),
        };
        let laid = Said::Laid {
            page: 1,
            size: (1, 1),
            scrollers: Vec::new(),
        };
        inbox.put(lacks.clone());
        inbox.put(laid.clone());
        assert_eq!(inbox.take(), [lacks, laid]);
        assert!(inbox.is_empty());
    }

    #[test]
    fn a_refusal_is_kept_after_any_number_of_wishes() {
        let mut inbox = Inbox::default();
        inbox.asked(&Ask::Hold {
            page: 1,
            strips: 0..2,
        });
        let copy = |long: usize| Said::Told {
            page: 1,
            told: Told::Copy("x".repeat(long)),
        };
        inbox.put(copy(MOST_WORDS));
        inbox.put(copy(1));
        assert_eq!(inbox.told.len(), 1);
        for _ in 0..MOST_TOLD {
            inbox.put(copy(0));
        }
        let refused = Said::Refused {
            page: 1,
            why: String::new(),
        };
        inbox.put(refused.clone());
        inbox.put(refused.clone());
        assert_eq!(inbox.told.len(), MOST_TOLD + 1);
        assert_eq!(inbox.told.last(), Some(&refused));
    }

    #[test]
    fn a_page_that_works_by_itself_is_on_the_clock() {
        let mut state = State::default();
        let now = Instant::now();
        assert!(state.hear(Said::At { page: 3 }, now));
        assert_eq!((state.over(), state.since), (Some(3), Some(now)));
        // A question that waits meanwhile is not what takes long.
        state.open.push_back(4);
        assert_eq!(state.over(), Some(3));
        assert!(state.hear(Said::At { page: 4 }, now));
        assert!(state.hear(Said::Done, now));
        assert_eq!((state.over(), state.since), (Some(4), Some(now)));
        assert!(state.hear(Said::Rest, now));
        assert_eq!((state.over(), state.since), (None, None));
        assert!(!state.hear(Said::Done, now), "nothing was asked");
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

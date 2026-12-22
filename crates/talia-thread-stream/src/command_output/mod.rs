//! Live output of running commands (`CommandOutputHub.ts`). It bypasses the
//! event log: an open row gets the tail, then what is appended, then the stored
//! output.

mod line;
mod screen;
mod sgr;
mod stored;
mod stream;
mod tables;
mod tail;
mod unicode;

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use indexmap::IndexMap;
use serde::Serialize;
use talia_model::{ThreadId, TurnItem, TurnItemId};
use talia_rules::WorkStatus as _;
use tokio::sync::Notify;

pub use screen::{Screen, TAIL_UNITS, normalize};
pub use stream::SubscribeCommandOutput;

use unicode::units;

/// Raw text a viewer may accumulate before it is sent the tail instead.
const MAX_APPEND_UNITS: usize = 16 * 1024;
/// Beyond these, the command written to least recently goes.
const MAX_LIVE: usize = 64;
/// Kept for settlements that come without output.
const MAX_FINISHED: usize = 16;

type Key = (ThreadId, TurnItemId);

/// One frame of `orchestration.subscribeCommandOutput`.
#[derive(Debug, Serialize)]
struct Frame {
    kind: &'static str,
    text: String,
    truncated: bool,
    running: bool,
}

/// What one viewer has not been sent.
struct Viewer {
    append: String,
    append_units: usize,
    /// The next frame is the whole tail.
    replace: bool,
    /// `replace` because the viewer fell behind.
    overflowed: bool,
    wake: Arc<Notify>,
}

impl Viewer {
    fn drop_append(&mut self) {
        self.append.clear();
        self.append_units = 0;
    }
}

#[derive(Default)]
struct State {
    /// In the order they were last written to.
    tails: IndexMap<Key, Screen>,
    finished: IndexMap<Key, Screen>,
    viewers: HashMap<Key, HashMap<u64, Viewer>>,
    next_viewer: u64,
}

/// Puts `value` last and returns the key that had to go for it.
fn set_bounded(
    map: &mut IndexMap<Key, Screen>,
    key: Key,
    value: Screen,
    max: usize,
) -> Option<Key> {
    map.shift_remove(&key);
    map.insert(key, value);
    if map.len() <= max {
        return None;
    }
    map.shift_remove_index(0).map(|(key, _)| key)
}

/// The tails of the commands that run.
#[derive(Default)]
pub struct CommandOutputHub {
    state: Mutex<State>,
}

impl CommandOutputHub {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The row with what the command has printed so far. A running command row
    /// stores its output at most once.
    pub fn live_output(&self, mut item: TurnItem) -> TurnItem {
        if let TurnItem::CommandExecution(command) = &mut item
            && command.status.is_work_active()
        {
            let key = (command.thread_id.clone(), command.id.clone());
            let state = self.state();
            if let Some(tail) = state.tails.get(&key).or_else(|| state.finished.get(&key)) {
                command.output = Some(Some(tail.format().0));
            }
        }
        item
    }

    fn view(self: &Arc<Self>, key: Key) -> View {
        let wake = Arc::new(Notify::new());
        let mut state = self.state();
        state.next_viewer += 1;
        let id = state.next_viewer;
        let viewer = Viewer {
            append: String::new(),
            append_units: 0,
            replace: true,
            overflowed: false,
            wake: Arc::clone(&wake),
        };
        state
            .viewers
            .entry(key.clone())
            .or_default()
            .insert(id, viewer);
        View {
            hub: Arc::clone(self),
            key,
            id,
            wake,
        }
    }
}

impl talia_kernel::CommandOutput for CommandOutputHub {
    fn append(&self, thread_id: &ThreadId, item_id: &TurnItemId, chunk: &str, replace: bool) {
        if chunk.is_empty() {
            return;
        }
        let key = (thread_id.clone(), item_id.clone());
        let mut state = self.state();
        let state = &mut *state;
        let previous = state.tails.shift_remove(&key);
        let mut tail = previous.filter(|_| !replace).unwrap_or_default();
        tail.append(chunk);
        if let Some(oldest) = set_bounded(&mut state.tails, key.clone(), tail, MAX_LIVE) {
            // Eviction invalidates viewers' state; they resync on their next
            // frame.
            for viewer in state.viewers.get_mut(&oldest).into_iter().flatten() {
                viewer.1.replace = true;
                viewer.1.drop_append();
            }
        }
        for viewer in state.viewers.get_mut(&key).into_iter().flatten() {
            let viewer = viewer.1;
            if replace {
                viewer.replace = true;
                viewer.overflowed = false;
                viewer.drop_append();
            } else if !viewer.replace {
                viewer.append.push_str(chunk);
                viewer.append_units += units(chunk);
                if viewer.append_units > MAX_APPEND_UNITS {
                    viewer.replace = true;
                    viewer.overflowed = true;
                    viewer.drop_append();
                }
            }
            viewer.wake.notify_one();
        }
    }

    fn finish(&self, thread_id: &ThreadId, item_id: &TurnItemId) {
        let key = (thread_id.clone(), item_id.clone());
        let mut state = self.state();
        if let Some(tail) = state.tails.shift_remove(&key) {
            set_bounded(&mut state.finished, key, tail, MAX_FINISHED);
        }
    }
}

/// One subscription's place in the hub.
struct View {
    hub: Arc<CommandOutputHub>,
    key: Key,
    id: u64,
    /// Holds at most one wake, however many come.
    wake: Arc<Notify>,
}

/// What a frame is made of.
enum Next {
    Frame(Frame),
    /// The viewer fell behind: the whole tail, and then a longer wait.
    CaughtUp(Frame),
}

impl View {
    /// The row changed: send all of it again.
    fn changed(&self) {
        let mut state = self.hub.state();
        let viewers = state.viewers.get_mut(&self.key);
        if let Some(viewer) = viewers.and_then(|viewers| viewers.get_mut(&self.id)) {
            viewer.replace = true;
        }
        self.wake.notify_one();
    }

    /// The last frame: the stored output, or the tail if it was stored without.
    fn settled(&self, stored: Option<&str>) -> Frame {
        let state = self.hub.state();
        let tail = state.tails.get(&self.key);
        let tail = tail.or_else(|| state.finished.get(&self.key));
        let (text, truncated) = match (stored, tail) {
            (None, Some(tail)) => tail.format(),
            _ => stored::persisted(stored),
        };
        Frame {
            kind: "replace",
            text,
            truncated,
            running: false,
        }
    }

    /// The next frame of a running command. `snapshot` is the output of the
    /// stored row, for agents that only report it there.
    fn running(&self, snapshot: Option<&str>) -> Next {
        let mut state = self.hub.state();
        let state = &mut *state;
        let tail = state.tails.get(&self.key);
        let tail = tail.or_else(|| state.finished.get(&self.key));
        let viewers = state.viewers.get_mut(&self.key);
        let viewer = viewers.and_then(|viewers| viewers.get_mut(&self.id));
        let frame = |kind, text, truncated| Frame {
            kind,
            text,
            truncated,
            running: true,
        };
        let Some(viewer) = viewer else {
            return Next::Frame(frame("append", String::new(), false));
        };
        let text = std::mem::take(&mut viewer.append);
        viewer.append_units = 0;
        match tail {
            Some(tail) if !viewer.replace => Next::Frame(frame("append", text, tail.truncated())),
            tail => {
                let overflowed = std::mem::take(&mut viewer.overflowed);
                viewer.replace = false;
                // The terminal state goes along, so that the client applies
                // later appends as the server does.
                let replace = match tail {
                    Some(tail) => frame("replace", tail.resume_text(), tail.truncated()),
                    None => {
                        let (text, truncated) = stored::persisted(snapshot);
                        frame("replace", text, truncated)
                    }
                };
                if overflowed {
                    Next::CaughtUp(replace)
                } else {
                    Next::Frame(replace)
                }
            }
        }
    }
}

impl Drop for View {
    fn drop(&mut self) {
        let mut state = self.hub.state();
        if let Some(viewers) = state.viewers.get_mut(&self.key) {
            viewers.remove(&self.id);
            if viewers.is_empty() {
                state.viewers.remove(&self.key);
            }
        }
    }
}

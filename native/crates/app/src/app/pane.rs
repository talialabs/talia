//! What there is once for each thread on the screen. [`Main`] is read and written as if these were
//! its own fields: they are those of the pane that is worked for, which is the one with the
//! keyboard unless something says otherwise.

use std::cell::Cell;

use talia_native_client::threads::visit::Visits;
use talia_native_client::vcs::Changes;

use super::*;

pub struct Pane {
    /// The thread the user chose. The view follows a moment later.
    pub(super) selected: Option<String>,
    pub rows: Vec<Entry>,
    /// Another one whenever `rows` is.
    pub revision: u64,
    /// Folds and tool calls the user has opened, by the key of the row.
    pub open: HashSet<String>,
    pub draft: TextEdit,
    pub notice: Option<String>,
    /// What was done on the card of an approval that waits, by request.
    pub(super) cards: HashMap<String, Card>,
    /// The request whose question the message field answers now.
    pub(super) asking: Option<Asking>,
    /// When a chosen answer goes on to the next question.
    pub(super) advance_at: Option<Millis>,
    /// The status of the thread's folder.
    pub(super) checkout: Option<commits::Checkout>,
    /// How far the thread's folder is, while a new worktree is made and set up.
    pub(super) setup: Option<threads::setup::Watch>,
    /// What the server has been told of the thread having been looked at.
    pub(super) visits: Visits,
    /// Items whose output is asked for because open details show it.
    pub(super) followed: HashSet<String>,
    pub conversation: conversation::State,
    pub quotes: quotes::State,
    pub turns: turns::State,
    /// The browser tab its panel shows, and the device.
    pub page: browser::Shown,
    pub device: devices::Shown,
}

impl Default for Pane {
    fn default() -> Self {
        Self {
            selected: None,
            rows: Vec::new(),
            revision: 0,
            open: HashSet::new(),
            draft: TextEdit::new(""),
            notice: None,
            cards: HashMap::new(),
            asking: None,
            advance_at: None,
            checkout: None,
            setup: None,
            visits: Visits::default(),
            followed: HashSet::new(),
            conversation: conversation::State::default(),
            quotes: quotes::State::default(),
            turns: turns::State::default(),
            page: browser::Shown::default(),
            device: devices::Shown::default(),
        }
    }
}

pub(super) struct Panes {
    /// Never empty.
    all: Vec<Pane>,
    /// The one that is worked for.
    at: Cell<usize>,
}

impl Default for Panes {
    fn default() -> Self {
        Self {
            all: vec![Pane::default()],
            at: Cell::new(0),
        }
    }
}

impl std::ops::Deref for Main {
    type Target = Pane;

    fn deref(&self) -> &Pane {
        &self.panes.all[self.panes.at.get()]
    }
}

impl std::ops::DerefMut for Main {
    fn deref_mut(&mut self) -> &mut Pane {
        &mut self.panes.all[self.panes.at.get()]
    }
}

impl Main {
    /// What the server has sent of the pane's thread.
    pub(super) fn own_thread(&self) -> Option<&Arc<ThreadView>> {
        let thread = self.view.thread.as_ref()?;
        (Some(&thread.id) == self.selected.as_ref()).then_some(thread)
    }

    /// The changes in its folder.
    pub(crate) fn own_changes(&self) -> Option<&Changes> {
        self.view.changes.as_ref()
    }

    /// What its open rows have asked for, by item.
    pub(crate) fn own_details(&self) -> &HashMap<String, Arc<Detail>> {
        &self.view.details
    }
}

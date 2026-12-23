//! Stacks in the list of pull requests: which are unfolded, and what opens from the end of a row:
//! the layers of its stack, its checks, what its size is made of, and the menu of its number.

use std::collections::{HashMap, HashSet};

use rune::{PointerPress, WakeKey};
use serde_json::Value;
use talia_native_client::Call;
use talia_native_client::commits::pulls::{self, Check, Detail};
use talia_native_client::issues;
use talia_native_client::pull_breakdown::{BREAKDOWN, Breakdown};
use talia_native_client::pull_list::Entry;
use talia_native_client::pull_list_stack::{self, Doubt, key_of};
use talia_native_client::pull_stack::Stack;
use talia_native_client::time::Millis;

use super::Main;
use super::pages::Page;
use super::pulls::Dropdown;
use super::rest::Rest;

/// The wake of the waits of the card over a size.
pub(crate) const WAKE: WakeKey = WakeKey::new(196);
/// How long what a size is made of is not asked for again (the web app's).
const BREAKDOWN_FRESH: Millis = 60_000;

/// The row whose layers or checks are open.
#[derive(Clone, Debug)]
pub struct About {
    /// The key of what was pressed: a folded stack shows the checks of one of its layers.
    pub anchor: String,
    pub entry: Entry,
}

/// The size the pointer is on.
#[derive(Clone, Debug)]
pub struct Sized {
    /// The key of the element that says it.
    pub anchor: String,
    /// The pull request, or the layers of a folded stack.
    pub entries: Vec<Entry>,
    /// It is of a folded stack, whose layers are told apart.
    pub stack: bool,
}

/// The menu of a row's number.
#[derive(Clone, Debug)]
pub struct NumberMenu {
    pub entry: Entry,
    pub at: PointerPress,
}

/// What was read of one pull request. An answer stays while it is asked for again.
#[derive(Debug)]
pub struct Read<T> {
    /// Which asking is the newest.
    asked: u64,
    pub data: Option<T>,
    pub loading: bool,
    pub error: Option<String>,
    /// When `data` was answered.
    pub at: Millis,
}

impl<T> Default for Read<T> {
    fn default() -> Self {
        Self {
            asked: 0,
            data: None,
            loading: false,
            error: None,
            at: 0,
        }
    }
}

type Reads<T> = HashMap<String, Read<T>>;

#[derive(Default)]
pub struct State {
    unfolded: HashSet<String>,
    /// The stack that has the pull request beside the list.
    held: Option<String>,
    about: Option<About>,
    every_check: bool,
    asked: u64,
    /// By [`Entry::key`]; nothing inside where the pull request is in no stack any more.
    layers: Reads<Option<Stack>>,
    checks: Reads<Vec<Check>>,
    /// Nothing inside where the host cannot tell.
    breakdowns: Reads<Option<Breakdown>>,
    sized: Option<Sized>,
    size_card: Rest,
    number_menu: Option<NumberMenu>,
}

impl State {
    /// Whether the rows of this stack are shown.
    #[must_use]
    pub fn is_open(&self, stack: &str) -> bool {
        self.unfolded.contains(stack)
    }

    #[must_use]
    pub fn about(&self) -> Option<&About> {
        self.about.as_ref()
    }

    /// Whether the checks that are over are shown beside those that are not.
    #[must_use]
    pub fn every_check(&self) -> bool {
        self.every_check
    }

    #[must_use]
    pub fn layers(&self, entry: &Entry) -> Option<&Read<Option<Stack>>> {
        self.layers.get(&entry.key())
    }

    #[must_use]
    pub fn checks(&self, entry: &Entry) -> Option<&Read<Vec<Check>>> {
        self.checks.get(&entry.key())
    }

    #[must_use]
    pub fn breakdown(&self, entry: &Entry) -> Option<&Read<Option<Breakdown>>> {
        self.breakdowns.get(&entry.key())
    }

    /// The size whose card is open.
    #[must_use]
    pub fn sized(&self) -> Option<&Sized> {
        let anchor = self.size_card.shown()?;
        self.sized.as_ref().filter(|sized| sized.anchor == anchor)
    }

    #[must_use]
    pub fn number_menu(&self) -> Option<&NumberMenu> {
        self.number_menu.as_ref()
    }
}

impl Main {
    /// The pointer came onto a size. Returns when to look again.
    pub fn point_at_pull_size(&mut self, sized: Sized, now: Millis) -> Option<Millis> {
        // Of one pull request it is asked before the card opens; of a stack, which is of many,
        // when it does.
        if !sized.stack {
            self.read_pull_breakdowns(&sized.entries, now);
        }
        let stacks = &mut self.pulls.stacks;
        let due = stacks.size_card.point(&sized.anchor, now);
        stacks.sized = Some(sized);
        if due.is_none() {
            self.opened_pull_size(now);
        }
        due
    }

    /// The pointer came into the open card, which stays.
    pub fn point_at_pull_size_card(&mut self) {
        self.pulls.stacks.size_card.stay();
    }

    /// The pointer left a size, or its card. Returns when to look again.
    pub fn leave_pull_size(&mut self, anchor: &str, now: Millis) -> Option<Millis> {
        self.pulls.stacks.size_card.leave(anchor, now)
    }

    fn close_pull_size(&mut self) {
        let now = self.time_noted();
        self.pulls.stacks.size_card.close(now);
    }

    /// Opens or closes the card whose wait is over. Returns whether it did, and when to look again.
    pub fn pull_size_tick(&mut self, now: Millis) -> (bool, Option<Millis>) {
        let shows = self.page() == Some(Page::Pulls);
        let stacks = &mut self.pulls.stacks;
        // Nothing says that the pointer left a page that is gone.
        if !shows && (stacks.number_menu.take().is_some() || stacks.size_card.shown().is_some()) {
            stacks.size_card.close(now);
            return (true, None);
        }
        let card = &mut stacks.size_card;
        let (turned, due) = card.tick(now);
        if turned {
            self.opened_pull_size(now);
        }
        (turned, due)
    }

    fn opened_pull_size(&mut self, now: Millis) {
        let sized = self.pulls.stacks.sized().filter(|sized| sized.stack);
        if let Some(entries) = sized.map(|sized| sized.entries.clone()) {
            self.read_pull_breakdowns(&entries, now);
        }
    }

    fn read_pull_breakdowns(&mut self, entries: &[Entry], now: Millis) {
        for entry in entries {
            let known = self.pulls.stacks.breakdown(entry).is_some_and(|read| {
                read.loading || (read.error.is_none() && now - read.at < BREAKDOWN_FRESH)
            });
            if known || entry.additions + entry.deletions == 0 {
                continue;
            }
            self.read_of_row(
                entry,
                Call::read(BREAKDOWN, reference(entry)),
                |stacks| &mut stacks.breakdowns,
                serde_json::from_value::<Option<Breakdown>>,
            );
        }
    }

    pub fn open_pull_number_menu(&mut self, entry: &Entry, at: PointerPress) {
        self.close_pull_size();
        self.close_pull_menu();
        self.pulls.stacks.number_menu = Some(NumberMenu {
            entry: entry.clone(),
            at,
        });
    }

    pub fn close_pull_number_menu(&mut self) {
        self.pulls.stacks.number_menu = None;
    }

    /// What is shown of the stack of a row: its host's answer, and until there is one what the
    /// links of this server's threads keep.
    #[must_use]
    pub fn shown_pull_stack(&self, entry: &Entry) -> Option<(Stack, Option<Doubt>)> {
        let read = self.pulls.stacks.layers(entry);
        let threads = self.view.shell.threads.iter();
        let links = threads.flat_map(|thread| thread.pulls.iter());
        pull_list_stack::shown(
            read.and_then(|read| read.data.as_ref()),
            read.is_some_and(|read| read.error.is_some()),
            read.is_some_and(|read| read.loading),
            || pull_list_stack::saved(links, &entry.host, &entry.repository, entry.number),
        )
    }

    pub fn toggle_pull_stack(&mut self, stack: &str) {
        self.close_pull_size();
        let unfolded = &mut self.pulls.stacks.unfolded;
        if !unfolded.remove(stack) {
            unfolded.insert(stack.to_owned());
        }
    }

    pub fn toggle_every_check(&mut self) {
        let every = &mut self.pulls.stacks.every_check;
        *every = !*every;
    }

    /// Opens the layers or the checks of a row under what was pressed, or closes them.
    pub fn toggle_pull_row_menu(&mut self, menu: Dropdown, anchor: &str, entry: &Entry) {
        let open = self.pulls.menu == Some(menu) && { self.pulls.stacks.about() }
            .is_some_and(|about| about.anchor == anchor);
        self.close_pull_menu();
        self.close_pull_size();
        if open {
            return;
        }
        self.pulls.menu = Some(menu);
        self.pulls.stacks.every_check = false;
        self.pulls.stacks.about = Some(About {
            anchor: anchor.to_owned(),
            entry: entry.clone(),
        });
        if menu == Dropdown::Stack {
            self.read_pull_layers(entry);
        } else {
            self.read_pull_checks(entry);
        }
    }

    pub fn read_pull_layers(&mut self, entry: &Entry) {
        self.read_of_row(
            entry,
            Call::read(pulls::STACK, reference(entry)),
            |stacks| &mut stacks.layers,
            serde_json::from_value::<Option<Stack>>,
        );
    }

    fn read_pull_checks(&mut self, entry: &Entry) {
        let mut payload = reference(entry);
        payload["allowStale"] = false.into();
        self.read_of_row(
            entry,
            Call::read(pulls::DETAIL, payload),
            |stacks| &mut stacks.checks,
            |detail| serde_json::from_value::<Detail>(detail).map(|detail| detail.checks),
        );
    }

    fn read_of_row<T: 'static>(
        &mut self,
        entry: &Entry,
        call: Call,
        reads: fn(&mut State) -> &mut Reads<T>,
        parse: fn(Value) -> serde_json::Result<T>,
    ) {
        let stacks = &mut self.pulls.stacks;
        stacks.asked += 1;
        let number = stacks.asked;
        let key = entry.key();
        let read = reads(stacks).entry(key.clone()).or_default();
        read.asked = number;
        read.loading = true;
        read.error = None;
        self.call(call, move |main, answer| {
            let now = main.time_noted();
            let read = reads(&mut main.pulls.stacks).entry(key).or_default();
            if read.asked != number {
                return;
            }
            read.loading = false;
            let answer = answer
                .map_err(|refusal| issues::said(&refusal))
                .and_then(|value| parse(value).map_err(|error| error.to_string()));
            match answer {
                Ok(answer) => {
                    read.data = Some(answer);
                    read.at = now;
                }
                Err(error) => read.error = Some(error),
            }
        });
    }

    /// The layer of a stack is shown beside the list, in the place of the row it was asked from.
    pub fn select_pull_layer(&mut self, from: &Entry, number: u64) {
        self.close_pull_menu();
        let layer = Entry {
            number,
            ..from.clone()
        };
        self.select_pull(&layer);
    }

    /// The rows or the chosen one changed: the stack that has it unfolds once, and what a row
    /// that is gone had open closes.
    pub(super) fn follow_pull_rows(&mut self) {
        self.close_pull_size();
        if self.pulls.chosen().is_none() && self.pulls.stacks.about.is_none() {
            self.pulls.stacks.held = None;
            return;
        }
        let groups = self.pulls.groups();
        let mut rows = groups.iter().flat_map(|group| &group.entries);
        let chosen = self.pulls.chosen();
        let held = chosen.and_then(|chosen| key_of(rows.clone().find(|row| chosen.is(row))?));
        let gone = { self.pulls.stacks.about.as_ref() }
            .is_some_and(|about| !rows.any(|row| row.key() == about.entry.key()));
        if held != self.pulls.stacks.held {
            self.pulls.stacks.unfolded.extend(held.clone());
            self.pulls.stacks.held = held;
        }
        if gone {
            self.pulls.stacks.about = None;
            if matches!(self.pulls.menu, Some(Dropdown::Stack | Dropdown::Checks)) {
                self.pulls.menu = None;
            }
        }
    }
}

fn reference(entry: &Entry) -> Value {
    let host = Some(entry.host.as_str());
    pulls::reference(&entry.project_id, &entry.repository, entry.number, host)
}

//! A SQLite database of the File tab: its bytes, the table and the page that are shown.

use std::collections::HashMap;
use std::sync::Arc;

use talia_native_client::approval_text;
use talia_native_client::file_tools::sqlite::{
    Database, LARGE_BYTES, Limits, MAX_BYTES, Page, Refused, View,
};
use talia_native_client::first_run::loopback;

use super::Key;
use super::bytes::Unread;
use crate::app::{Main, PaneId, pull_sharing};
use crate::late::Told;

enum Got {
    Loading,
    Read(Box<Database>),
    Unread(Unread),
}

struct Held {
    number: u64,
    got: Got,
    /// The version of what it shows that was drawn.
    seen: u64,
    /// The pane in which the list of the tables is open.
    picking: Option<PaneId>,
    /// The table and page that were shown before this read.
    place: Option<(String, u64)>,
    /// A file over [`MAX_BYTES`] is read too.
    large: bool,
}

/// Puts its name in the place of each character that a screen would not draw.
fn name_the_undrawn(view: &mut View) {
    if let Some(Ok(tables)) = &mut view.tables {
        for table in Arc::make_mut(tables) {
            table.name = approval_text::named(&table.name);
        }
    }
    if let Some(Ok(page)) = &mut view.page {
        let all = |words: &[String]| words.iter().map(|one| approval_text::named(one)).collect();
        *page = Arc::new(Page {
            columns: all(&page.columns),
            rows: page.rows.iter().map(|row| all(row)).collect(),
            more: page.more,
        });
    }
}

const fn largest(large: bool) -> usize {
    if large { LARGE_BYTES } else { MAX_BYTES }
}

/// What the view draws.
pub(crate) enum Shown {
    Loading,
    Failed(Told),
    /// With `anyway` it is too large only until a person asks for it all the same.
    Refused {
        why: Refused,
        anyway: bool,
    },
    Open {
        view: View,
        picking: bool,
    },
}

#[derive(Default)]
pub(super) struct State {
    held: HashMap<Key, Held>,
    asked: u64,
}

impl State {
    pub(super) fn keys(&self) -> impl Iterator<Item = &Key> {
        self.held.keys()
    }

    /// Lets go of the databases that `shown` does not name: what runs for one stops, and its
    /// memory is free.
    pub(super) fn keep(&mut self, shown: impl Fn(&Key) -> bool) {
        self.held.retain(|key, _| shown(key));
    }

    /// See [`Unread::again`]; `opened` is the file that was opened again.
    pub(super) fn ask_again(&mut self, opened: Option<&Key>) {
        (self.held).retain(
            |key, held| !matches!(&held.got, Got::Unread(why) if why.again(opened == Some(key))),
        );
    }

    pub(super) fn size(&self, key: &Key) -> Option<u64> {
        match &self.held.get(key)?.got {
            Got::Read(database) => Some(database.view().size),
            _ => None,
        }
    }

    /// True when something was read since this was last asked.
    pub(super) fn arrived(&mut self) -> bool {
        let mut any = false;
        for held in self.held.values_mut() {
            if let Got::Read(database) = &held.got {
                let version = database.version();
                any |= version != held.seen;
                held.seen = version;
            }
        }
        any
    }
}

impl Main {
    /// Reads the database that is shown, as far as it is not here. A file of a message has no
    /// folder: its key is `("", id)`.
    pub(super) fn follow_sqlite(&mut self, key: &Key, changed: bool) {
        // Read again each time it is shown, and on Refresh: it may have changed since.
        if changed || !self.file_tools.databases.held.contains_key(key) {
            self.get_sqlite(key);
        }
    }

    fn get_sqlite(&mut self, key: &Key) {
        let databases = &mut self.file_tools.databases;
        databases.asked += 1;
        let number = databases.asked;
        // What was shown is shown again, also in another pane that has the file.
        let place = databases.held.get(key).and_then(|held| match &held.got {
            // While it is still being opened it has none of its own.
            Got::Read(database) => database.place().or_else(|| held.place.clone()),
            _ => held.place.clone(),
        });
        // As in the web app: a file of a message and one of this computer's have no limit to ask
        // about. Over SSH the address that was saved says that the server is elsewhere.
        let large = key.0.is_empty()
            || databases.held.get(key).is_some_and(|held| held.large)
            || loopback(pull_sharing::address(self));
        let databases = &mut self.file_tools.databases;
        let held = Held {
            number,
            got: Got::Loading,
            seen: 0,
            picking: None,
            place,
            large,
        };
        databases.held.insert(key.clone(), held);
        let of = key.clone();
        let asked = key.clone();
        let wanted = move |main: &Self| {
            let held = main.file_tools.databases.held.get(&asked);
            held.is_some_and(|held| held.number == number)
        };
        self.get_bytes(
            key,
            Some(largest(large)),
            wanted,
            move |main, bytes| match bytes {
                Ok(bytes) => main.open_sqlite(&of, number, bytes),
                Err(why) => main.keep_sqlite(&of, number, Got::Unread(why)),
            },
        );
    }

    fn open_sqlite(&mut self, key: &Key, number: u64, bytes: Arc<[u8]>) {
        // Nothing is read for a tab that is gone or has asked again.
        let held = self.file_tools.databases.held.get(key);
        if held.is_none_or(|held| held.number != number) {
            return;
        }
        let waker = self.file_tools.waker.clone();
        let waker = waker.map(|waker| Box::new(move || waker()) as Box<dyn Fn() + Send>);
        let place = held.and_then(|held| held.place.clone());
        let limits = Limits {
            largest: largest(held.is_some_and(|held| held.large)),
            ..Limits::default()
        };
        let database = Database::open(bytes, limits, waker, place);
        self.keep_sqlite(key, number, Got::Read(Box::new(database)));
    }

    fn keep_sqlite(&mut self, key: &Key, number: u64, got: Got) {
        let held = self.file_tools.databases.held.get_mut(key);
        if let Some(held) = held.filter(|held| held.number == number) {
            held.got = got;
            held.seen = 0;
        }
    }

    pub(crate) fn sqlite_shown(&self, key: &Key) -> Shown {
        let Some(held) = self.file_tools.databases.held.get(key) else {
            return Shown::Loading;
        };
        match &held.got {
            Got::Loading => Shown::Loading,
            Got::Unread(Unread::TooLarge) => Shown::Refused {
                why: Refused::TooLarge,
                anyway: !held.large,
            },
            Got::Unread(why) => {
                { self.unread_told("database", why) }.map_or(Shown::Loading, Shown::Failed)
            }
            Got::Read(database) => {
                let mut view = database.view();
                if self.judges_file(key) {
                    name_the_undrawn(&mut view);
                }
                Shown::Open {
                    view,
                    picking: held.picking == Some(self.pane()),
                }
            }
        }
    }

    /// Reads it anew, after it could not be loaded.
    pub(crate) fn sqlite_again(&mut self, key: &Key) {
        self.get_sqlite(key);
    }

    /// Reads a file that is over the limit all the same.
    pub(crate) fn sqlite_anyway(&mut self, key: &Key) {
        if let Some(held) = self.file_tools.databases.held.get_mut(key) {
            held.large = true;
            self.get_sqlite(key);
        }
    }

    pub(crate) fn pick_sqlite_tables(&mut self, key: &Key, open: bool) {
        let pane = self.pane();
        if let Some(held) = self.file_tools.databases.held.get_mut(key) {
            if open {
                held.picking = Some(pane);
            } else if held.picking == Some(pane) {
                held.picking = None;
            }
        }
    }

    pub(crate) fn show_sqlite(&mut self, key: &Key, table: usize, page: u64) {
        if let Some(held) = self.file_tools.databases.held.get_mut(key) {
            held.picking = None;
            if let Got::Read(database) = &held.got {
                database.show(table, page);
            }
        }
    }
}

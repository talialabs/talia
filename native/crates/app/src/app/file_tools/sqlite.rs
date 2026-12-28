//! A SQLite database of the File tab: its bytes, the table and the page that are shown.

use std::collections::HashMap;

use serde_json::json;
use talia_native_client::Call;
use talia_native_client::attached::{self, Source};
use talia_native_client::file_tools::sqlite::{Database, Limits, Refused, View};

use super::Key;
use crate::app::{Main, PaneId};

const UNREAD: &str = "This database could not be loaded.";

enum Got {
    Loading,
    Read(Box<Database>),
    Refused(Refused),
    Failed,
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
}

/// What the view draws.
pub(crate) enum Shown {
    Loading,
    Failed(&'static str),
    Refused(Refused),
    Open { view: View, picking: bool },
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
    /// Reads the database that is shown, as far as it is not here.
    pub(super) fn follow_sqlite(&mut self, key: &Key, changed: bool) {
        // Read again each time it is shown, and on Refresh: it may have changed since.
        if changed || !self.file_tools.databases.held.contains_key(key) {
            self.get_sqlite(key.clone());
        }
    }

    fn get_sqlite(&mut self, key: Key) {
        let databases = &mut self.file_tools.databases;
        databases.asked += 1;
        let number = databases.asked;
        // What was shown is shown again, also in another pane that has the file.
        let place = databases.held.get(&key).and_then(|held| match &held.got {
            // While it is still being opened it has none of its own.
            Got::Read(database) => database.place().or_else(|| held.place.clone()),
            _ => held.place.clone(),
        });
        let held = Held {
            number,
            got: Got::Loading,
            seen: 0,
            picking: None,
            place,
        };
        databases.held.insert(key.clone(), held);
        let resource = json!({"_tag": "draft-workspace-file", "cwd": key.0, "path": key.1,
            "disposition": "attachment"});
        let call = Call::read("assets.createUrl", json!({ "resource": resource }));
        self.call(call, move |main, answer| {
            let address = answer
                .as_ref()
                .ok()
                .and_then(|value| attached::address(value).map(str::to_owned));
            let Some(address) = address else {
                main.keep_sqlite(&key, number, Got::Failed);
                return;
            };
            main.get_file(
                Source::Path(address),
                |_| None,
                move |main, file| match file {
                    Ok(file) => main.open_sqlite(&key, number, file.bytes.to_vec()),
                    // An answer longer than the app reads is told as one that did not arrive.
                    Err(refusal) if refusal.text.contains("length limit") => {
                        main.keep_sqlite(&key, number, Got::Refused(Refused::TooLarge));
                    }
                    Err(_) => main.keep_sqlite(&key, number, Got::Failed),
                },
            );
        });
    }

    fn open_sqlite(&mut self, key: &Key, number: u64, bytes: Vec<u8>) {
        // Nothing is read for a tab that is gone or has asked again.
        let held = self.file_tools.databases.held.get(key);
        if held.is_none_or(|held| held.number != number) {
            return;
        }
        let waker = self.file_tools.waker.clone();
        let waker = waker.map(|waker| Box::new(move || waker()) as Box<dyn Fn() + Send>);
        let place = held.and_then(|held| held.place.clone());
        let database = Database::open(bytes, Limits::default(), waker, place);
        self.keep_sqlite(key, number, Got::Read(Box::new(database)));
    }

    fn keep_sqlite(&mut self, key: &Key, number: u64, got: Got) {
        let held = self.file_tools.databases.held.get_mut(key);
        if let Some(held) = held.filter(|held| held.number == number) {
            held.got = got;
            held.seen = 0;
        }
    }

    fn held_sqlite(&mut self, path: &str) -> Option<&mut Held> {
        let key = self.key_of(path)?;
        self.file_tools.databases.held.get_mut(&key)
    }

    pub(crate) fn sqlite_shown(&self, path: &str) -> Shown {
        let held = self
            .key_of(path)
            .and_then(|key| self.file_tools.databases.held.get(&key));
        let Some(held) = held else {
            return Shown::Loading;
        };
        match &held.got {
            Got::Loading => Shown::Loading,
            Got::Failed => Shown::Failed(UNREAD),
            Got::Refused(refused) => Shown::Refused(*refused),
            Got::Read(database) => Shown::Open {
                view: database.view(),
                picking: held.picking == Some(self.pane()),
            },
        }
    }

    /// Reads it anew, after it could not be loaded.
    pub(crate) fn sqlite_again(&mut self, path: &str) {
        if let Some(key) = self.key_of(path) {
            self.get_sqlite(key);
        }
    }

    pub(crate) fn pick_sqlite_tables(&mut self, path: &str, open: bool) {
        let pane = self.pane();
        if let Some(held) = self.held_sqlite(path) {
            if open {
                held.picking = Some(pane);
            } else if held.picking == Some(pane) {
                held.picking = None;
            }
        }
    }

    pub(crate) fn show_sqlite(&mut self, path: &str, table: usize, page: u64) {
        if let Some(held) = self.held_sqlite(path) {
            held.picking = None;
            if let Got::Read(database) = &held.got {
                database.show(table, page);
            }
        }
    }
}

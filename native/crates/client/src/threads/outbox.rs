//! Settle and snooze for a server that is not connected (the web app's `threadTriageOutbox.ts`):
//! the change is kept on this computer, shown at once and sent when the server's list is here again,
//! if the thread is still as it was seen. Nothing else waits like this: a message, a stop, an answer
//! or a deletion is refused while there is no connection.

use std::io;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::store::Store;
use crate::threads::actions;
use crate::unsent::aside;
use crate::unsent::server_folder;

/// What waits for the server.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Change {
    Settle,
    #[serde(rename_all = "camelCase")]
    Snooze {
        snoozed_until: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Settle,
    Snooze,
}

impl Change {
    /// The change a command makes, if it is one that may wait.
    #[must_use]
    pub fn of(command: &Value) -> Option<Self> {
        match command["type"].as_str()? {
            "thread.settle" => Some(Self::Settle),
            "thread.snooze" => Some(Self::Snooze {
                snoozed_until: command["snoozedUntil"].as_str()?.to_owned(),
            }),
            _ => None,
        }
    }

    /// The kind of waiting change a command takes back.
    #[must_use]
    pub fn cancelled_by(command: &Value) -> Option<Kind> {
        match command["type"].as_str()? {
            "thread.unsettle" => Some(Kind::Settle),
            "thread.unsnooze" => Some(Kind::Snooze),
            _ => None,
        }
    }

    #[must_use]
    pub fn kind(&self) -> Kind {
        match self {
            Self::Settle => Kind::Settle,
            Self::Snooze { .. } => Kind::Snooze,
        }
    }

    #[must_use]
    pub fn command(&self, command: &str, thread: &str) -> Value {
        match self {
            Self::Settle => actions::settle(command, thread),
            Self::Snooze { snoozed_until } => actions::snooze(command, thread, snoozed_until),
        }
    }
}

/// One change of one thread that waits.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Queued {
    pub thread: String,
    /// The id it is sent with, every time: the server does it once.
    pub command: String,
    pub change: Change,
    /// When it was asked for, as the server writes times.
    pub at: String,
    /// The thread as it was then ([`crate::shell::ThreadRow::seen`]).
    pub seen: String,
    /// It has been on the wire, so the server may have it.
    #[serde(default)]
    pub attempted: bool,
}

/// Keeps `new`, one change per thread. False when it is a snooze of a thread whose settle waits,
/// which a snooze cannot replace.
pub fn add(queue: &mut Vec<Queued>, mut new: Queued) -> bool {
    let kind = new.change.kind();
    let held = queue.iter().find(|one| one.thread == new.thread);
    if kind == Kind::Snooze && held.is_some_and(|one| one.change.kind() == Kind::Settle) {
        return false;
    }
    new.attempted = held.is_some_and(|one| one.change.kind() == kind && one.attempted);
    queue.retain(|one| one.thread != new.thread);
    queue.push(new);
    true
}

/// The file of one server's waiting changes.
#[derive(Clone)]
pub struct Shelf {
    store: Store,
    file: PathBuf,
}

impl Shelf {
    #[must_use]
    pub fn of(store: &Store, server: &str) -> Self {
        Self {
            store: store.clone(),
            file: server_folder(store, server).with_file_name("queued.json"),
        }
    }

    /// What waits, and whether a file stood there that is not the list, as a half-written one or
    /// one of a later version: it is moved to [`aside`], which nothing writes over.
    ///
    /// # Errors
    /// When the file is there and cannot be opened or moved. It is left as it is.
    pub fn read(&self) -> io::Result<(Vec<Queued>, bool)> {
        let _held = self.store.hold_choices()?;
        self.take_up()
    }

    fn take_up(&self) -> io::Result<(Vec<Queued>, bool)> {
        let bytes = match std::fs::read(&self.file) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Default::default()),
            Err(error) => return Err(error),
        };
        if let Ok(queue) = serde_json::from_slice(&bytes) {
            return Ok((queue, false));
        }
        std::fs::rename(&self.file, aside(&self.file)?)?;
        Ok((Vec::new(), true))
    }

    /// Changes the file's list, which another running app of this computer may change too.
    ///
    /// # Errors
    /// When the file cannot be opened or written.
    pub fn change(&self, change: impl FnOnce(&mut Vec<Queued>)) -> io::Result<Vec<Queued>> {
        let _held = self.store.hold_choices()?;
        let (mut queue, _) = self.take_up()?;
        let before = queue.clone();
        change(&mut queue);
        if queue == before {
            return Ok(queue);
        }
        if queue.is_empty() {
            std::fs::remove_file(&self.file)?;
            return Ok(queue);
        }
        if let Some(folder) = self.file.parent() {
            std::fs::create_dir_all(folder)?;
        }
        let new = self.file.with_extension("new");
        std::fs::write(&new, talia_json::stringify(&serde_json::to_value(&queue)?))?;
        std::fs::rename(new, &self.file)?;
        Ok(queue)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_unreadable_file_leaves_the_one_set_aside_before() {
        let folder = tempfile::tempdir().expect("a folder");
        let store = Store::new(folder.path().to_path_buf());
        let shelf = Shelf::of(&store, "reef");
        std::fs::create_dir_all(shelf.file.parent().expect("a folder")).expect("made");
        for half in [r#"[{"thr"#, r#"[{"cha"#] {
            std::fs::write(&shelf.file, half).expect("written");
            assert!(shelf.read().expect("read").1);
        }
        let kept = |name: &str| std::fs::read_to_string(shelf.file.with_file_name(name));
        assert_eq!(kept("queued.json.bad").expect("set aside"), r#"[{"thr"#);
        assert_eq!(kept("queued.json.2.bad").expect("set aside"), r#"[{"cha"#);
    }
}

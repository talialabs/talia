//! Histories on disk: written behind the output, one writer per terminal, and
//! read back when the terminal is opened again.

use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use talia_contracts_rpc::TerminalHistoryErrorOperation as Operation;
use tokio::sync::{Notify, watch};

use super::session::{Key, Session};
use super::{Inner, State, is_running};
use crate::error::TerminalError;
use crate::files;
use crate::history::{History, Update, neutralize};

/// How long output of a running shell is gathered before it is written.
const DEBOUNCE: Duration = Duration::from_millis(250);
/// What a client keeps of a history.
const CLIENT_BUFFER_BYTES: usize = 512 * 1024;

/// The task writing one terminal's history, while there is something to write.
#[derive(Debug)]
pub(super) struct Writer {
    next: Option<Write>,
    /// Ends the wait for more output.
    hurry: Arc<Notify>,
    /// Closes when the writer is gone.
    done: watch::Sender<()>,
}

#[derive(Debug, Default)]
struct Write {
    /// Without waiting, and the whole file.
    immediate: bool,
    /// The history of a session that is gone by now.
    left: Option<History>,
}

impl Inner {
    /// Writes a terminal's history a little later.
    pub(super) fn persist(self: &Arc<Self>, state: &mut State, key: &Key) {
        self.queue(state, key, false);
    }

    /// Writes all of a terminal's history now.
    pub(super) fn persist_now(self: &Arc<Self>, state: &mut State, key: &Key) {
        self.queue(state, key, true);
    }

    fn queue(self: &Arc<Self>, state: &mut State, key: &Key, immediate: bool) {
        let Some(session) = state.sessions.get(key) else {
            return;
        };
        let stopped = !is_running(session);
        let writer = state.writers.entry(key.clone()).or_insert_with(|| {
            let hurry = Arc::new(Notify::new());
            let writing = write(Arc::clone(self), key.clone(), Arc::clone(&hurry));
            self.tasks.spawn_on(writing, &self.runtime);
            Writer {
                next: None,
                hurry,
                done: watch::Sender::new(()),
            }
        });
        writer.next.get_or_insert_default().immediate |= immediate;
        if immediate || stopped {
            writer.hurry.notify_one();
        }
    }

    /// Waits until what was queued for the terminal is on disk.
    pub(super) async fn flush_history(&self, key: &Key) {
        let done = self.state().writers.get(key).map(|writer| {
            writer.hurry.notify_one();
            writer.done.subscribe()
        });
        if let Some(mut done) = done {
            // An error is the writer being gone.
            while done.changed().await.is_ok() {}
        }
    }

    async fn flush_where(&self, wanted: impl Fn(&Key) -> bool) {
        loop {
            let next = self.state().writers.keys().find(|k| wanted(k)).cloned();
            match next {
                Some(key) => self.flush_history(&key).await,
                None => return,
            }
        }
    }

    pub(super) async fn flush_all(&self) {
        self.flush_where(|_| true).await;
    }

    fn temporary(&self) -> PathBuf {
        let name = format!(".history-{}", self.env.uuids.v4());
        self.config.logs_dir.join(name)
    }

    /// The history a new session starts with: what is on disk, made safe for
    /// a new shell.
    pub(super) async fn load_history(
        self: &Arc<Self>,
        key: &Key,
    ) -> Result<History, TerminalError> {
        self.flush_history(key).await;
        let inner = Arc::clone(self);
        let read = key.clone();
        let inherited = blocking(move || Ok(inner.read_history(&read)))
            .await
            .unwrap_or_else(|cause| Err((Operation::Read, cause)))
            .map_err(|(operation, cause)| TerminalError::History {
                operation,
                thread_id: key.0.clone(),
                terminal_id: key.1.clone(),
                cause,
            })?;
        let lines = self.config.history_line_limit;
        let bytes = self.config.history_byte_limit;
        let safe = neutralize(&inherited, lines, bytes.min(CLIENT_BUFFER_BYTES));
        Ok(History::new(lines, &safe, bytes))
    }

    /// Reads the history file, moving it to its current name and cutting it
    /// to the limits.
    fn read_history(&self, key: &Key) -> Result<String, (Operation, io::Error)> {
        let folder = &self.config.logs_dir;
        let current = files::name(&key.0, &key.1);
        for name in files::names(&key.0, &key.1) {
            let migrating = name != current;
            let operation = if migrating {
                Operation::Migrate
            } else {
                Operation::Read
            };
            let failed = |cause| (operation, cause);
            let Some(source) = files::existing(folder, &name).map_err(failed)? else {
                continue;
            };
            let limit = self.config.history_byte_limit;
            let (raw, truncated) = files::read_tail(&source, limit).map_err(failed)?;
            let history = History::new(self.config.history_line_limit, &raw, limit);
            let capped = history.value();
            if migrating || truncated || capped != raw {
                let written = files::replace(&folder.join(&current), &self.temporary(), capped);
                match written {
                    Ok(()) => {}
                    Err(cause) if migrating => return Err((Operation::Migrate, cause)),
                    Err(error) => {
                        tracing::warn!(%error, "could not compact a terminal history");
                    }
                }
            }
            if migrating && let Err(error) = std::fs::remove_file(&source) {
                tracing::warn!(%error, "could not remove a legacy terminal history");
            }
            return Ok(capped.to_owned());
        }
        Ok(String::new())
    }

    pub(super) async fn delete_history(&self, key: &Key) {
        self.flush_history(key).await;
        let folder = self.config.logs_dir.clone();
        let names = files::names(&key.0, &key.1);
        let deleted = blocking(move || {
            for name in names {
                if let Some(path) = files::existing(&folder, &name)? {
                    std::fs::remove_file(path)?;
                }
            }
            Ok(())
        });
        if let Err(error) = deleted.await {
            tracing::warn!(%error, "could not delete a terminal history");
        }
    }

    pub(super) async fn delete_thread_history(&self, thread_id: &str) {
        self.flush_where(|key| key.0 == thread_id).await;
        let folder = self.config.logs_dir.clone();
        let thread_id = thread_id.to_owned();
        let deleted = blocking(move || {
            for entry in std::fs::read_dir(folder)?.flatten() {
                let name = entry.file_name();
                let name = name.to_str();
                if name.is_some_and(|name| files::belongs_to(name, &thread_id)) {
                    std::fs::remove_file(entry.path())?;
                }
            }
            Ok(())
        });
        match deleted.await {
            Err(error) if error.kind() != io::ErrorKind::NotFound => {
                tracing::warn!(%error, "could not delete a thread's terminal histories");
            }
            _ => {}
        }
    }

    /// What the next write of a writer is, or `None` once it has nothing left
    /// and is gone.
    fn take_write(&self, key: &Key) -> Option<Update> {
        let mut state = self.state();
        let State {
            writers, sessions, ..
        } = &mut *state;
        let write = writers.get_mut(key).and_then(|writer| writer.next.take());
        let update = write.and_then(|write| match write.left {
            Some(history) => Some(history.update(None)),
            None => {
                let session = sessions.get_mut(key)?;
                let previous = session.written.take().filter(|_| !write.immediate);
                Some(session.history.update(previous))
            }
        });
        if update.is_none() {
            writers.remove(key);
        }
        update
    }

    /// Whether the writer should gather more output before it writes.
    fn gathers(&self, key: &Key) -> bool {
        let state = self.state();
        let next = state.writers.get(key).and_then(|w| w.next.as_ref());
        next.is_some_and(|next| !next.immediate) && state.sessions.get(key).is_some_and(is_running)
    }
}

impl State {
    /// A session is about to go: its history goes to the writer that still
    /// has to write it.
    pub(super) fn leave_history(&mut self, key: &Key, session: &Session) {
        let writer = self.writers.get_mut(key);
        if let Some(next) = writer.and_then(|writer| writer.next.as_mut()) {
            next.left = Some(session.history.clone());
        }
    }
}

async fn write(inner: Arc<Inner>, key: Key, hurry: Arc<Notify>) {
    let name = files::name(&key.0, &key.1);
    loop {
        if inner.gathers(&key) {
            tokio::select! {
                () = hurry.notified() => {}
                () = inner.env.clock.sleep(DEBOUNCE) => {}
            }
        }
        let Some(update) = inner.take_write(&key) else {
            return;
        };
        let cursor = update.cursor;
        let written = if update.append && update.data.is_empty() {
            Ok(())
        } else {
            let folder = inner.config.logs_dir.clone();
            let path = folder.join(&name);
            blocking(move || {
                std::fs::create_dir_all(folder)?;
                if update.append {
                    files::append(&path, &update.data)
                } else {
                    std::fs::write(path, update.data)
                }
            })
            .await
        };
        match written {
            // A failed append may have written part: the next one writes all.
            Err(error) => tracing::warn!(%error, "could not write a terminal history"),
            Ok(()) => {
                if let Some(session) = inner.state().sessions.get_mut(&key) {
                    session.written = Some(cursor);
                }
            }
        }
    }
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> io::Result<T> {
    tokio::task::spawn_blocking(work)
        .await
        .unwrap_or_else(|error| Err(io::Error::other(error)))
}

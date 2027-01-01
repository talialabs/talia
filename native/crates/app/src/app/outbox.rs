//! Settle and snooze while the server is not connected: kept on this computer, shown at once, and
//! sent when the server's list is here again (the web app's `threadTriageOutbox.ts`). The rules of
//! what may wait are the client's ([`talia_native_client::threads::outbox`]).

use std::collections::HashSet;
use std::sync::Arc;

use serde_json::{Value, json};
use talia_native_client::connection::State as Connection;
use talia_native_client::shell::{ShellView, ThreadRow};
use talia_native_client::threads::outbox::{self, Change, Queued, Shelf};
use talia_native_client::time::{Millis, millis};
use talia_native_client::{Call, NOT_REACHED, Refusal, Store, usage};

use crate::app::Main;
use crate::app::notices::Notice;

#[derive(Default)]
pub struct Outbox {
    list: Vec<Queued>,
    shelf: Option<Shelf>,
    /// The server's own list, while what waits or was only just seen is shown over it.
    under: Option<Arc<ShellView>>,
    /// What the user has seen and the server's list does not know of yet.
    seen: Vec<Seen>,
    /// The commands on their way.
    sending: HashSet<String>,
    clock: Option<fn() -> Millis>,
}

/// A visit the server was told of.
struct Seen {
    thread: String,
    /// What the list said of the one before, until it says something else.
    was: Option<String>,
    at: String,
}

const DAMAGED: &str = "The changes that waited to be sent could not be read: their file is kept \
     in the app's data folder, and a settle or snooze made without a connection has to be made \
     again.";
const UNOPENED: &str = "The changes that wait to be sent could not be read.";

/// The answer of an un-settle or a wake whose settle or snooze had never left this computer.
pub(super) fn cancelled_on_device(answer: &Value) -> bool {
    answer["cancelledOnDevice"] == true
}

fn see(shell: &mut Arc<ShellView>, seen: &Seen) {
    let Some(at) = { shell.threads.iter() }.position(|row| row.id == seen.thread) else {
        return;
    };
    Arc::make_mut(&mut Arc::make_mut(shell).threads[at]).visit(&seen.at);
}

fn cancelled() -> Value {
    json!({"cancelledOnDevice": true})
}

impl Main {
    /// Takes up what waits for this server.
    pub(super) fn load_outbox(&mut self, store: &Store, server: &str, clock: fn() -> Millis) {
        let shelf = Shelf::of(store, server);
        match shelf.read() {
            Ok((list, damaged)) => {
                self.outbox.list = list;
                if damaged {
                    self.notify(Notice::error(DAMAGED).stays());
                }
            }
            Err(error) => {
                let notice = Notice::error(UNOPENED).text(error.to_string());
                self.notify(notice.stays());
            }
        }
        self.outbox.shelf = Some(shelf);
        self.outbox.clock = Some(clock);
    }

    pub(crate) fn outbox_time(&self) -> Millis {
        self.outbox.clock.map_or(self.time_noted(), |clock| clock())
    }

    /// The server's list, without what waits or was only just seen.
    #[must_use]
    pub fn server_shell(&self) -> &Arc<ShellView> {
        self.outbox.under.as_ref().unwrap_or(&self.view.shell)
    }

    /// Changes wait for the server, which a message of it may settle.
    pub(super) fn has_queued(&self) -> bool {
        !self.outbox.list.is_empty()
    }

    /// Another list of the server has arrived: what waits is shown over it, and sent.
    pub(super) fn outbox_heard(&mut self) {
        self.outbox.under = None;
        let connected = matches!(self.view.connection, Connection::Connected { .. });
        let shell = &self.view.shell;
        self.outbox.seen.retain(|seen| {
            let row = shell.thread(&seen.thread);
            connected && row.is_some_and(|row| row.marks.visited == seen.was)
        });
        self.show_outbox();
        self.note_pins();
        self.replay_outbox();
    }

    fn show_outbox(&mut self) {
        let server = Arc::clone(self.server_shell());
        let queued = server.with_queued(&self.outbox.list, self.outbox_time());
        let mut shown = queued.map_or_else(|| Arc::clone(&server), Arc::new);
        for seen in &self.outbox.seen {
            see(&mut shown, seen);
        }
        self.outbox.under = (!Arc::ptr_eq(&shown, &server)).then_some(server);
        self.view.shell = shown;
    }

    /// The server is told that the user saw `thread` as of `at`: the list shows it at once, so that
    /// an answer one watched to its end is not "Done" for the time that the server takes.
    pub(super) fn show_seen(&mut self, thread: &str, at: &str) {
        let row = self.view.shell.thread(thread);
        // A server that keeps no visits says of no answer that it was not seen.
        let Some(was) = row
            .map(|row| row.marks.visited.clone())
            .filter(Option::is_some)
        else {
            return;
        };
        if was.as_deref().and_then(millis) >= millis(at) {
            return;
        }
        // Told again before the list has the last one: that is still what it knows.
        let known = { self.outbox.seen.iter() }.position(|seen| seen.thread == thread);
        let was = known.map_or(was, |known| self.outbox.seen.remove(known).was);
        let seen = Seen {
            thread: thread.to_owned(),
            was,
            at: at.to_owned(),
        };
        let under = { self.outbox.under.take() }.unwrap_or_else(|| Arc::clone(&self.view.shell));
        self.outbox.under = Some(under);
        see(&mut self.view.shell, &seen);
        self.outbox.seen.push(seen);
    }

    /// The server did not take it, or it is to count as unread: the list is as the server has it.
    pub(super) fn show_unseen(&mut self, thread: &str) {
        let before = self.outbox.seen.len();
        self.outbox.seen.retain(|seen| seen.thread != thread);
        if self.outbox.seen.len() < before {
            self.show_outbox();
        }
    }

    /// Changes what waits, on this computer first. False when that could not be written.
    fn change_outbox(&mut self, change: impl Fn(&mut Vec<Queued>)) -> bool {
        let Some(shelf) = &self.outbox.shelf else {
            change(&mut self.outbox.list);
            return true;
        };
        match shelf.change(&change) {
            Ok(list) => {
                self.outbox.list = list;
                true
            }
            Err(error) => {
                change(&mut self.outbox.list);
                let notice = Notice::error("Could not save the change for later sync.");
                self.notify(notice.text(error.to_string()));
                false
            }
        }
    }

    fn waiting_command(&self, thread: &str) -> Option<String> {
        let held = self.outbox.list.iter().find(|one| one.thread == thread);
        held.map(|one| one.command.clone())
    }

    fn unqueue(&mut self, command: Option<&str>) {
        let held = |command: &str| self.outbox.list.iter().any(|one| one.command == command);
        if let Some(command) = command.filter(|command| held(command)) {
            self.change_outbox(|list| list.retain(|one| one.command != command));
            self.show_outbox();
        }
    }

    fn set_attempted(&mut self, command: &str, attempted: bool) {
        self.change_outbox(|list| {
            for one in list.iter_mut().filter(|one| one.command == command) {
                one.attempted = attempted;
            }
        });
    }

    /// Keeps a change that could not be sent, for the thread as it was seen.
    fn queue(&mut self, row: &ThreadRow, command: &str, change: &Change) -> bool {
        let now = self.outbox_time();
        if !row.takes(change, now) {
            return false;
        }
        let new = Queued {
            thread: row.id.clone(),
            command: command.to_owned(),
            change: change.clone(),
            at: usage::iso(now),
            seen: row.seen.to_string(),
            attempted: false,
        };
        let added = std::cell::Cell::new(false);
        let saved = self.change_outbox(|list| added.set(outbox::add(list, new.clone())));
        if !saved {
            self.change_outbox(|list| list.retain(|one| one.command != command));
            return false;
        }
        self.show_outbox();
        added.get()
    }

    /// [`Main::call`] of a command that changes a thread. A settle or a snooze that finds no
    /// connection waits for one; an un-settle or a wake takes back the one that waits.
    pub(crate) fn triage(
        &mut self,
        command: Value,
        then: impl FnOnce(&mut Self, Result<Value, Refusal>) + 'static,
    ) {
        let text = |name: &str| command[name].as_str().unwrap_or_default().to_owned();
        let (thread, id) = (text("threadId"), text("commandId"));
        if let Some(change) = Change::of(&command) {
            // What the person saw when acting.
            let seen = self.server_shell().thread(&thread).map(Arc::clone);
            let prior = self.waiting_command(&thread);
            self.call(Call::command(command), move |main, answer| match answer {
                Err(refusal) if refusal.never_sent() => match seen {
                    Some(row) if main.queue(&row, &id, &change) => then(main, Ok(json!({}))),
                    _ => then(main, Err(refusal)),
                },
                answer => {
                    if answer.is_ok() {
                        main.unqueue(prior.as_deref());
                    }
                    then(main, answer);
                }
            });
            return;
        }
        let Some(kind) = Change::cancelled_by(&command) else {
            self.call(Call::command(command), then);
            return;
        };
        let target = |one: &Queued| one.thread == thread && one.change.kind() == kind;
        let held = self.outbox.list.iter().filter(|one| target(one));
        let (mut removed, mut attempted) = (false, false);
        for one in held {
            removed = true;
            attempted |= one.attempted || self.outbox.sending.contains(&one.command);
        }
        if removed {
            self.change_outbox(|list| list.retain(|one| !target(one)));
            self.show_outbox();
        }
        let on_device = removed && !attempted;
        if on_device && !self.list_is_live() {
            then(self, Ok(cancelled()));
            return;
        }
        let prior = self.waiting_command(&thread);
        self.call(Call::command(command), move |main, answer| match answer {
            Err(refusal) if refusal.never_sent() && on_device => then(main, Ok(cancelled())),
            answer => {
                if answer.is_ok() {
                    main.unqueue(prior.as_deref());
                }
                then(main, answer);
            }
        });
    }

    /// Whether the list is the server's own of now.
    fn list_is_live(&self) -> bool {
        matches!(self.view.connection, Connection::Connected { .. })
            && self.view.shell.loaded
            && !self.view.shell.copied
    }

    /// Sends what waits, where the thread is still as it was seen. Where it is not, the server's
    /// state wins and the change is dropped.
    fn replay_outbox(&mut self) {
        if self.outbox.list.is_empty() || !self.list_is_live() {
            return;
        }
        let waiting = self.outbox.list.iter();
        let due: Vec<Queued> = waiting
            .filter(|one| !self.outbox.sending.contains(&one.command))
            .cloned()
            .collect();
        for queued in due {
            let now = self.outbox_time();
            let holds = (self.server_shell().thread(&queued.thread))
                .is_some_and(|row| *row.seen == *queued.seen && row.takes(&queued.change, now));
            if !holds {
                self.unqueue(Some(&queued.command));
                continue;
            }
            self.set_attempted(&queued.command, true);
            self.outbox.sending.insert(queued.command.clone());
            let command = queued.change.command(&queued.command, &queued.thread);
            self.call(Call::command(command), move |main, answer| {
                main.outbox.sending.remove(&queued.command);
                match answer {
                    Err(refusal) if refusal.never_sent() => {
                        main.set_attempted(&queued.command, queued.attempted);
                    }
                    // It may have arrived: asked again under the same id with the next list.
                    Err(refusal) if refusal.tag == NOT_REACHED => {}
                    Err(refusal) => {
                        main.unqueue(Some(&queued.command));
                        let title = match queued.change {
                            Change::Settle => "Failed to settle thread",
                            Change::Snooze { .. } => "Failed to snooze thread",
                        };
                        main.notify(Notice::error(title).text(refusal.text));
                    }
                    Ok(_) => main.unqueue(Some(&queued.command)),
                }
            });
        }
    }
}

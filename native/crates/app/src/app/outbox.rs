//! What was done to the threads of the list and the server's own list does not say yet. It is shown
//! over that list ([`Main::server_shell`]), all of it in one place.
//!
//! - What was sent: the row is at once as the server will have it ([`Ahead`]), until the list is as
//!   far as the server's answer says the change is, so that no older news of the thread takes it
//!   back and every newer one counts. One that is refused goes, and the row is where it was.
//! - Settle and snooze while the server is not connected: kept on this computer, and sent when the
//!   server's list is here again (the web app's `threadTriageOutbox.ts`). The rules of what may wait
//!   are the client's ([`talia_native_client::threads::outbox`]).
//! - What the user has just seen.

use std::collections::HashSet;
use std::sync::Arc;

use serde_json::{Value, json};
use talia_native_client::connection::State as Connection;
use talia_native_client::shell::ahead::{Ahead, Effect};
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
    /// The server's own list, while something is shown over it.
    under: Option<Under>,
    /// What was sent, in that order.
    ahead: Vec<Sent>,
    numbers: u64,
    /// While several are pressed or answered together: the list is made anew once, after the last.
    together: Together,
    /// What the user has seen and the server's list does not know of yet.
    seen: Vec<Seen>,
    /// The commands on their way.
    sending: HashSet<String>,
    clock: Option<fn() -> Millis>,
}

#[derive(Default)]
struct Together {
    depth: usize,
    stale: bool,
    /// The server's time of all that is pressed.
    at: Option<Millis>,
}

struct Under {
    server: Arc<ShellView>,
    /// What was made of it: a list that is not this one is the server's again.
    shown: Arc<ShellView>,
}

struct Sent {
    number: u64,
    what: Ahead,
    /// Where the change is in the server's log, once that has answered, and the whole list of then:
    /// the next one has it, also that of a server whose log begins anew.
    done: Option<(i64, u64)>,
}

/// What is shown of a command before its answer; none where nothing is.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Token(Option<u64>);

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

    /// The server's list, without what is shown over it.
    #[must_use]
    pub fn server_shell(&self) -> &Arc<ShellView> {
        let shell = &self.view.shell;
        let under = self.outbox.under.as_ref();
        { under.filter(|under| Arc::ptr_eq(&under.shown, shell)) }
            .map_or(shell, |under| &under.server)
    }

    /// Takes the threads whose snooze is over by now off their shelf. Whether there was one.
    pub(super) fn wake_due(&mut self, now: Millis) -> bool {
        if !self.view.shell.wakes_due(now) {
            return false;
        }
        let mut server = Arc::clone(self.server_shell());
        self.outbox.under = None;
        if server.wakes_due(now) {
            Arc::make_mut(&mut server).wake(now);
        }
        self.view.shell = server;
        self.show_outbox();
        true
    }

    /// Until as many [`Main::part_together`], the list shows nothing new of what is pressed or
    /// answered: many at once are one change of it.
    pub(crate) fn gather(&mut self) {
        self.outbox.together.depth += 1;
    }

    pub(crate) fn part_together(&mut self) {
        let together = &mut self.outbox.together;
        together.depth = together.depth.saturating_sub(1);
        if together.depth == 0 && std::mem::take(together).stale {
            self.show_outbox();
        }
    }

    /// Something is on its way that gives a row another place: what a drop tells is not reckoned
    /// from a place that is only guessed, and its landing is not to end the drop that is shown. So a
    /// drop waits for it (`drag::Waiting`).
    pub(super) fn places_on_their_way(&self) -> bool {
        let mut effects = self.outbox.ahead.iter().flat_map(|sent| &sent.what.effects);
        effects.any(|effect| !matches!(effect, Effect::Title(_) | Effect::Unread))
    }

    /// Changes wait for the server, which a message of it may settle.
    pub(super) fn has_queued(&self) -> bool {
        !self.outbox.list.is_empty() || !self.outbox.ahead.is_empty()
    }

    /// Shows at once what `commands` will make of `thread`, which are sent now. Not while the list is
    /// not the server's own of now: nothing says then that it goes there.
    pub(crate) fn foresee<'a>(
        &mut self,
        thread: &str,
        commands: impl IntoIterator<Item = &'a Value>,
    ) -> Token {
        let mut effects: Vec<Effect> = commands.into_iter().filter_map(Effect::of).collect();
        if effects.is_empty() || !self.list_is_live() {
            return Token(None);
        }
        let Some(row) = self.view.shell.thread(thread) else {
            return Token(None);
        };
        if !row.takes_archive() {
            effects.retain(|effect| *effect != Effect::Archive);
        }
        self.outbox.numbers += 1;
        let number = self.outbox.numbers;
        let at = { self.outbox.together.at }
            .unwrap_or_else(|| self.server_shell().clock(self.outbox_time()));
        if self.outbox.together.depth > 0 {
            self.outbox.together.at = Some(at);
        }
        let thread = thread.to_owned();
        self.outbox.ahead.push(Sent {
            number,
            what: Ahead {
                thread,
                effects,
                at,
            },
            done: None,
        });
        self.show_outbox();
        Token(Some(number))
    }

    /// The server has done what `token` shows, at this place of its log: it is shown until the list
    /// is as far.
    pub(crate) fn foreseen(&mut self, token: Token, sequence: Option<i64>) {
        let Some(sequence) = sequence else {
            return self.not_foreseen(token);
        };
        let lists = self.server_shell().lists;
        let mut sent = self.outbox.ahead.iter_mut();
        if let Some(sent) = sent.find(|sent| Some(sent.number) == token.0) {
            sent.done = Some((sequence, lists));
            let before = self.outbox.ahead.len();
            self.drop_landed();
            // Else it is shown as before.
            if self.outbox.ahead.len() < before {
                self.show_outbox();
            }
        }
    }

    /// The server did not do it, or it is not known: the list is as the server has it.
    pub(crate) fn not_foreseen(&mut self, token: Token) {
        let before = self.outbox.ahead.len();
        self.outbox
            .ahead
            .retain(|sent| Some(sent.number) != token.0);
        if self.outbox.ahead.len() < before {
            // Nobody pressed anything now: a row that goes back is no target for a while.
            self.list_news(true);
            self.show_outbox();
        }
    }

    fn drop_landed(&mut self) {
        let server = Arc::clone(self.server_shell());
        self.outbox.ahead.retain(|sent| {
            let landed = |(at, lists)| server.sequence >= Some(at) || server.lists != lists;
            server.copied || !sent.done.is_some_and(landed)
        });
    }

    /// The threads that were just archived, which the list shows no more.
    pub(super) fn just_archived(&self) -> Vec<String> {
        let sent = { self.outbox.ahead.iter() }
            .filter(|sent| sent.what.effects.contains(&Effect::Archive));
        sent.map(|sent| sent.what.thread.clone()).collect()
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
        self.drop_landed();
        // The next to look at the list must not find the server's alone.
        self.lay_over();
        self.note_pins();
        self.replay_outbox();
    }

    fn show_outbox(&mut self) {
        if self.outbox.together.depth > 0 {
            self.outbox.together.stale = true;
        } else {
            self.lay_over();
        }
    }

    fn lay_over(&mut self) {
        let server = Arc::clone(self.server_shell());
        let now = self.outbox_time();
        let queued = server.with_queued(&self.outbox.list, now);
        let mut shown = queued.map_or_else(|| Arc::clone(&server), Arc::new);
        if !self.outbox.ahead.is_empty() {
            let ahead: Vec<Ahead> = { self.outbox.ahead.iter() }
                .map(|sent| sent.what.clone())
                .collect();
            shown = shown.with_ahead(&ahead, now).map_or(shown, Arc::new);
        }
        for seen in &self.outbox.seen {
            see(&mut shown, seen);
        }
        self.outbox.under = (!Arc::ptr_eq(&shown, &server)).then(|| Under {
            server,
            shown: Arc::clone(&shown),
        });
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
        // What the list says now may be what was pressed: it is the server's that will change.
        let server = self.server_shell().thread(thread);
        let was = server.map_or(was, |row| row.marks.visited.clone());
        // Told again before the list has the last one: that is still what it knows.
        let known = { self.outbox.seen.iter() }.position(|seen| seen.thread == thread);
        let was = known.map_or(was, |known| self.outbox.seen.remove(known).was);
        let seen = Seen {
            thread: thread.to_owned(),
            was,
            at: at.to_owned(),
        };
        self.outbox.seen.push(seen);
        self.show_outbox();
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

    /// [`Main::triage`], and the list shows at once what the command does.
    pub(crate) fn triage_at_once(
        &mut self,
        command: Value,
        then: impl FnOnce(&mut Self, Result<Value, Refusal>) + 'static,
    ) {
        let thread = command["threadId"].as_str().unwrap_or_default().to_owned();
        let token = self.foresee(&thread, [&command]);
        self.triage(command, move |main, answer| {
            match &answer {
                Ok(done) => main.foreseen(token, done["sequence"].as_i64()),
                Err(_) => main.not_foreseen(token),
            }
            then(main, answer);
        });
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
                    // The list may not say it yet.
                    Ok(done) => {
                        let command = queued.change.command(&queued.command, &queued.thread);
                        let token = main.foresee(&queued.thread, [&command]);
                        main.foreseen(token, done["sequence"].as_i64());
                        main.unqueue(Some(&queued.command));
                    }
                }
            });
        }
    }
}

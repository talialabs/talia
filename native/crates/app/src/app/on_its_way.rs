//! A message that was sent stands in its thread at once, with its words, pictures and chips, until
//! the server's own row takes its place (the web app's `optimisticUserMessages`). It is only drawn:
//! what is kept for a refusal or a quit is `unsent.rs`'s.

use std::collections::HashSet;
use std::sync::Arc;

use rune::{Tx, WakeKey};
use serde_json::{Value, json};
use talia_native_client::attached::words;
use talia_native_client::devices;
use talia_native_client::doing;
use talia_native_client::events::Author;
use talia_native_client::send::Outgoing;
use talia_native_client::thread::{
    Item, Joins, Kind, Queued, RunStatus, Status, Steer, ThreadView,
};
use talia_native_client::time::Millis;
use talia_native_client::timeline::Row;

use super::Main;

/// How the ids of the pictures of such a message begin.
pub(super) const PICTURE: &str = "sending:";

/// Three dots say that a message is still on its way, once it is for so long: a server near by has
/// shown it by then, and they would only flash.
const DOTS: Millis = 300;

/// A message that goes into a turn is there at once when the agent is at it. What is not there after
/// this long was not taken, and waits in the queue, where it can be changed and taken back.
const TAKEN_WITHIN: Millis = 1_500;

pub(super) const WAKE: WakeKey = WakeKey::new(301);

/// What the server calls the row of a message (`userTurnItem` in `IdAllocator.ts`). Ours has the
/// same name from the start, so that the server's is the same row and nothing on the screen is
/// taken away and put back. By another name the message would still be found, by its own id.
fn row_id(message: &str) -> String {
    format!("turn-item:message:{}", devices::component(message))
}

struct Sent {
    thread: String,
    /// The id of the message itself.
    message: String,
    /// Its row, under the id the server gives it.
    item: Arc<Item>,
    /// The ids its pictures are shown under, in their order.
    pictures: Vec<String>,
    /// It waits for the running turn to end: it stands in the queue, not in the conversation.
    queued: bool,
    /// Where the server put it in its log, once it has answered.
    sequence: Option<i64>,
    answered: bool,
    /// Something goes to the server before it: its pictures, another access, a compaction.
    steps: bool,
    /// It takes so long that its row says so.
    slow: bool,
    joining: Joining,
}

/// The server keeps a message in the queue that was sent to a turn before that was ready. It was
/// meant for the turn and goes there by itself, so it stays in the conversation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Joining {
    No,
    /// The turn is not ready for it.
    Waits,
    /// It goes there now, since this time; none until a clock is at hand.
    Goes(Option<Millis>),
    /// It was not taken.
    Over,
}

impl Joining {
    const fn is_under_way(self) -> bool {
        matches!(self, Self::Waits | Self::Goes(_))
    }

    /// What `view` says of the message, which has no row there. False where the conversation does
    /// not keep it.
    fn goes_on(&mut self, view: &ThreadView, message: &str) -> bool {
        let mut queued = view.queued.iter();
        let now = match queued.find(|one| one.message == message) {
            Some(one) => one.joins,
            // Out of the queue, and its row is still to come.
            None => self.is_under_way().then_some(Joins::Now),
        };
        *self = match (now, *self) {
            (Some(_), Self::Over) => return false,
            (Some(Joins::Later), _) => Self::Waits,
            (Some(Joins::Now), Self::Goes(since)) => Self::Goes(since),
            (Some(Joins::Now), _) => Self::Goes(None),
            (None, _) => return false,
        };
        true
    }
}

#[derive(Default)]
pub struct State {
    /// In the order they were sent.
    sent: Vec<Sent>,
    /// Those that stand in the conversation as the server's own, whose turn it has not told of.
    begin: Vec<Begins>,
    /// The turns that were begun here, one of a thread at most.
    works: Vec<Works>,
    /// The threads whose Retry waits until they have the access that was chosen.
    setting_access: HashSet<String>,
}

/// A turn that was begun here. It is at work from the key on, as in the web app
/// (`useLocalDispatchState`), and counts from there to its end: the server's clock can be another
/// one, and by it the time would jump when the server tells of the turn.
struct Works {
    thread: String,
    /// The message that begins it.
    message: String,
    since: Millis,
    /// Where the server put the message in its log, once it has answered.
    sequence: Option<i64>,
    /// The turn, once the server has told of it.
    run: Option<String>,
}

impl Works {
    /// Whether it is still to begin, or at work, by what `view` shows.
    fn goes_on(&mut self, view: &ThreadView) -> bool {
        // Nothing of it is heard where the conversation cannot be read: the list says how it goes.
        if !view.loaded && view.problem.is_some() {
            return false;
        }
        let status = |run: &str| {
            let run = view.runs.iter().find(|one| one.id == run)?;
            Some((run.status, run.completed.is_some()))
        };
        if let Some(run) = &self.run {
            return status(run).map_or(!view.loaded, |(status, _)| status == RunStatus::Running);
        }
        let mut items = view.items.iter();
        let item = items.find(|item| item.message.as_deref() == Some(&*self.message));
        let Some(item) = item else {
            let queued = view.queued.iter().any(|one| *one.message == *self.message);
            let starting = (view.rewind.starting_messages.iter()).any(|one| **one == *self.message);
            let read = view.loaded && (self.sequence).is_some_and(|at| view.rewind.sequence >= at);
            return starting || !queued && !read;
        };
        // It went into a turn that somebody else had begun meanwhile, which has its own time.
        if matches!(item.kind, Kind::User { steer: Some(_), .. }) {
            return false;
        }
        let run = item.run.as_deref();
        match run.and_then(|run| Some((run, status(run)?))) {
            Some((run, (RunStatus::Running, _))) => {
                self.run = Some(run.to_owned());
                true
            }
            None | Some((_, (RunStatus::Held, false))) => true,
            Some(_) => false,
        }
    }
}

/// The server's row of a message can come before the turn that the message starts.
struct Begins {
    thread: String,
    message: String,
}

impl Begins {
    fn waits(&self, view: &ThreadView) -> bool {
        let mut items = view.items.iter();
        let item = items.find(|item| item.message.as_deref() == Some(&*self.message));
        let told = |run: &str| {
            let mut runs = view.runs.iter();
            runs.any(|one| {
                one.id == run && (one.status != RunStatus::Held || one.completed.is_some())
            })
        };
        item.is_some_and(|item| !item.run.as_deref().is_some_and(told))
    }
}

impl State {
    /// Takes out what `view` shows by now, with the server's pictures that stand for its own.
    fn settle(&mut self, view: &ThreadView) -> Vec<(String, Option<String>)> {
        let mut pictures = Vec::new();
        self.works
            .retain_mut(|one| one.thread != view.id || one.goes_on(view));
        self.begin
            .retain(|one| one.thread != view.id || one.waits(view));
        self.sent.retain_mut(|sent| {
            if sent.thread != view.id {
                return true;
            }
            let id = sent.item.message.as_deref();
            let item = view.items.iter().find(|item| {
                matches!(item.kind, Kind::User { .. }) && item.message.as_deref() == id
            });
            if item.is_none()
                && view.loaded
                && !sent.queued
                && sent.joining.goes_on(view, &sent.message)
            {
                return true;
            }
            let queued = view.queued.iter().any(|one| Some(&*one.message) == id);
            // About to start: the queue leaves it out, and it may have no row yet.
            let starting = (view.rewind.starting_messages.iter()).any(|one| Some(&**one) == id);
            // The server has told everything it will about it, and shows none: nothing to wait for.
            let read = view.loaded && (sent.sequence).is_some_and(|at| view.rewind.sequence >= at);
            if item.is_none() && !queued && (starting || !read) {
                sent.queued &= !starting;
                return true;
            }
            if item.is_some_and(|item| matches!(item.kind, Kind::User { steer: None, .. })) {
                let begins = Begins {
                    thread: sent.thread.clone(),
                    message: sent.message.clone(),
                };
                if begins.waits(view) {
                    self.begin.push(begins);
                }
            }
            let theirs = match item.map(|item| &item.kind) {
                Some(Kind::User { attachments, .. }) => attachments.as_slice(),
                _ => &[],
            };
            let mut theirs = theirs.iter().filter(|one| one["type"] == "image");
            for ours in &sent.pictures {
                let to = theirs.next().and_then(|one| one["id"].as_str());
                pictures.push((ours.clone(), to.map(str::to_owned)));
            }
            false
        });
        pictures
    }
}

impl Main {
    /// Whether the row `id` is a message of this screen's that the server has not shown for so long
    /// that the row says it.
    pub(crate) fn is_slow_to_arrive(&self, id: &str) -> bool {
        let mut all = self.on_its_way.sent.iter();
        all.any(|sent| sent.slow && !sent.answered && sent.item.id == id)
    }

    /// The messages that are on their way, wherever they go.
    pub(crate) fn sent_messages(&self) -> impl Iterator<Item = &str> {
        self.on_its_way
            .sent
            .iter()
            .map(|sent| sent.message.as_str())
    }

    /// Whether the row `id` is a message of this screen's that the server has not shown yet.
    pub(crate) fn is_on_its_way(&self, id: &str) -> bool {
        self.on_its_way.sent.iter().any(|sent| sent.item.id == id)
    }

    /// Whether the conversation has this message, which the server still keeps in the queue.
    fn is_joining(&self, message: &str) -> bool {
        let mut all = self.on_its_way.sent.iter();
        all.any(|sent| sent.joining.is_under_way() && sent.message == message)
    }

    /// What waits in the queue of the side chat `side`, or of the open thread, without what goes into
    /// the turn by itself and stands in the conversation already.
    pub(crate) fn waiting_queue(&self, side: Option<&str>) -> Vec<&Queued> {
        let queued = { self.view_of(side) }.map_or(&[][..], |thread| &thread.queued);
        { queued.iter() }
            .filter(|one| !self.is_joining(&one.message))
            .collect()
    }

    /// Whether a message was sent to `thread`, or a compaction with one, and the server has not
    /// told of the turn that it starts.
    pub(crate) fn is_starting_turn(&self, thread: &str) -> bool {
        let State { sent, begin, .. } = &self.on_its_way;
        { sent.iter() }.any(|sent| sent.thread == thread && !sent.joining.is_under_way())
            || begin.iter().any(|one| one.thread == thread)
    }

    fn works_in(&self, thread: &str) -> Option<&Works> {
        self.on_its_way
            .works
            .iter()
            .find(|one| one.thread == thread)
    }

    /// Since when `thread` is at work by a key that was pressed here, while the server has not told
    /// of the turn. There is nothing to stop yet.
    pub(crate) fn begins_since(&self, thread: &str) -> Option<Millis> {
        { self.works_in(thread) }
            .filter(|one| one.run.is_none())
            .map(|one| one.since)
    }

    /// The message that began the turn `thread` is at work on, where that was done here.
    pub(super) fn begun_here(&self, thread: &str) -> Option<&str> {
        self.works_in(thread).map(|one| one.message.as_str())
    }

    /// What `thread` runs now, where that was begun here. The run can come before the row of its
    /// message, and the server names the message then.
    fn work_of_here(&self, thread: &ThreadView) -> Option<&Works> {
        let run = doing::running(thread)?;
        self.works_in(&thread.id).filter(|own| match &own.run {
            Some(own) => *own == run.id,
            None => thread.rewind.starting_messages.contains(&own.message),
        })
    }

    pub(super) fn is_run_of_here(&self, thread: &ThreadView) -> bool {
        self.work_of_here(thread).is_some()
    }

    /// Whether the open thread is at work by a key that was pressed here, and has no run yet.
    pub(crate) fn waits_for_run(&self) -> bool {
        self.thread_id()
            .is_some_and(|thread| self.begins_since(thread).is_some())
            && self.thread().and_then(doing::running).is_none()
    }

    /// The line of a turn that was begun here counts from the key on. One that waits for the user
    /// says at which of the server's times it stopped.
    pub(super) fn count_from_key(&self, thread: &ThreadView, rows: &mut [Row]) {
        let Some(own) = self.work_of_here(thread) else {
            return;
        };
        for row in rows {
            if let Row::Working {
                since,
                paused: None,
                ..
            } = row
            {
                *since = Some(own.since);
            }
        }
    }

    /// The message `message` begins a turn in `thread`, which does not work.
    pub(super) fn work_begins(&mut self, thread: &str, message: &str) {
        // A second one goes into the turn that the first begins, also where that runs already and
        // the list does not say so yet.
        if self.works_in(thread).is_none() {
            let since = self.outbox_time();
            self.work_begins_at(thread, message, since);
        }
    }

    fn work_begins_at(&mut self, thread: &str, message: &str, since: Millis) {
        let works = &mut self.on_its_way.works;
        works.retain(|one| one.thread != thread);
        works.push(Works {
            thread: thread.to_owned(),
            message: message.to_owned(),
            since,
            sequence: None,
            run: None,
        });
    }

    /// The server did not take it.
    pub(super) fn work_gone(&mut self, thread: &str, message: &str) {
        let works = &mut self.on_its_way.works;
        let count = works.len();
        works.retain(|one| one.message != message);
        if works.len() == count {
            return;
        }
        // The turn is now that of the next one on its way.
        let next = self.on_its_way.sent.iter().find(|sent| {
            let begins = matches!(sent.item.kind, Kind::User { steer: None, .. });
            sent.thread == thread && sent.message != message && !sent.queued && begins
        });
        if let Some((next, at)) = next.map(|next| (next.message.clone(), next.item.started)) {
            let since = at.unwrap_or_else(|| self.outbox_time());
            self.work_begins_at(thread, &next, since);
        }
    }

    /// The server has it, at this place of its log.
    pub(super) fn work_taken(&mut self, message: &str, sequence: Option<i64>) {
        let mut works = self.on_its_way.works.iter_mut();
        if let Some(one) = works.find(|one| one.message == message) {
            one.sequence = sequence;
        }
    }

    /// Shows `message` in `thread` from now on. Its `id` is what the server's row is told by.
    pub(super) fn show_sent(&mut self, thread: &str, message: &Outgoing) {
        let running = { self.view.shell.thread(thread) }.is_some_and(|row| row.is_running());
        // A compaction that goes first makes it wait, whatever runs now.
        let ahead = running || self.turn_begins(thread);
        let queued = message.compact_first || message.queue && ahead;
        let steers = running && !queued;
        let mut attachments: Vec<Value> = Vec::new();
        let mut pictures = Vec::new();
        for (at, picture) in message.pictures.iter().enumerate() {
            let id = format!("{PICTURE}{}:{at}", message.id);
            attachments.push(json!({
                "type": "image",
                "id": id,
                "name": picture.name,
                "sizeBytes": picture.bytes.len(),
                "sending": true,
            }));
            self.show_own_picture(id.clone(), Arc::clone(&picture.bytes));
            pictures.push(id);
        }
        // The server is told of them once it has them; until then their chips open what is here.
        let ours: Vec<Value> = pictures.iter().map(|id| json!({"id": id})).collect();
        let context = message.context.clone();
        let context = words::bound(context, &message.pictures, &ours.into(), &message.files);
        attachments.extend(message.files.iter().filter_map(|file| {
            let mut file = file.named()?;
            file["sending"] = true.into();
            Some(file)
        }));
        let item = Item {
            id: row_id(&message.id),
            run: None,
            status: if steers {
                Status::Running
            } else {
                Status::Done
            },
            ending: None,
            started: None,
            completed: None,
            kind: Kind::User {
                steer: steers.then_some(Steer::Sent),
                text: message.text.clone(),
                attachments,
                context: context.unwrap_or_default(),
                retried: false,
                author: Author::You,
                fresh: false,
                script: None,
                switch: None,
            },
            message: Some(message.id.clone()),
        };
        self.on_its_way.sent.push(Sent {
            thread: thread.to_owned(),
            message: message.id.clone(),
            item: Arc::new(item),
            pictures,
            queued,
            sequence: None,
            answered: false,
            steps: !message.pictures.is_empty()
                || message.access.is_some()
                || message.leave_plan
                || message.compact_first,
            slow: false,
            joining: Joining::No,
        });
        // One that waits in the queue begins nothing yet: with a compaction ahead of it, that is
        // what the pill tells of.
        if !queued && !steers {
            self.work_begins(thread, &message.id);
        }
        self.refold_sent(thread);
    }

    /// The conversation shows the message that is sent now: at once where its end is in sight, and
    /// from further up it runs there.
    pub(super) fn follow_sent(&mut self, tx: &mut Tx) {
        self.stay();
        self.lines.leave(self.pane(), true);
        self.follows_end();
        let timeline = self.scroll_key();
        if self.navigate.away {
            tx.scroll_to_bottom(timeline);
        } else {
            tx.scroll_to_bottom_instant(timeline);
        }
    }

    /// A message sent to the thread now could reach the server before one that still has a step to
    /// take there, as its pictures or another access, or before the thread itself, which its first
    /// message starts: it waits, as the web app blocks a send for that long.
    pub(super) fn would_overtake(&self, thread: &str) -> bool {
        if self.starting(thread).is_some() || self.on_its_way.setting_access.contains(thread) {
            return true;
        }
        let mut all = self.on_its_way.sent.iter();
        all.any(|sent| sent.thread == thread && sent.steps && !sent.answered)
    }

    /// A Retry of `thread` waits until that has another access, or no longer.
    pub(super) fn retry_sets_access(&mut self, thread: &str, sets: bool) {
        let threads = &mut self.on_its_way.setting_access;
        if sets {
            threads.insert(thread.to_owned());
        } else {
            threads.remove(thread);
        }
    }

    /// The connection was replaced: nothing that was asked on the old one is answered any more.
    pub(super) fn no_retry_sets_access(&mut self) {
        self.on_its_way.setting_access.clear();
    }

    /// The server has it. Its row may still be on the way.
    pub(super) fn sent_answered(&mut self, thread: &str, id: &str, sequence: Option<i64>) {
        self.work_taken(id, sequence);
        let mut all = self.on_its_way.sent.iter_mut();
        if let Some(sent) = all.find(|sent| sent.message == id) {
            sent.sequence = sequence;
            sent.answered = true;
            self.refold_sent(thread);
        }
    }

    /// The server did not take it: it goes, and the field has the words again.
    pub(super) fn sent_gone(&mut self, thread: &str, id: &str) {
        self.work_gone(thread, id);
        let mut gone = Vec::new();
        self.on_its_way.sent.retain_mut(|sent| {
            let it = sent.message == id;
            if it {
                gone.append(&mut sent.pictures);
            }
            !it
        });
        for picture in gone {
            self.forget_picture(&picture);
        }
        self.refold_sent(thread);
    }

    /// None of the thread's is on its way any more.
    pub(super) fn forget_sent(&mut self, thread: &str) {
        let ids: Vec<String> = { self.on_its_way.sent.iter() }
            .filter(|sent| sent.thread == thread)
            .map(|sent| sent.message.clone())
            .collect();
        for id in ids {
            self.sent_gone(thread, &id);
        }
    }

    /// What the view shows by now leaves.
    pub(super) fn settle_sent(&mut self, view: &ThreadView) {
        self.settle_came_back(view);
        self.settle_retry(view);
        for (ours, theirs) in self.on_its_way.settle(view) {
            match theirs {
                Some(theirs) => self.hand_picture_on(&ours, theirs),
                None => self.forget_picture(&ours),
            }
        }
    }

    /// The rows of the messages that are on their way into `thread`'s conversation.
    pub(crate) fn sent_rows<'a>(&'a self, thread: &'a str) -> impl Iterator<Item = Row> + 'a {
        let sent = self.on_its_way.sent.iter();
        let here = sent.filter(move |sent| sent.thread == thread && !sent.queued);
        here.map(|sent| Row::Item(Arc::clone(&sent.item)))
    }

    /// The words of the messages that are on their way into `thread`'s queue.
    pub(crate) fn sent_queued<'a>(
        &'a self,
        thread: &'a str,
    ) -> impl Iterator<Item = (&'a str, &'a str, usize)> {
        let sent = self.on_its_way.sent.iter();
        let here = sent.filter(move |sent| sent.thread == thread && sent.queued);
        here.filter_map(|sent| match &sent.item.kind {
            Kind::User {
                text, attachments, ..
            } => Some((sent.message.as_str(), text.as_str(), attachments.len())),
            _ => None,
        })
    }

    /// Gives those that have none the time they were sent at, as a handler knows no time, and
    /// finds those that take long.
    pub(super) fn stamp_sent(&mut self, now: Millis) -> bool {
        let mut threads = Vec::new();
        for sent in &mut self.on_its_way.sent {
            let Some(at) = sent.item.started else {
                Arc::make_mut(&mut sent.item).started = Some(now);
                threads.push(sent.thread.clone());
                continue;
            };
            if !sent.slow && !sent.answered && now >= at + DOTS {
                sent.slow = true;
                threads.push(sent.thread.clone());
            }
            match sent.joining {
                Joining::Goes(None) => sent.joining = Joining::Goes(Some(now)),
                Joining::Goes(Some(since)) if now >= since + TAKEN_WITHIN => {
                    sent.joining = Joining::Over;
                    threads.push(sent.thread.clone());
                }
                _ => {}
            }
        }
        for thread in &threads {
            self.refold_sent(thread);
        }
        !threads.is_empty()
    }

    /// When the next of them takes long, or was not taken into its turn.
    pub(super) fn sent_due(&self) -> Option<Millis> {
        let due = |sent: &Sent| {
            let slow = { sent.item.started }.filter(|_| !sent.slow && !sent.answered);
            let taken = match sent.joining {
                // At once, for the time.
                Joining::Goes(since) => Some(since.map_or(0, |since| since + TAKEN_WITHIN)),
                _ => None,
            };
            slow.map(|at| at + DOTS).into_iter().chain(taken).min()
        };
        self.on_its_way.sent.iter().filter_map(due).min()
    }

    pub(super) fn refold_sent(&mut self, thread: &str) {
        match self.pane_of(thread) {
            Some(pane) => {
                self.in_pane(pane, Self::refold);
            }
            None => self.refold_side(),
        }
    }
}

//! A message that was sent stands in its thread at once, with its words, pictures and chips, until
//! the server's own row takes its place (the web app's `optimisticUserMessages`). It is only drawn:
//! what is kept for a refusal or a quit is `unsent.rs`'s.

use std::sync::Arc;

use serde_json::{Value, json};
use talia_native_client::attached::words;
use talia_native_client::events::Author;
use talia_native_client::send::Outgoing;
use talia_native_client::thread::{Item, Kind, Status, Steer, ThreadView};
use talia_native_client::time::Millis;
use talia_native_client::timeline::Row;

use super::Main;

/// How the ids of the pictures of such a message begin.
pub(super) const PICTURE: &str = "sending:";

struct Sent {
    thread: String,
    /// Its row, under the message's id.
    item: Arc<Item>,
    /// The ids its pictures are shown under, in their order.
    pictures: Vec<String>,
    /// It waits for the running turn to end: it stands in the queue, not in the conversation.
    queued: bool,
    /// Where the server put it in its log, once it has answered.
    sequence: Option<i64>,
    answered: bool,
}

/// In the order they were sent.
#[derive(Default)]
pub struct State(Vec<Sent>);

impl State {
    /// Takes out what `view` shows by now, with the server's pictures that stand for its own.
    fn settle(&mut self, view: &ThreadView) -> Vec<(String, Option<String>)> {
        let mut pictures = Vec::new();
        self.0.retain_mut(|sent| {
            if sent.thread != view.id {
                return true;
            }
            let id = sent.item.message.as_deref();
            let item = view.items.iter().find(|item| {
                matches!(item.kind, Kind::User { .. }) && item.message.as_deref() == id
            });
            let queued = view.queued.iter().any(|one| Some(&*one.message) == id);
            // About to start: the queue leaves it out, and it may have no row yet.
            let starting = (view.rewind.starting_messages.iter()).any(|one| Some(&**one) == id);
            // The server has told everything it will about it, and shows none: nothing to wait for.
            let read = view.loaded && (sent.sequence).is_some_and(|at| view.rewind.sequence >= at);
            if item.is_none() && !queued && (starting || !read) {
                sent.queued &= !starting;
                return true;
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
    /// Whether the row `id` is a message of this screen's that the server has not shown yet.
    pub(crate) fn is_on_its_way(&self, id: &str) -> bool {
        self.on_its_way.0.iter().any(|sent| sent.item.id == id)
    }

    /// Shows `message` in `thread` from now on. Its `id` is what the server's row is told by.
    pub(super) fn show_sent(&mut self, thread: &str, message: &Outgoing) {
        let running = { self.view.shell.thread(thread) }.is_some_and(|row| row.is_running());
        // A compaction that goes first makes it wait, whatever runs now.
        let queued = message.compact_first || message.queue && running;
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
            id: message.id.clone(),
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
        self.on_its_way.0.push(Sent {
            thread: thread.to_owned(),
            item: Arc::new(item),
            pictures,
            queued,
            sequence: None,
            answered: false,
        });
        self.refold_sent(thread);
    }

    /// A message sent to the thread now could reach the server before one that still sends its
    /// pictures there: it waits, as the web app blocks a send for that long.
    pub(super) fn would_overtake(&self, thread: &str) -> bool {
        let mut all = self.on_its_way.0.iter();
        all.any(|sent| sent.thread == thread && !sent.pictures.is_empty() && !sent.answered)
    }

    /// The server has it. Its row may still be on the way.
    pub(super) fn sent_answered(&mut self, thread: &str, id: &str, sequence: Option<i64>) {
        let mut all = self.on_its_way.0.iter_mut();
        if let Some(sent) = all.find(|sent| sent.item.id == id) {
            sent.sequence = sequence;
            sent.answered = true;
            self.refold_sent(thread);
        }
    }

    /// The server did not take it: it goes, and the field has the words again.
    pub(super) fn sent_gone(&mut self, thread: &str, id: &str) {
        let mut gone = Vec::new();
        self.on_its_way.0.retain_mut(|sent| {
            let it = sent.item.id == id;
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
        let ids: Vec<String> = { self.on_its_way.0.iter() }
            .filter(|sent| sent.thread == thread)
            .map(|sent| sent.item.id.clone())
            .collect();
        for id in ids {
            self.sent_gone(thread, &id);
        }
    }

    /// What the view shows by now leaves.
    pub(super) fn settle_sent(&mut self, view: &ThreadView) {
        self.settle_came_back(view);
        for (ours, theirs) in self.on_its_way.settle(view) {
            match theirs {
                Some(theirs) => self.hand_picture_on(&ours, theirs),
                None => self.forget_picture(&ours),
            }
        }
    }

    /// The rows of the messages that are on their way into `thread`'s conversation.
    pub(crate) fn sent_rows<'a>(&'a self, thread: &'a str) -> impl Iterator<Item = Row> + 'a {
        let sent = self.on_its_way.0.iter();
        let here = sent.filter(move |sent| sent.thread == thread && !sent.queued);
        here.map(|sent| Row::Item(Arc::clone(&sent.item)))
    }

    /// The words of the messages that are on their way into `thread`'s queue.
    pub(crate) fn sent_queued<'a>(
        &'a self,
        thread: &'a str,
    ) -> impl Iterator<Item = (&'a str, &'a str, usize)> {
        let sent = self.on_its_way.0.iter();
        let here = sent.filter(move |sent| sent.thread == thread && sent.queued);
        here.filter_map(|sent| match &sent.item.kind {
            Kind::User {
                text, attachments, ..
            } => Some((sent.item.id.as_str(), text.as_str(), attachments.len())),
            _ => None,
        })
    }

    /// Gives those that have none the time they were sent at: a handler knows no time.
    pub(super) fn stamp_sent(&mut self, now: Millis) -> bool {
        let mut threads = Vec::new();
        for sent in &mut self.on_its_way.0 {
            if sent.item.started.is_none() {
                Arc::make_mut(&mut sent.item).started = Some(now);
                threads.push(sent.thread.clone());
            }
        }
        for thread in &threads {
            self.refold_sent(thread);
        }
        !threads.is_empty()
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

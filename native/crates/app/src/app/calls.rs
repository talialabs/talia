//! Requests of the server with what is to happen after them. A new request needs no new case
//! anywhere:
//!
//! ```ignore
//! main.call(Call::command(commands::settle(&thread)), move |main, answer| {
//!     if let Err(refusal) = answer {
//!         main.notify(Notice::error("Failed to do it").text(refusal.text));
//!     }
//! });
//! ```
//!
//! In a scene or a test the request is an `Action::Call` in the list of `Server::Scripted`, and
//! `main.heard(Event::Answered { number, answer })` answers it.

use std::collections::HashMap;

use serde_json::Value;
use talia_native_client::attached::{Decoder, File, Source};
use talia_native_client::browser_files::Job;
use talia_native_client::pull_sharing::route;
use talia_native_client::{Action, Call, Follow, NOT_REACHED, News, Refusal, STALLED, usage};

use super::pane::Asker;
use super::{Main, PaneId, Server};

type Then = Box<dyn FnOnce(&mut Main, Result<Value, Refusal>)>;
type Hear = Box<dyn FnMut(&mut Main, News)>;
type Got = Box<dyn FnOnce(&mut Main, Result<File, Refusal>)>;
type Known = Box<dyn FnOnce(&mut Main, Option<Value>)>;
/// What runs over the next connection, in the pane it was put off in.
type Later = (PaneId, fn(&mut Main));

#[derive(Default)]
pub(super) struct Waiting {
    last: u64,
    calls: HashMap<u64, (Asker, Then)>,
    /// None while its own news are being heard.
    streams: HashMap<u64, (PaneId, Option<Hear>)>,
    files: HashMap<u64, (Asker, Got)>,
    /// Who waits for the one question about the session that is under way.
    session: Vec<(Asker, Known)>,
    /// What is done over the next connection, for what is not asked again over this one.
    reconnect: Vec<Later>,
    ids: u64,
}

impl Waiting {
    fn next(&mut self) -> u64 {
        self.last += 1;
        self.last
    }
}

impl Main {
    /// Asks the server. `then` runs once, on this thread, also when there is no connection, and in
    /// the pane that asks now ([`Main::answer_in`]); the thread that is open there can be another
    /// one by then.
    pub fn call(
        &mut self,
        call: Call,
        then: impl FnOnce(&mut Self, Result<Value, Refusal>) + 'static,
    ) {
        let number = self.waiting.next();
        let asker = self.asker();
        // Whoever asked for a move, the thread it lands as is taken over (`relay_adoptions`).
        let moves = call.method == "threadHandoff.start";
        let then = move |main: &mut Self, answer: Result<Value, Refusal>| {
            if moves {
                main.note_arrival(&answer);
            }
            then(main, answer);
        };
        self.waiting.calls.insert(number, (asker, Box::new(then)));
        // A pull request call may be another machine's to answer (`pull_sharing`).
        if self.sharing.on && route::routed(call.method) {
            self.sharing.asked.push((number, call));
        } else {
            self.act(Action::Call { number, call });
        }
    }

    /// Asks this server itself, whatever is shared: what the router asks with.
    pub(crate) fn call_straight(
        &mut self,
        call: Call,
        then: impl FnOnce(&mut Self, Result<Value, Refusal>) + 'static,
    ) {
        let number = self.waiting.next();
        let asker = self.asker();
        self.waiting.calls.insert(number, (asker, Box::new(then)));
        self.act(Action::Call { number, call });
    }

    /// Gets a file and makes pixels of it, beside this thread.
    pub fn get_file(
        &mut self,
        source: Source,
        decode: Decoder,
        then: impl FnOnce(&mut Self, Result<File, Refusal>) + 'static,
    ) {
        let number = self.waiting.next();
        let asker = self.asker();
        self.waiting.files.insert(number, (asker, Box::new(then)));
        self.act(Action::Fetch {
            number,
            source,
            decode,
        });
    }

    /// Asks what this session may do (`/api/auth/session`). Several parts of the app want to know
    /// at the same moment, so whoever asks while a question is under way gets its answer, each
    /// in its own pane. `then` gets nothing where the server could not be asked or said nothing that can be read.
    pub(super) fn with_session(&mut self, then: impl FnOnce(&mut Self, Option<Value>) + 'static) {
        let asker = self.asker();
        self.waiting.session.push((asker, Box::new(then)));
        if self.waiting.session.len() > 1 {
            return;
        }
        self.get_file(
            Source::Own(usage::SESSION.to_owned()),
            |_| None,
            |main, file| {
                let session: Option<Value> = file
                    .ok()
                    .and_then(|file| serde_json::from_slice(&file.bytes).ok());
                for (asker, then) in std::mem::take(&mut main.waiting.session) {
                    let session = session.clone();
                    main.answer_in(asker, |main| then(main, session));
                }
            },
        );
    }

    /// Sends a file to the path the server gave for it.
    pub fn upload(
        &mut self,
        path: String,
        mime: &'static str,
        bytes: std::sync::Arc<[u8]>,
        then: impl FnOnce(&mut Self, Result<Value, Refusal>) + 'static,
    ) {
        let number = self.waiting.next();
        let asker = self.asker();
        self.waiting.calls.insert(number, (asker, Box::new(then)));
        self.act(Action::Upload {
            number,
            path,
            mime,
            bytes,
        });
    }

    /// Writes a new file into `folder`, beside this thread, never over one. The answer is its path.
    pub fn save_file(
        &mut self,
        folder: std::path::PathBuf,
        name: String,
        bytes: std::sync::Arc<[u8]>,
        then: impl FnOnce(&mut Self, Result<Value, Refusal>) + 'static,
    ) {
        let save = |number| Action::Save {
            number,
            folder,
            name,
            bytes,
            over: false,
        };
        self.ask_client(save, then);
    }

    /// Writes the file where the system's dialog said, in place of one that is there: the dialog
    /// has asked about it. Not for a path from anywhere else.
    pub(crate) fn save_as_answered(
        &mut self,
        folder: std::path::PathBuf,
        name: String,
        bytes: std::sync::Arc<[u8]>,
        then: impl FnOnce(&mut Self, Result<Value, Refusal>) + 'static,
    ) {
        let save = |number| Action::Save {
            number,
            folder,
            name,
            bytes,
            over: true,
        };
        self.ask_client(save, then);
    }

    /// Asks the client for work that answers with an [`Event::Answered`], as [`Main::call`] does.
    pub(crate) fn ask_client(
        &mut self,
        action: impl FnOnce(u64) -> Action,
        then: impl FnOnce(&mut Self, Result<Value, Refusal>) + 'static,
    ) {
        let number = self.waiting.next();
        let asker = self.asker();
        self.waiting.calls.insert(number, (asker, Box::new(then)));
        self.act(action(number));
    }

    /// Saves a download of a preview tab, or gives its picker files.
    pub(super) fn browser_file(
        &mut self,
        job: Job,
        then: impl FnOnce(&mut Self, Result<Value, Refusal>) + 'static,
    ) {
        let number = self.waiting.next();
        let asker = self.asker();
        self.waiting.calls.insert(number, (asker, Box::new(then)));
        self.act(Action::BrowserFile { number, job });
    }

    /// Follows a stream until [`Main::unfollow`] or its end. The number is for [`Main::unfollow`].
    pub fn follow(&mut self, follow: Follow, hear: impl FnMut(&mut Self, News) + 'static) -> u64 {
        let number = self.waiting.next();
        let heard = (self.pane(), Some(Box::new(hear) as Hear));
        self.waiting.streams.insert(number, heard);
        self.act(Action::Follow { number, follow });
        number
    }

    /// What was asked for has ended with `why`. `again` lets it be asked for: at once when the
    /// server was not reached, over the next connection when it turned it down.
    pub(super) fn ended_with(&mut self, why: Option<&Refusal>, again: fn(&mut Self)) {
        if why.is_some_and(|why| why.tag == NOT_REACHED) {
            again(self);
        } else {
            self.after_reconnect(again);
        }
    }

    /// Something was turned down and is not asked for again over this connection: `then` runs when
    /// there is a new one, and lets it be asked.
    pub(super) fn after_reconnect(&mut self, then: fn(&mut Self)) {
        let pane = self.pane();
        self.waiting.reconnect.push((pane, then));
    }

    /// A new connection.
    pub(super) fn ask_refused_again(&mut self) {
        for (pane, then) in std::mem::take(&mut self.waiting.reconnect) {
            self.hear_in(pane, then);
        }
    }

    pub fn unfollow(&mut self, number: u64) {
        if self.waiting.streams.remove(&number).is_some() {
            self.act(Action::Unfollow { number });
        }
    }

    /// A new id for something this app creates, such as a thread. Without a server they are counted,
    /// so that tests know them.
    pub fn new_id(&mut self, kind: &str) -> String {
        if matches!(self.server, Server::Live(_)) {
            return talia_native_client::new_id(kind);
        }
        self.waiting.ids += 1;
        format!("{kind}-{}", self.waiting.ids)
    }

    pub(super) fn answered(&mut self, number: u64, answer: Result<Value, Refusal>) {
        if let Some((asker, then)) = self.waiting.calls.remove(&number) {
            self.answer_in(asker, |main| then(main, answer));
        }
    }

    pub(super) fn fetched(&mut self, number: u64, file: Result<File, Refusal>) {
        if let Some((asker, then)) = self.waiting.files.remove(&number) {
            self.answer_in(asker, |main| then(main, file));
        }
    }

    pub(super) fn streamed(&mut self, number: u64, news: News) {
        let Some((pane, hear)) = self.waiting.streams.get_mut(&number) else {
            return;
        };
        let (pane, Some(mut hear)) = (*pane, hear.take()) else {
            return;
        };
        // One that is asked again stays heard.
        let ended =
            matches!(&news, News::Ended(why) if why.as_ref().is_none_or(|why| why.tag != STALLED));
        self.hear_in(pane, |main| hear(main, news));
        if ended {
            self.waiting.streams.remove(&number);
        } else if let Some((_, place)) = self.waiting.streams.get_mut(&number) {
            // Still wanted.
            *place = Some(hear);
        }
    }
}

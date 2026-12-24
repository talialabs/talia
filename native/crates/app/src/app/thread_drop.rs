//! A thread of another server dropped on the message field. Where the server of the message links
//! that one, its agent reads the thread itself and the thread goes as a chip, as one that `@` names;
//! else the thread is fetched from its server and goes as a file (`ChatComposer.tsx`,
//! `useThreadContextDrop`).

use std::collections::HashMap;

use talia_native_client::Refusal;
use talia_native_client::attached::Source;
use talia_native_client::forks::aside;
use talia_native_client::handoff;
use talia_native_client::thread_file;

use super::notices::Notice;
use super::{App, Main, PaneId};

#[derive(Default)]
pub(crate) struct State {
    /// Still to be asked of the server that has the thread.
    wanted: Vec<Wanted>,
    /// What this screen's server answered, for the screen the thread was dropped on.
    answered: Vec<Answered>,
    /// Where each that is on the way goes, by its notice.
    coming: HashMap<u64, String>,
}

/// The message a file goes to, and what says that it is on the way.
struct Target {
    /// The thread it was dropped on.
    thread: String,
    notice: u64,
}

struct Wanted {
    /// The environment that has the thread.
    of: String,
    source: String,
    target: Target,
}

struct Answered {
    /// The server of the message.
    to: String,
    of: String,
    target: Target,
    answer: Result<Vec<u8>, Refusal>,
}

impl Main {
    /// A thread of the server `of`, dropped on the message field of `into`, which may be another
    /// pane's.
    pub(crate) fn drop_foreign(&mut self, into: PaneId, of: &str, thread: &str, title: &str) {
        self.in_pane(into, |main| main.take_foreign(of, thread, title));
    }

    fn take_foreign(&mut self, of: &str, source: &str, title: &str) {
        let Some(into) = self.thread_id().map(str::to_owned) else {
            return;
        };
        // Where it goes is settled now: an edit may open or close while this is found out.
        let key = self.attaching_to(&into);
        if !self.links_offered() {
            self.read_foreign(of, source, key);
            return;
        }
        let (of, source, title) = (of.to_owned(), source.to_owned(), title.to_owned());
        // Asked at every drop: links are made outside this app too, and no news of them comes.
        self.call(handoff::linked_names(), move |main, answer| {
            // Gone to another thread meanwhile: nothing is added to that one.
            if main.thread_id() != Some(&into) {
                return;
            }
            let linked = answer.is_ok_and(|answer| {
                let mut names = handoff::names(&answer).into_iter();
                names.any(|(environment, _)| environment == of)
            });
            if linked {
                main.keep_records(vec![aside::thread(&of, &source, &title)]);
                main.add_side_link(&aside::link(&title, &source));
            } else {
                main.read_foreign(&of, &source, key);
            }
        });
    }

    /// `key`: the message it goes to, the thread's own or that of an edit of a queued one.
    fn read_foreign(&mut self, of: &str, source: &str, key: String) {
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        // The edit it was dropped into has ended meanwhile.
        if key != thread && self.attaching_to(&thread) != key {
            return;
        }
        if !self.room_for(&key) {
            return;
        }
        let notice = self.notify(Notice::loading("Loading thread context…"));
        self.thread_drop.coming.insert(notice, key);
        self.thread_drop.wanted.push(Wanted {
            of: of.to_owned(),
            source: source.to_owned(),
            target: Target { thread, notice },
        });
    }

    /// How many threads are still being read for the message of `thread`, which waits for them.
    pub(super) fn files_coming(&self, thread: &str) -> usize {
        let coming = self.thread_drop.coming.values();
        coming.filter(|of| *of == thread).count()
    }

    /// What is still being read for `thread` is not wanted any more.
    pub(super) fn forget_foreign(&mut self, thread: &str) {
        self.thread_drop.coming.retain(|_, of| of != thread);
    }

    /// What is still being read for `from` goes to `to` instead.
    pub(super) fn move_foreign(&mut self, from: &str, to: &str) {
        let coming = self.thread_drop.coming.values_mut();
        for of in coming.filter(|of| *of == from) {
            to.clone_into(of);
        }
    }

    fn thread_read(&mut self, of: &str, target: Target, answer: Result<Vec<u8>, Refusal>) {
        self.dismiss_notice(target.notice);
        let Some(key) = self.thread_drop.coming.remove(&target.notice) else {
            return;
        };
        // Nothing goes to a message that was left, and one that waited for it does not go.
        let shown = self.thread_id() == Some(&target.thread);
        if !shown && self.pane_of(&target.thread).is_none() {
            self.cancel_held(&key);
            return;
        }
        let file = answer.and_then(|answer| {
            thread_file::file(of, &answer).ok_or_else(|| Refusal {
                tag: String::new(),
                text: String::new(),
            })
        });
        match file {
            Ok(file) => {
                let mime = Some(thread_file::MIME);
                match self.attach_typed(&key, &file.name, file.bytes, mime) {
                    // A message that waits for it goes with it, and does not go without it.
                    Some(tag) => self.held_gets_file(&key, tag),
                    None => self.cancel_held(&key),
                }
            }
            Err(refusal) => {
                self.cancel_held(&key);
                let why = if refusal.text.contains(thread_file::TOO_LARGE) {
                    "This thread exceeds the attachment size limit. Try a shorter thread."
                } else {
                    "Check that its environment is connected and up to date, then try again."
                };
                self.notify(
                    Notice::error("Unable to read the dropped thread").text(why.to_owned()),
                );
            }
        }
    }
}

impl App {
    /// Asks the server of each dropped thread for it, and takes what has come to the screen it was
    /// dropped on. True when something changed.
    pub(super) fn relay_thread_files(&mut self) -> bool {
        let mut wanted = Vec::new();
        let mut answered = Vec::new();
        for server in self.all_servers() {
            if let Some(main) = self.server_mut(&server) {
                let asked = std::mem::take(&mut main.thread_drop.wanted);
                wanted.extend(asked.into_iter().map(|one| (server.clone(), one)));
                answered.append(&mut main.thread_drop.answered);
            }
        }
        let changed = !wanted.is_empty() || !answered.is_empty();
        for (to, one) in wanted {
            let Wanted { of, source, target } = one;
            let Some(there) = self.server_mut(&of) else {
                let gone = Err(Refusal {
                    tag: String::new(),
                    text: String::new(),
                });
                if let Some(main) = self.server_mut(&to) {
                    main.thread_read(&of, target, gone);
                }
                continue;
            };
            there.get_file(
                Source::Own(thread_file::path(&source)),
                |_| None,
                move |there, file| {
                    let answer = file.map(|file| file.bytes.to_vec());
                    there.thread_drop.answered.push(Answered {
                        to,
                        of,
                        target,
                        answer,
                    });
                },
            );
        }
        for one in answered {
            if let Some(main) = self.server_mut(&one.to) {
                main.thread_read(&one.of, one.target, one.answer);
            }
        }
        changed
    }
}

//! What is written in a side chat's field is kept as a thread's draft is: with the drafts on disk,
//! and across a new pairing. Until its pane is there, the words are in `drafts` like any other
//! thread's.

use super::command::First;
use crate::app::Main;
use crate::app::quotes::{put, written};

pub struct Leftovers {
    drafts: Vec<(String, String)>,
    unmade: Option<(String, First)>,
}

impl Main {
    /// What the side chats' fields hold, by thread. While a question waits, the field has its
    /// answer and the message is beside it.
    pub(crate) fn side_drafts(&self) -> impl Iterator<Item = (&String, String)> {
        self.forks.side.chats.iter().filter_map(|(thread, chat)| {
            let words = match &chat.ask {
                Some(ask) => ask.kept.clone(),
                None => written(&chat.field),
            };
            (!words.is_empty()).then_some((thread, words))
        })
    }

    /// The side chat's pane is new: what was written for it before goes into its field.
    pub(super) fn side_take_draft(&mut self, thread: &str) {
        let Some(chat) = self.forks.side.chats.get_mut(thread) else {
            return;
        };
        if let Some(words) = self.drafts.remove(thread) {
            put(&mut chat.field, &words);
        }
    }

    /// The thread is gone, and so is what was written for it.
    pub(crate) fn side_forget(&mut self, thread: &str) {
        if let Some(chat) = self.forks.side.chats.get_mut(thread) {
            chat.field.replace_text(String::new());
            chat.ask = None;
        }
    }

    /// What the side chats of a screen that goes leave behind: the words of their fields, and the
    /// message of one that was being made.
    pub(crate) fn side_leftovers(&mut self) -> Leftovers {
        let drafts = (self.side_drafts())
            .map(|(thread, words)| (thread.clone(), words))
            .collect();
        let unmade = self.side_unmade();
        Leftovers { drafts, unmade }
    }

    /// Another screen takes this one's place: the words go with the drafts, and a message that
    /// was never sent goes back to its field.
    pub(crate) fn side_take_over(&mut self, old: Leftovers) {
        self.drafts.extend(old.drafts);
        if let Some((parent, first)) = old.unmade {
            self.side_give_back(&parent, Some(first));
            let said = "It is not known whether the side chat was started. Your message was not \
                        sent.";
            self.say_in(Some(&parent), said.to_owned());
        }
    }
}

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
        self.say_side_doubt(thread);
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

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use talia_native_client::shell::{ThreadRow, ThreadState};
    use talia_native_client::store::Store;
    use talia_native_client::unsent::{Message, Shelf, Unsent};

    use super::*;
    use crate::app::Server;
    use crate::app::forks::side::Chat;

    #[test]
    fn what_is_not_known_of_a_side_chats_message_is_said_beside_its_thread() {
        let folder = tempfile::tempdir().expect("a folder");
        let store = Store::new(folder.path().join("app"));
        let one = Unsent {
            thread: "side".to_owned(),
            sending: vec![Message {
                text: "Is it on?".to_owned(),
                ..Message::default()
            }],
            ..Unsent::default()
        };
        let (mut shelf, _) = Shelf::open(&store, "server1");
        shelf.keep(&[one]).expect("kept");
        let mut main = Main::new(Server::Scripted(Vec::new()));
        main.keep_unsent_of(&store, "server1", true);
        // The list comes after.
        let row = |id| ThreadRow::sample(id, "Lamp", "House", ThreadState::Idle, 0);
        let mut side = row("side");
        side.kin.side_chat = true;
        side.kin.parent = Some("one".to_owned());
        let shell = Arc::make_mut(&mut main.view.shell);
        shell.threads.extend([Arc::new(row("one")), Arc::new(side)]);
        main.switch("one");
        assert_eq!(main.notice, None);
        main.forks
            .side
            .chats
            .insert("side".to_owned(), Chat::new("side"));
        main.side_take_draft("side");
        let said = main.notice.clone().expect("a sentence");
        assert!(
            said.starts_with("Side chat: It is not known whether"),
            "{said}"
        );
        assert!(main.may_have_arrived("side"));
    }
}

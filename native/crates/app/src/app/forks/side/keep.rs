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
    /// answer and the message is beside it, and so it is while a queued message is edited.
    pub(crate) fn side_drafts(&self) -> impl Iterator<Item = (&String, String)> {
        self.forks.side.chats.iter().filter_map(|(thread, chat)| {
            let words = { chat.words_aside() }.map_or_else(|| written(&chat.field), str::to_owned);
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
            chat.edit = None;
        }
    }

    /// What the side chats of a screen that goes leave behind: the words of their fields, and the
    /// message of one that was being made.
    pub(crate) fn side_leftovers(&mut self) -> Leftovers {
        self.put_side_edits_aside();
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
    use std::path::Path;
    use std::sync::Arc;

    use talia_native_client::send::Outgoing;
    use talia_native_client::shell::{ThreadRow, ThreadState};
    use talia_native_client::store::Store;
    use talia_native_client::unsent::{Message, Shelf, Unsent};

    use super::*;
    use crate::app::Server;
    use crate::app::came_back::Part;
    use crate::app::forks::side::Chat;

    /// A message of `thread` that was on its way when the app ended.
    fn on_its_way(thread: &str) -> Unsent {
        Unsent {
            thread: thread.to_owned(),
            sending: vec![Message {
                text: "Is it on?".to_owned(),
                ..Message::default()
            }],
            ..Unsent::default()
        }
    }

    fn kept(folder: &Path, all: &[Unsent]) {
        let (mut shelf, _) = Shelf::open(&Store::new(folder.join("app")), "server1");
        shelf.keep(all).expect("kept");
    }

    /// The app started anew, and then the list: "side" is a side chat of "one", "helper" an agent
    /// of it, and "two" another thread.
    fn started(folder: &Path) -> Main {
        let mut main = Main::new(Server::Scripted(Vec::new()));
        main.keep_unsent_of(&Store::new(folder.join("app")), "server1", true);
        let row = |id| ThreadRow::sample(id, "Lamp", "House", ThreadState::Idle, 0);
        let mut side = row("side");
        side.kin.side_chat = true;
        side.kin.parent = Some("one".to_owned());
        let mut helper = row("helper");
        helper.kin.agent = true;
        helper.kin.parent = Some("one".to_owned());
        let shell = Arc::make_mut(&mut main.view.shell);
        let rows = [row("one"), row("two"), side, helper];
        shell.threads.extend(rows.map(Arc::new));
        main
    }

    /// The side chat's pane is made.
    fn side_pane(main: &mut Main) {
        let chats = &mut main.forks.side.chats;
        chats.insert("side".to_owned(), Chat::new("side"));
        main.side_take_draft("side");
    }

    fn line(main: &Main) -> String {
        main.notice.clone().unwrap_or_default()
    }

    const SIDE: &str = "Side chat: It is not known whether";

    #[test]
    fn what_is_not_known_of_a_side_chats_message_is_said_beside_its_thread() {
        let folder = tempfile::tempdir().expect("a folder");
        kept(folder.path(), &[on_its_way("side")]);
        let mut main = started(folder.path());
        // Before its pane is there, it is known of the side chat, and written to the disk.
        assert!(main.may_have_arrived("side"));
        main.flush_unsent();
        drop(main);
        let mut main = started(folder.path());
        assert!(main.may_have_arrived("side"), "after a second start");
        main.switch("one");
        assert!(line(&main).starts_with(SIDE), "{}", line(&main));
        side_pane(&mut main);
        assert!(line(&main).starts_with(SIDE), "{}", line(&main));
        // Its thread's field is empty: that does not take what was said of the side chat's.
        main.switch("two");
        assert_eq!(main.notice, None);
        main.switch("one");
        assert!(line(&main).starts_with(SIDE), "{}", line(&main));
        assert!(main.may_have_arrived("side"));
        // Sent again, it is done with.
        main.send_side("side");
        assert!(!main.may_have_arrived("side"));
        assert!(!line(&main).contains(SIDE), "{}", line(&main));
    }

    #[test]
    fn a_thread_and_its_side_chat_keep_each_its_own_doubt() {
        let folder = tempfile::tempdir().expect("a folder");
        kept(folder.path(), &[on_its_way("one"), on_its_way("side")]);
        let mut main = started(folder.path());
        main.switch("one");
        side_pane(&mut main);
        let both = |line: &str| line.starts_with("It is not known whether") && line.contains(SIDE);
        assert!(both(&line(&main)), "{}", line(&main));
        main.switch("two");
        main.switch("one");
        assert!(both(&line(&main)), "{}", line(&main));
        // The thread shows the side chat's message after all: only what was said of that goes.
        let message = Outgoing {
            id: "m1".to_owned(),
            text: "Is it on?".to_owned(),
            ..Outgoing::default()
        };
        main.came_back("side", Part::of(&message, false), String::new(), false);
        let mut shown = crate::scenes::user("u1", "r1", "Is it on?");
        Arc::make_mut(&mut shown).message = Some("m1".to_owned());
        let mut view = crate::scenes::thread_of(vec![shown], &[]);
        view.id = "side".into();
        main.settle_came_back(&view);
        assert!(!main.may_have_arrived("side"));
        assert!(main.may_have_arrived("one"));
        assert!(!line(&main).contains(SIDE), "{}", line(&main));
        assert!(line(&main).starts_with("It is not known whether"));
    }

    #[test]
    fn what_is_not_known_of_a_subagents_message_is_said_beside_its_thread() {
        let folder = tempfile::tempdir().expect("a folder");
        kept(folder.path(), &[on_its_way("helper")]);
        let mut main = started(folder.path());
        main.switch("one");
        let said = "Subagent: It is not known whether";
        assert!(line(&main).starts_with(said), "{}", line(&main));
        assert!(main.may_have_arrived("helper"));
    }

    /// The edit of a message that is queued in a side chat is kept as one of the thread's is: with
    /// its words, and the chat's own beside it.
    #[test]
    fn an_edit_in_a_side_chat_comes_back_after_a_restart() {
        let folder = tempfile::tempdir().expect("a folder");
        let queued = |main: &mut Main| {
            let mut view = crate::scenes::thread_of(Vec::new(), &[]);
            view.id = "side".into();
            view.loaded = true;
            view.queued = vec![talia_native_client::thread::Queued {
                run: "run".to_owned(),
                message: "m".to_owned(),
                text: "Read the log.".to_owned(),
                attachments: Vec::new(),
                editable: true,
                held: false,
                joins: None,
            }]
            .into();
            main.hold_side_view("side", view);
        };
        let side = Some("side");
        let mut main = started(folder.path());
        main.switch("one");
        side_pane(&mut main);
        queued(&mut main);
        main.set_side_words("side", "mine");
        main.edit_queued_of(side, "run");
        main.set_side_words("side", "Read it twice.");
        main.flush_unsent();
        drop(main);

        let mut main = started(folder.path());
        main.switch("one");
        side_pane(&mut main);
        // Until the queue is here the field has the chat's own words.
        assert_eq!(main.words_in(side), "mine");
        queued(&mut main);
        main.watch_queued_edit(side);
        assert_eq!(main.editing_queued_of(side), Some("run"));
        let chat = main.side_chat("side").expect("the side chat");
        assert_eq!(chat.words(), "Read it twice.");
        main.cancel_queued_edit_of(side);
        assert_eq!(main.words_in(side), "mine");
    }
}

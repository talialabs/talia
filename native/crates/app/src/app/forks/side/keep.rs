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

    use serde_json::{Value, json};
    use talia_native_client::send::Outgoing;
    use talia_native_client::shell::{ThreadRow, ThreadState};
    use talia_native_client::store::Store;
    use talia_native_client::thread::ThreadView;
    use talia_native_client::unsent::{Message, Shelf, Unsent};
    use talia_native_client::{Action, Event};

    use super::*;
    use crate::app::Server;
    use crate::app::came_back::Part;
    use crate::app::forks::side::Chat;
    use crate::app::pasted::Place;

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

    /// What the server says of "side": one message waits in it.
    fn one_waits() -> ThreadView {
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
        view
    }

    /// "side" is open in the main view.
    fn in_main_view(main: &mut Main) {
        main.switch("side");
        main.view.thread = Some(Arc::new(one_waits()));
        main.watch_queued_edit(None);
    }

    fn takes_a_picture(main: &mut Main) {
        let png = vec![0x89, b'P', b'N', b'G', 1, 2, 3];
        assert!(main.take_picture("side", "shot.png", png, None));
    }

    /// How many pictures the edit has that is open there, and how many the thread's own message.
    fn pictures(main: &Main, side: Option<&str>) -> (usize, usize) {
        let key = main.edit_files(side).expect("an edit");
        (
            main.pictures_for(&key).len(),
            main.pictures_for("side").len(),
        )
    }

    const SIDE_CHAT: Option<&str> = Some("side");

    /// What the field of the side chat shows. `words_in` has its own message, which is kept aside
    /// while a queued one is edited.
    fn shown(main: &Main) -> String {
        let chat = main.side_chat("side").expect("the side chat");
        assert!(chat.ask.is_none(), "the field is an answer's");
        written(&chat.field)
    }

    /// The last call of `method` that says `holds`: its number, and what it sends.
    fn asked(main: &Main, method: &str, holds: &str) -> Option<(u64, Value)> {
        let Server::Scripted(actions) = &main.server else {
            return None;
        };
        actions.iter().rev().find_map(|action| match action {
            Action::Call { number, call } if call.method == method => {
                let said = call.payload.to_string().contains(holds);
                said.then(|| (*number, call.payload.clone()))
            }
            _ => None,
        })
    }

    fn answer(main: &mut Main, number: u64, answer: Value) {
        let answer = Ok(answer);
        main.heard(Event::Answered { number, answer });
    }

    /// What Return in the side chat's field saves as the words of the queued message.
    fn saved(main: &mut Main) -> Value {
        main.send_side("side");
        // A picture goes ahead of the words.
        if let Some((number, _)) = asked(main, "assets.persistChatAttachments", "") {
            let stored = json!({"type": "image", "id": "stored", "name": "shot.png",
                "mimeType": "image/png", "sizeBytes": 7});
            answer(main, number, json!({"attachments": [stored]}));
        }
        let all = asked(main, "orchestration.dispatchCommand", "queued-run.edit");
        let (_, edit) = all.expect("the edit is saved");
        assert_eq!(edit["runId"], "run");
        edit["text"].clone()
    }

    /// A side chat can be opened in the main view too. What was written anew in its message goes
    /// along, and is there only: nothing in the other place can be saved over it.
    #[test]
    fn an_edit_begun_in_a_side_chat_goes_on_in_the_main_view() {
        let folder = tempfile::tempdir().expect("a folder");
        let mut main = started(folder.path());
        main.switch("one");
        side_pane(&mut main);
        main.hold_side_view("side", one_waits());
        main.set_side_words("side", "mine");
        main.edit_queued_of(SIDE_CHAT, "run");
        main.set_side_words("side", "Read it twice.");
        takes_a_picture(&mut main);

        in_main_view(&mut main);
        assert_eq!(main.editing_queued(), Some("run"));
        assert_eq!(main.draft_words(), "Read it twice.");
        assert_eq!(pictures(&main, None), (1, 0));
        assert_eq!(main.editing_queued_of(SIDE_CHAT), None);
        assert_eq!(main.words_in(SIDE_CHAT), "mine");

        // And the newest words are those that a restart brings back.
        main.set_draft_words("Read it three times.");
        main.flush_unsent();
        drop(main);
        let mut main = started(folder.path());
        main.switch("one");
        in_main_view(&mut main);
        assert_eq!(main.editing_queued(), Some("run"));
        assert_eq!(main.draft_words(), "Read it three times.");
        assert_eq!(pictures(&main, None), (1, 0));
    }

    #[test]
    fn an_edit_begun_in_the_main_view_goes_on_in_the_side_chat() {
        let folder = tempfile::tempdir().expect("a folder");
        let mut main = started(folder.path());
        in_main_view(&mut main);
        main.set_draft_words("mine");
        main.edit_queued("run");
        main.set_draft_words("Read it twice.");
        takes_a_picture(&mut main);
        side_pane(&mut main);
        main.hold_side_view("side", one_waits());
        // Both can be seen: it stays where it is until "Edit" is pressed in the other.
        main.watch_queued_edit(SIDE_CHAT);
        assert_eq!(main.editing_queued(), Some("run"));
        main.edit_queued_of(SIDE_CHAT, "run");
        assert_eq!(main.editing_queued_of(SIDE_CHAT), Some("run"));
        assert_eq!(shown(&main), "Read it twice.");
        assert_eq!(main.words_in(SIDE_CHAT), "");
        assert_eq!(pictures(&main, SIDE_CHAT), (1, 0));
        assert_eq!(main.editing_queued(), None);
        assert_eq!(main.draft_words(), "mine");

        // Back again, and then the thread is left: it is the side chat's.
        main.edit_queued("run");
        assert_eq!(main.editing_queued_of(SIDE_CHAT), None);
        main.set_draft_words("Read it three times.");
        main.switch("one");
        main.watch_queued_edit(SIDE_CHAT);
        assert_eq!(main.editing_queued_of(SIDE_CHAT), Some("run"));
        assert_eq!(shown(&main), "Read it three times.");
        assert_eq!(pictures(&main, SIDE_CHAT), (1, 0));

        main.flush_unsent();
        drop(main);
        let mut main = started(folder.path());
        main.switch("one");
        side_pane(&mut main);
        main.hold_side_view("side", one_waits());
        main.watch_queued_edit(SIDE_CHAT);
        assert_eq!(shown(&main), "Read it three times.");
        assert_eq!(pictures(&main, SIDE_CHAT), (1, 0));
        assert_eq!(saved(&mut main), "Read it three times.");
    }

    fn key_at(main: &Main, place: &Place) -> u64 {
        main.keys_at(place).first().expect("a key").0.id
    }

    /// Made up as the test runs, so that nothing here looks like a real one.
    fn invented() -> String {
        format!("ghp_{}", "aQZ7".repeat(9))
    }

    /// A pasted key is its field's, and what is saved of it is written there: until it is done with
    /// the edit stays in that field.
    #[test]
    fn an_edit_in_a_side_chat_stays_while_a_key_waits_with_it() {
        let folder = tempfile::tempdir().expect("a folder");
        let mut main = started(folder.path());
        main.set_config(&json!({"pastedSecretFiles": true}));
        main.switch("one");
        side_pane(&mut main);
        main.hold_side_view("side", one_waits());
        main.edit_queued_of(SIDE_CHAT, "run");
        main.set_side_words("side", "Read it twice.");
        assert!(main.paste_side_keys("side", &invented()));
        in_main_view(&mut main);
        main.edit_queued("run");
        assert!(main.edit_blocked(None).is_some());
        assert_eq!(main.editing_queued(), None);
        assert_eq!(main.editing_queued_of(SIDE_CHAT), Some("run"));
        assert_eq!(shown(&main), "Read it twice.");

        // Nor while it is being saved.
        let place = Place::side("side");
        main.secure_keys_at(&place);
        assert!(main.is_saving_at(&place));
        main.watch_queued_edit(None);
        assert_eq!(main.editing_queued(), None);
        assert_eq!(main.editing_queued_of(SIDE_CHAT), Some("run"));

        // Then its place is in the words that are edited, and is saved with them.
        let (number, _) = asked(&main, "secrets.storePasted", "").expect("the key is saved");
        answer(&mut main, number, json!({"file": "/srv/secrets/files/1"}));
        let words = shown(&main);
        assert!(words.contains("Read it twice.") && words.contains("/srv/secrets/files/1"));
        assert_eq!(main.words_in(SIDE_CHAT), "");
        assert_eq!(saved(&mut main), words.trim());
    }

    #[test]
    fn an_edit_in_the_main_view_stays_while_a_key_waits_with_it() {
        let folder = tempfile::tempdir().expect("a folder");
        let mut main = started(folder.path());
        in_main_view(&mut main);
        main.edit_queued("run");
        main.set_draft_words("Read it twice.");
        assert!(main.paste_keys(&invented()));
        side_pane(&mut main);
        main.hold_side_view("side", one_waits());
        main.edit_queued_of(SIDE_CHAT, "run");
        assert!(main.edit_blocked(SIDE_CHAT).is_some());
        assert_eq!(main.editing_queued(), Some("run"));
        // Also once another thread is open there.
        main.switch("one");
        main.watch_queued_edit(SIDE_CHAT);
        assert_eq!(main.editing_queued_of(SIDE_CHAT), None);

        // Without the key it goes.
        let key = key_at(&main, &Place::message("side"));
        main.remove_key(key);
        main.watch_queued_edit(SIDE_CHAT);
        assert_eq!(main.editing_queued_of(SIDE_CHAT), Some("run"));
        assert_eq!(shown(&main), "Read it twice.");
        assert_eq!(saved(&mut main), "Read it twice.");
    }

    /// What is added while a message is edited is the edit's, and goes with it.
    #[test]
    fn a_picture_added_to_an_edit_in_a_side_chat_is_not_the_chats_own() {
        let folder = tempfile::tempdir().expect("a folder");
        let mut main = started(folder.path());
        main.switch("one");
        side_pane(&mut main);
        main.hold_side_view("side", one_waits());
        takes_a_picture(&mut main);
        main.edit_queued_of(SIDE_CHAT, "run");
        assert_eq!(pictures(&main, SIDE_CHAT), (0, 1));
        takes_a_picture(&mut main);
        assert_eq!(pictures(&main, SIDE_CHAT), (1, 1));
        main.cancel_queued_edit_of(SIDE_CHAT);
        assert_eq!(main.pictures_for("side").len(), 1);
        main.edit_queued_of(SIDE_CHAT, "run");
        assert_eq!(pictures(&main, SIDE_CHAT), (0, 1));
    }

    /// The line over the thread's field is the thread's.
    #[test]
    fn a_side_chats_queue_leaves_what_is_said_of_the_thread() {
        let folder = tempfile::tempdir().expect("a folder");
        let mut main = started(folder.path());
        main.switch("one");
        side_pane(&mut main);
        main.hold_side_view("side", one_waits());
        main.notice = Some("It is not known.".to_owned());
        // Nothing runs there: it is a turn of its own.
        main.send_queued(SIDE_CHAT, "run");
        assert_eq!(line(&main), "It is not known.");
    }

    /// The edit of a message that is queued in a side chat is kept as one of the thread's is: with
    /// its words, and the chat's own beside it.
    #[test]
    fn an_edit_in_a_side_chat_comes_back_after_a_restart() {
        let folder = tempfile::tempdir().expect("a folder");
        let queued = |main: &mut Main| main.hold_side_view("side", one_waits());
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

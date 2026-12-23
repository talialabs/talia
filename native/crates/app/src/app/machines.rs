//! The servers this app knows: the list at the foot of the sidebar, adding one, switching, removing
//! one. A server that was opened keeps its connection and what was written there, so that going back
//! to it is at once and loses nothing.

use crate::app::notices::Notice;
use rune::Tx;
use talia_native_client::client::{Action, Event};
use talia_native_client::offline::sweep_later as sweep_copies;
use talia_native_client::time::Millis;
use talia_native_client::{Machine, Session};

use super::{App, Main, Pairing, Phase, Screen, Server};
use crate::thread::SCROLL;

/// An answer that comes sooner is the second press of a double click, which has not read the
/// question.
const READING: Millis = 500;

/// The server and the thread that are shown.
pub(crate) type Place = (Option<String>, Option<String>);

#[derive(Default)]
pub struct State {
    /// Every paired server, without its token. Read from the store when it changes.
    pub known: Vec<Machine>,
    /// The list is open.
    pub open: bool,
    /// The environment whose removal waits to be confirmed.
    pub removing: Option<String>,
    /// The environment of the screen that is shown, unless that is the pairing screen.
    pub current: Option<String>,
    /// The other servers that were opened since the start.
    parked: Vec<(String, Box<Main>)>,
}

impl State {
    /// The servers that are not shown.
    pub(super) fn every_parked(&mut self) -> impl Iterator<Item = &mut Main> {
        self.parked.iter_mut().map(|(_, main)| &mut **main)
    }

    /// The screens of the servers that are not shown.
    pub(super) fn parked_screens(&self) -> impl Iterator<Item = &Main> {
        self.parked.iter().map(|(_, main)| &**main)
    }

    /// The screen of a server that is not shown, for what the list says of it.
    #[must_use]
    pub fn parked(&self, environment_id: &str) -> Option<&Main> {
        let mut parked = self.parked.iter();
        let found = parked.find(|(id, _)| id == environment_id);
        found.map(|(_, main)| &**main)
    }

    /// Takes the screen of a server that is not shown: it was removed, or has another session now.
    fn take(&mut self, environment_id: &str) -> Option<Box<Main>> {
        let at = self
            .parked
            .iter()
            .position(|(id, _)| id == environment_id)?;
        Some(self.parked.remove(at).1)
    }
}

impl App {
    pub(super) fn read_machines(&mut self) {
        self.machines.known = self.store.machines();
    }

    pub fn toggle_machines(&mut self) {
        self.machines.open = !self.machines.open;
        self.machines.removing = None;
        if self.machines.open {
            self.read_machines();
        }
    }

    /// Whether the pairing screen has somewhere to go back to.
    #[must_use]
    pub fn can_go_back(&self) -> bool {
        !self.machines.known.is_empty()
    }

    /// Puts the shown server aside.
    fn park(&mut self) {
        let Some(id) = self.machines.current.take() else {
            return;
        };
        if let Some(main) = self.main_mut() {
            main.keep_unsent();
            main.write_all_files();
        }
        match std::mem::replace(&mut self.screen, Screen::Pairing(Box::default())) {
            Screen::Main(main) => self.machines.parked.push((id, main)),
            screen @ Screen::Pairing(_) => self.screen = screen,
        }
    }

    /// Shows the server of this session, as it was left or connecting anew.
    fn show_machine(&mut self, session: Session, tx: &mut Tx) {
        let id = session.environment_id.clone();
        let Some(mut main) = self.machines.take(&id) else {
            self.enter(session, true);
            return;
        };
        // One that waits to try again does so now.
        main.act(Action::RetryNow);
        if main.thread_id().is_none()
            && let Some(first) = main.thread_to_open()
        {
            main.open_thread(&first);
        }
        self.screen = Screen::Main(main);
        self.tell_menu_bar();
        self.machines.current = Some(id);
        // What came in meanwhile is at the end.
        tx.settle();
        tx.scroll_to_bottom_instant(SCROLL);
        crate::composer::focus(tx);
    }

    pub fn switch_machine(&mut self, environment_id: &str, tx: &mut Tx) {
        self.machines.open = false;
        self.machines.removing = None;
        if self.machines.current.as_deref() == Some(environment_id) {
            return;
        }
        match self.store.switch(environment_id) {
            Ok(Some(session)) => {
                self.park();
                self.show_machine(session, tx);
                self.read_machines();
            }
            Ok(None) => self.read_machines(),
            Err(error) => self.say(format!("Could not switch: {error}")),
        }
    }

    /// The pairing screen, from which one can go back: for another server, or for the shown one
    /// again. Its session stays in the file until a new one is written over it.
    pub fn add_machine(&mut self) {
        self.machines.open = false;
        self.machines.removing = None;
        self.read_machines();
        self.park();
        self.screen = Screen::Pairing(Box::default());
        self.tell_menu_bar();
    }

    /// From the pairing screen to the server that was shown before it.
    pub fn leave_pairing(&mut self, tx: &mut Tx) {
        if let Some(session) = self.store.load() {
            self.show_machine(session, tx);
        }
    }

    /// Keeps a new session and shows its server, with what was written there before.
    pub(super) fn take_session(&mut self, session: Session) {
        let origin = session.origin.clone();
        let kept = self.store.save(&session);
        // What was shown of it has a connection with the old token.
        let id = session.environment_id.clone();
        let mut old = self.machines.take(&id);
        // It writes what it has and no more, before the new screen reads.
        if let Some(old) = &mut old {
            old.stop_keeping();
        }
        self.enter(session, old.is_none());
        self.read_machines();
        if self.main().is_none() {
            if let Some(mut old) = old {
                old.keep_unsent_of(&self.store, &id, false);
                self.machines.parked.push((id, old));
            }
            return;
        }
        let Some(main) = self.main_mut() else {
            return;
        };
        if let Some(old) = old {
            let moved = old.origin != origin;
            main.take_over(*old);
            if moved {
                main.hold_launches();
            }
        }
        if let Err(error) = kept {
            let notice = Notice::warning("You will have to pair again").text(error.to_string());
            main.notify(notice.stays());
        }
    }

    /// The answer to whether a saved server may have the new address.
    pub fn answer_replace(&mut self, replace: bool) {
        let now = self.time();
        let Screen::Pairing(pairing) = &mut self.screen else {
            return;
        };
        if matches!(pairing.phase, Phase::Replace { asked, .. } if (0..READING).contains(&(now - asked)))
        {
            return;
        }
        match std::mem::take(&mut pairing.phase) {
            Phase::Replace { session, .. } if replace => self.take_session(*session),
            Phase::Replace { .. } => **pairing = Pairing::default(),
            other => pairing.phase = other,
        }
    }

    /// The server and the thread that are shown: an answer that comes later is for these only.
    #[must_use]
    pub(crate) fn place(&self) -> Place {
        let thread = self.main().and_then(Main::thread_id);
        (self.machines.current.clone(), thread.map(str::to_owned))
    }

    /// A browser that did not open is told of where it was asked for, not on another server's
    /// screen.
    pub(crate) fn browser_did_not_open(&mut self, asked_from: &Place, words: &str) {
        if self.place() == *asked_from
            && let Some(main) = self.main_mut()
        {
            main.sign_in_failed_to(words);
        }
    }

    pub fn ask_to_remove(&mut self, environment_id: Option<&str>) {
        self.machines.removing = environment_id.map(str::to_owned);
    }

    /// Forgets the server and its token on this device.
    pub fn remove_machine(&mut self, environment_id: &str, tx: &mut Tx) {
        self.machines.removing = None;
        if let Err(error) = self.store.remove(environment_id) {
            self.say(format!("Could not remove it: {error}"));
            return;
        }
        drop(self.machines.take(environment_id));
        sweep_copies(&self.store);
        let shown = self.machines.current.as_deref() == Some(environment_id);
        if shown {
            self.machines.current = None;
            self.screen = Screen::Pairing(Box::default());
        }
        // What kept its drafts has ended with its screen, so nothing is written behind this.
        let forgotten = self.store.forget_unsent(environment_id);
        if shown {
            self.tell_menu_bar();
            self.leave_pairing(tx);
        }
        if let Err(error) = forgotten {
            self.say(format!("Its drafts could not be removed: {error}"));
        }
        self.read_machines();
    }

    fn say(&mut self, notice: String) {
        if let Some(main) = self.main_mut() {
            main.notify(Notice::error(notice));
        }
    }

    /// Writes what the screens that are not shown still have to write.
    pub(super) fn flush_parked(&mut self) {
        for (_, main) in &mut self.machines.parked {
            main.flush_unsent();
        }
    }

    /// What the servers that are not shown have said. True when the open list shows other words.
    pub(super) fn hear_parked(&mut self) -> bool {
        let mut changed = false;
        let now = self.time();
        for (_, main) in &mut self.machines.parked {
            // A merge that was confirmed there is not sent late either.
            main.note_time(now);
            changed |= main.hear_while_away();
        }
        changed && self.machines.open
    }
}

impl Main {
    /// What was written and attached on the screen this one takes the place of.
    fn take_over(&mut self, mut old: Main) {
        // What its connections have said by now goes over with the rest.
        old.hear_while_away();
        old.hear_closing();
        // An answer in the field stays with its question; the message comes back.
        old.park();
        // A queued message being edited gives the field back to the thread's own words.
        old.end_queued_edit();
        old.leave_quotes();
        old.stop_writing();
        let open = old.selected.take();
        if let Some(open) = &open
            && !old.draft.text.is_empty()
        {
            let words = old.draft_words();
            old.drafts.insert(open.clone(), words);
        }
        self.take_over_files(&mut old);
        self.drafts = old.drafts;
        self.field = old.field;
        self.places.take_over(old.places);
        self.threads.take_over(old.threads);
        self.unsent.take_over(old.unsent);
        self.issues.take_over(old.issues);
        // Before anything is said here: going to a thread puts away what was said.
        if let Some(open) = open {
            self.switch(&open);
        }
        self.return_unstored();
        self.asks = old.asks;
        for ask in self.asks.values_mut() {
            ask.responding = false;
        }
        if let Server::Live(client) = old.server {
            client.act(Action::Close);
            self.closing = Some(client);
        }
    }

    /// What a replaced connection gives back. True when there was something.
    pub(super) fn hear_closing(&mut self) -> bool {
        let Some(client) = &mut self.closing else {
            return false;
        };
        let events: Vec<_> = std::iter::from_fn(|| client.event()).collect();
        let back = events.into_iter().filter(|event| {
            matches!(
                event,
                Event::Sent { .. } | Event::NotSent { .. } | Event::NotAnswered { .. }
            )
        });
        // Each goes before what is in the field: the last first keeps their order.
        let back: Vec<_> = back.collect();
        let heard = !back.is_empty();
        for event in back.into_iter().rev() {
            self.heard(event);
        }
        heard
    }

    /// [`Main::take_news`] of a server that is not on the screen: nothing scrolls or takes the
    /// keyboard. Without it what it says would pile up.
    fn hear_while_away(&mut self) -> bool {
        let Server::Live(client) = &mut self.server else {
            return false;
        };
        let news = client.news();
        let events: Vec<_> = std::iter::from_fn(|| client.event()).collect();
        let changed = news.is_some() || !events.is_empty();
        if let Some(view) = news {
            self.show_at_once(view);
        }
        for event in events {
            self.heard(event);
        }
        if changed {
            self.keep_unsent();
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use rune::TextEdit;
    use talia_native_client::Store;
    use talia_native_client::thread::Queued;

    use super::*;
    use crate::app::Ask;

    #[test]
    fn a_typed_answer_goes_over_and_can_be_sent_again() {
        let mut old = Main::new(Server::Scripted(Vec::new()));
        let ask = Ask {
            responding: true,
            index: 1,
            ..Ask::default()
        };
        old.asks.insert("request".into(), ask);
        let mut new = Main::new(Server::Scripted(Vec::new()));
        new.take_over(old);
        let ask = &new.asks["request"];
        assert!(!ask.responding);
        assert_eq!(ask.index, 1);
    }

    #[test]
    fn what_was_typed_since_stays_also_where_the_thread_is_closed() {
        let mut main = Main::new(Server::Scripted(Vec::new()));
        main.drafts.insert("t".into(), "typed since".into());
        main.put_back("t", "sent before".into());
        assert_eq!(main.drafts["t"], "sent before\n\ntyped since");
    }

    #[test]
    fn the_threads_own_words_go_over_while_a_queued_message_is_edited() {
        let mut thread = crate::scenes::thread_of(Vec::new(), &[]);
        let queued = Queued {
            run: "run".into(),
            text: "queued words".into(),
            attachments: 0,
            editable: true,
        };
        thread.queued = vec![queued].into();
        let id = thread.id.clone();
        let mut old = Main::new(Server::Scripted(Vec::new()));
        old.selected = Some(id);
        old.view.thread = Some(Arc::new(thread));
        old.draft.replace_text("my own words");
        old.edit_queued("run");
        assert_eq!(&*old.draft.text, "queued words");
        let mut new = Main::new(Server::Scripted(Vec::new()));
        new.take_over(old);
        assert_eq!(new.draft_words(), "my own words");
    }

    #[test]
    fn unsaved_text_of_a_file_goes_over_to_the_screen_paired_again() {
        use talia_native_client::{Action, Event};
        let folder = std::env::temp_dir().join("talia-native-review-no-session");
        let mut app = App::new(Store::new(folder), || 0);
        crate::scenes::tools(&mut app, false);
        let Screen::Main(mut old) = app.screen else {
            unreachable!("the main screen")
        };
        old.open_surface(crate::app::right::Surface::File("notes.txt".into()));
        let Server::Scripted(actions) = &old.server else {
            unreachable!("a script")
        };
        let number = actions.iter().rev().find_map(|action| match action {
            Action::Call { number, call } if call.method == "projects.readFile" => Some(*number),
            _ => None,
        });
        let answer = Ok(serde_json::json!({"contents": "one\n", "truncated": false}));
        old.heard(Event::Answered {
            number: number.expect("a read"),
            answer,
        });
        old.editor_mut("notes.txt").expect("the editor").text = "one two\n".into();
        old.write_file_now("notes.txt");
        assert!(old.editing("notes.txt").expect("the editor").is_unsaved());
        let view = old.view.clone();
        let mut new = Main::new(Server::Scripted(Vec::new()));
        new.take_over(*old);
        new.show_at_once(view);
        assert!(new.thread_row().is_some_and(|row| !row.cwd.is_empty()));
        assert_eq!(
            new.editing("notes.txt")
                .map(|one| one.edit.text.clone())
                .as_deref(),
            Some("one two\n")
        );
    }

    #[test]
    fn a_server_that_is_put_aside_starts_its_writes() {
        use talia_native_client::{Action, Event};
        let folder = std::env::temp_dir().join("talia-native-review-no-session");
        let mut app = App::new(Store::new(folder), || 0);
        crate::scenes::tools(&mut app, false);
        app.machines.current = Some("one".into());
        let main = app.main_mut().expect("the main screen");
        main.open_surface(crate::app::right::Surface::File("notes.txt".into()));
        let reads = |main: &Main| {
            let Server::Scripted(actions) = &main.server else {
                unreachable!("a script")
            };
            let read = |action: &Action| match action {
                Action::Call { number, call } if call.method == "projects.readFile" => {
                    Some(*number)
                }
                _ => None,
            };
            actions.iter().filter_map(read).collect::<Vec<_>>()
        };
        let number = *reads(main).last().expect("a read");
        let answer = Ok(serde_json::json!({"contents": "one\n", "truncated": false}));
        main.heard(Event::Answered { number, answer });
        main.editor_mut("notes.txt").expect("the editor").text = "one two\n".into();
        let before = reads(main).len();
        app.add_machine();
        let parked = app.machines.parked("one").expect("put aside");
        assert_eq!(reads(parked).len(), before + 1);
        assert_eq!(app.unsaved_files_of("one"), ["notes.txt"]);
    }

    #[test]
    fn an_unsent_issue_comment_goes_over() {
        let mut old = Main::new(Server::Scripted(Vec::new()));
        old.write_comment("issue");
        old.issues.comment = TextEdit::new("half a comment");
        let mut new = Main::new(Server::Scripted(Vec::new()));
        new.take_over(old);
        new.write_comment("issue");
        assert_eq!(&*new.issues.comment.text, "half a comment");
    }

    #[test]
    fn a_browser_that_did_not_open_is_told_of_only_where_it_was_asked_for() {
        let folder = std::env::temp_dir().join("talia-native-no-session-here");
        let mut app = App::new(Store::new(folder), || 0);
        app.screen = Screen::Main(Box::new(Main::new(Server::Scripted(Vec::new()))));
        app.machines.current = Some("one".into());
        let asked_from = app.place();
        app.machines.current = Some("other".into());
        app.browser_did_not_open(&asked_from, "no browser");
        assert!(
            app.main()
                .is_some_and(|main| main.sign_in_problem().is_none())
        );
        app.machines.current = Some("one".into());
        app.browser_did_not_open(&asked_from, "no browser");
        let said = app.main().and_then(Main::sign_in_problem);
        assert_eq!(said, Some("no browser"));
    }
}

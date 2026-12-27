//! A saved machine that the person switched off (`Store::switched_off`): it stays saved, with its
//! pairing, its drafts and the copy of its threads, and nothing here connects to it. It has no
//! screen, so nothing of it is in the list or in a notice.
//!
//! [`App::is_switched_off`] is what is asked. [`App::connected`], through which every connection
//! goes, and SSH ask it themselves, whoever wants to connect.

use rune::Tx;
use talia_native_client::machines_map::{Focus, node_id};

use super::machines::Goes;
use super::settings::Page;
use super::{App, Main, Phase, Screen, Server};

/// The answer of [`App::connected`] for one that is off.
pub(super) const OFF: &str = "It is switched off.";

/// What would be lost with the screen of a machine, while that waits to be confirmed.
pub struct Asked {
    pub environment_id: String,
    pub loses: String,
}

impl App {
    /// Whether a person switched this machine off. This computer's own server has no such switch,
    /// as upstream's has none: "Local environment" is what turns that off.
    #[must_use]
    pub fn is_switched_off(&self, environment_id: &str) -> bool {
        self.machines.off.contains(environment_id) && !self.is_this_computer(environment_id)
    }

    /// Whether a saved machine has the switch.
    pub(crate) fn has_switch(&self, environment_id: &str) -> bool {
        !self.is_this_computer(environment_id)
    }

    /// The saved machines that are switched off, by id and name.
    pub(crate) fn switched_off(&self) -> Vec<(String, String)> {
        { self.machines.known.iter() }
            .filter(|one| self.is_switched_off(&one.environment_id))
            .map(|one| (one.environment_id.clone(), one.label.clone()))
            .collect()
    }

    /// Whether it was switched off after the request with this number was sent: what comes of that
    /// is kept, and does not switch it on.
    pub(super) fn is_off_since(&self, environment_id: &str, number: u64) -> bool {
        let sent = self.machines.off_since.get(environment_id);
        self.goes_off(environment_id) && sent.is_some_and(|&sent| number <= sent)
    }

    /// Whether it is switched off, or will be once the store has heard of the press.
    pub(super) fn goes_off(&self, environment_id: &str) -> bool {
        self.is_switched_off(environment_id)
            || (self.machines.going_off.contains(environment_id)
                && !self.is_this_computer(environment_id))
    }

    /// The switch in the row of a machine.
    pub fn press_switch(&mut self, environment_id: &str, tx: &mut Tx) {
        if self.is_switched_off(environment_id) {
            self.switch_on(environment_id, tx);
        } else {
            self.ask_to_switch_off(environment_id, tx);
        }
    }

    /// Switches a machine off, at once unless something on its screen would be lost: then that is
    /// asked, in its row.
    pub fn ask_to_switch_off(&mut self, environment_id: &str, tx: &mut Tx) {
        let Some(loses) = self.lost_with_screen(environment_id) else {
            return self.switch_off(environment_id, tx);
        };
        self.ask_to_remove(None);
        self.show_in_details(Some(Focus::Node(node_id(environment_id))));
        self.machines.switching_off = Some(Asked {
            environment_id: environment_id.to_owned(),
            loses,
        });
        if let Some(main) = self.main_mut()
            && main.settings_page() != Some(Page::Environments)
        {
            main.open_settings(Page::Environments);
        }
    }

    /// The answer. As with a removal, what would be lost is looked up again, and where that is no
    /// longer what the question said, the question says it and waits.
    pub fn answer_switch_off(&mut self, off: bool, tx: &mut Tx) {
        let Some(asked) = self.machines.switching_off.take().filter(|_| off) else {
            return;
        };
        let loses = self.lost_with_screen(&asked.environment_id);
        match loses.filter(|loses| *loses != asked.loses) {
            Some(loses) => self.machines.switching_off = Some(Asked { loses, ..asked }),
            None => self.switch_off(&asked.environment_id, tx),
        }
    }

    /// The question goes with the page it is on. True when one was taken away.
    pub(super) fn drop_unseen_switch(&mut self) -> bool {
        let unseen = self.machines.switching_off.is_some() && { self.main() }
            .and_then(Main::settings_page)
            != Some(Page::Environments);
        if unseen {
            self.machines.switching_off = None;
        }
        unseen
    }

    /// Written down first, so that it is off after whatever comes.
    fn switch_off(&mut self, environment_id: &str, tx: &mut Tx) {
        if !self.has_switch(environment_id) {
            return;
        }
        self.machines.switching_off = None;
        let sent = self.machines.next_number();
        (self.machines.off_since).insert(environment_id.to_owned(), sent);
        self.machines.on_again.remove(environment_id);
        (self.machines.going_off).insert(environment_id.to_owned());
        let id = environment_id.to_owned();
        let of = id.clone();
        self.keep(
            Some(tx),
            move |store| store.switch_off(&of, true),
            move |app, done, tx| {
                // Not when it was paired again meanwhile.
                let still = app.machines.going_off.remove(&id);
                app.read_machines();
                match done {
                    Err(error) => app.say(format!("Could not disconnect server: {error}")),
                    Ok(_) if app.is_switched_off(&id) => app.forget(&id, Goes::Off, tx),
                    // Its session could not be kept, or another running app removed it: there is
                    // nothing that could stay saved while it is off.
                    Ok(false) if still => app.say(
                        "Could not disconnect server: it is not saved on this device.".to_owned(),
                    ),
                    Ok(_) => {}
                }
            },
        );
    }

    /// Switches a machine on again and connects to it. On the pairing screen it is what is shown
    /// then; elsewhere what is shown stays.
    pub fn switch_on(&mut self, environment_id: &str, tx: &mut Tx) {
        let id = environment_id.to_owned();
        let of = id.clone();
        self.machines.going_off.remove(environment_id);
        self.keep(
            Some(tx),
            move |store| store.switch_off(&of, false),
            move |app, done, tx| {
                app.read_machines();
                if let Err(error) = done {
                    app.say(format!("Could not switch it on: {error}"));
                    return;
                }
                let here = matches!(&app.screen, Screen::Pairing(pairing)
                    if !matches!(pairing.phase, Phase::Asking | Phase::Replace { .. }));
                match tx.filter(|_| here) {
                    Some(tx) => app.switch_machine(&id, tx),
                    None => app.connect_next(vec![id], None),
                }
            },
        );
    }

    /// What the copy of its threads waits to write is written before its client ends.
    pub(super) fn keep_copy_of(&mut self, environment_id: &str) {
        if let Some(main) = self.screen_of_mut(environment_id) {
            main.keep_page_heights();
            if let Server::Live(client) = &mut main.server {
                drop(client.keep_now());
            }
        }
    }

    /// The machine that was switched off may have been the one that the store has as the one shown
    /// last: when it is on again, that is still the one that is shown now.
    pub(super) fn remember_shown(&mut self) {
        if let Some(shown) = self.machines.current.clone() {
            self.keep(
                None,
                move |store| store.choose(&shown),
                |app, _, _| app.read_machines(),
            );
        }
    }

    /// What a person pairs or adds is on: they want to use it. The store hears of it as the pairing
    /// is saved.
    pub(super) fn is_on_again(&mut self, environment_id: &str) {
        self.machines.off.remove(environment_id);
        self.machines.off_since.remove(environment_id);
        self.machines.going_off.remove(environment_id);
        let number = self.machines.next_number();
        (self.machines.on_again).insert(environment_id.to_owned(), number);
    }

    /// It was not added after all.
    pub(super) fn is_not_on_again(&mut self, environment_id: &str) {
        if self.machines.on_again.remove(environment_id).is_some() {
            self.read_machines();
        }
    }

    /// Lets go of the machines that another running app switched off, once this one has read that.
    pub(super) fn follow_switches(&mut self, tx: &mut Tx) -> bool {
        let screens = { self.machines.off.iter() }.filter(|id| self.has_screen(id));
        let off: Vec<String> = screens
            .filter(|id| self.is_switched_off(id))
            .cloned()
            .collect();
        for id in &off {
            self.forget(id, Goes::Off, Some(&mut *tx));
        }
        !off.is_empty()
    }

    /// Something leads to a machine that is switched off. It is not switched on by that.
    pub(super) fn say_it_is_off(&mut self, environment_id: &str) {
        let label = { self.name_of(environment_id) }.unwrap_or_else(|| "This server".to_owned());
        self.say(format!(
            "“{label}” is switched off. Switch it on again in Environments."
        ));
    }
}

#[cfg(test)]
mod tests {
    use talia_native_client::{Session, Store};

    use super::*;

    fn session(id: &str, port: u16) -> Session {
        Session {
            origin: format!("http://127.0.0.1:{port}"),
            environment_id: id.to_owned(),
            label: "Studio".to_owned(),
            token: "made-up".into(),
        }
    }

    /// Whoever wants to connect: none gets a screen of it, and none switches it on.
    #[test]
    fn no_way_leads_to_one_that_is_off_but_that_a_person_adds_it() {
        let folder = tempfile::tempdir().expect("a folder");
        let store = Store::new(folder.path());
        store.save(&session("one", 1)).expect("saved");
        store.switch_off("one", true).expect("switched off");
        let mut app = App::new(store.clone(), || 0);
        app.read_machines();
        let off = |app: &App| app.is_switched_off("one") && !app.has_screen("one");
        assert!(off(&app));

        assert!(app.connected(session("one", 1), false).is_err());
        // The account has it at another address, or renews its session.
        app.put_in_place(session("one", 2));
        assert!(off(&app));
        app.connect_next(vec!["one".to_owned()], None);
        assert!(off(&app));
        app.ssh_connect("one");
        assert!(!app.ssh.connecting("one"));
        app.connect_linked("one", "thread");
        let said = app.machines.said().unwrap_or_default().to_owned();
        assert!(said.contains("“Studio” is switched off"), "{said}");
        // The answer to a request of before it was switched off.
        assert!(!app.take_linked(session("one", 1), None));
        assert!(off(&app));
        assert!(store.switched_off().contains("one"));

        app.take_session(session("one", 1));
        assert!(!app.is_switched_off("one") && app.has_screen("one"));
        assert!(store.switched_off().is_empty());
    }

    /// Hears all that was asked of the store by now.
    fn hear(app: &mut App) {
        for _ in 0..5 {
            app.finish_keeping();
            app.hear_keeper(&mut Tx::default());
        }
    }

    /// Another running app holds the lock.
    fn hold(store: &Store) -> Store {
        let mut tries = (0..1_000_000).map(|_| {
            std::thread::yield_now();
            store.try_hold()
        });
        tries.find_map(|held| held).expect("the lock")
    }

    /// Another running app holds the lock, so the store hears of the press only some time after it.
    #[test]
    fn a_session_that_is_saved_right_after_the_press_does_not_switch_it_on() {
        let folder = tempfile::tempdir().expect("a folder");
        let store = Store::new(folder.path());
        let mut app = App::new(store.clone(), || 0);
        app.take_session(session("one", 1));
        hear(&mut app);
        assert!(app.machines.on_again.is_empty());
        let asked = app.machines.next_number();

        let held = hold(&store);
        app.switch_off("one", &mut Tx::default());
        assert!(!app.is_switched_off("one") && app.goes_off("one"));
        // Its session is renewed, and the answers to two requests of before the press come.
        app.save(session("one", 1));
        assert!(!app.take_linked(session("one", 1), None));
        assert!(app.is_off_since("one", asked));
        drop(held);
        hear(&mut app);
        assert!(app.is_switched_off("one") && !app.has_screen("one"));
        assert!(store.switched_off().contains("one"));
        assert_eq!(store.machines().len(), 1);

        // What a person does after it counts, also when the store has not heard of the press yet.
        app.take_session(session("one", 1));
        hear(&mut app);
        let held = hold(&store);
        app.switch_off("one", &mut Tx::default());
        app.take_session(session("one", 1));
        assert!(!app.goes_off("one"));
        drop(held);
        hear(&mut app);
        assert!(!app.is_switched_off("one") && app.has_screen("one"));
        assert!(store.switched_off().is_empty());

        // And the other way round.
        let held = hold(&store);
        app.take_session(session("one", 1));
        app.switch_off("one", &mut Tx::default());
        drop(held);
        hear(&mut app);
        assert!(app.is_switched_off("one") && !app.has_screen("one"));
        assert!(store.switched_off().contains("one"));
    }

    /// This one has not read yet that it is off.
    #[test]
    fn a_session_that_is_saved_does_not_undo_the_switch_of_another_running_app() {
        let folder = tempfile::tempdir().expect("a folder");
        let store = Store::new(folder.path());
        let mut app = App::new(store.clone(), || 0);
        let other = Store::new(folder.path());
        for linked in [false, true] {
            app.take_session(session("one", 1));
            hear(&mut app);
            assert!(app.has_screen("one") && store.switched_off().is_empty());
            other.switch_off("one", true).expect("switched off");
            assert!(!app.is_switched_off("one"));
            if linked {
                assert!(!app.take_linked(session("one", 1), None));
            } else {
                app.save(session("one", 1));
            }
            hear(&mut app);
            assert!(store.switched_off().contains("one"));
            assert!(app.is_switched_off("one"));
            assert!(app.follow_switches(&mut Tx::default()) && !app.has_screen("one"));
        }
    }

    /// Upstream has no such switch for it, so what another device wrote does not hide it.
    #[test]
    fn the_server_of_this_computer_is_never_off() {
        let folder = tempfile::tempdir().expect("a folder");
        let store = Store::new(folder.path());
        store.save(&session("one", 1)).expect("saved");
        store.switch_off("one", true).expect("switched off");
        let mut app = App::new(store, || 0);
        app.read_machines();
        assert!(app.is_switched_off("one"));
        app.take_session(session("one", 1));
        app.show_as_own();
        app.machines.off.insert("one".to_owned());
        assert!(!app.is_switched_off("one") && !app.has_switch("one"));
    }
}

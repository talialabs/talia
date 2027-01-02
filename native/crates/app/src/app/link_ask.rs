//! The dialog of a card that asks for a link (`LinkRequestDialog`), as far as it is about machines
//! this app knows: which one it is, whether it is linked already, and whether the app makes the
//! pairing code there itself.
//!
//! The code is made after "Link", for the machine as it was drawn, and goes into one answer that
//! names it. It is ended whatever the answer is: the server also says yes to a link that failed, and
//! one that was used is not there any more. The steps go through the errands of
//! `app/link_several.rs`.
//!
//! Nothing is linked before the list of links that was asked for with the dialog is there: a machine
//! in it is used as it is linked, and an address in it is replaced, which the dialog says. The first
//! pick is made once (`App::settle_link_pick`).

use talia_native_client::Refusal;
use talia_native_client::access::Secret;
use talia_native_client::handoff_link::Machine;
use talia_native_client::link_request::{self as request, Target};

use super::App;
use super::link::told;
use super::link_one::{Choice, Drawn, Hand, Held, RELINKED, Way};
use super::link_several::{CHANGED, Failure, Step};
use super::pane::PaneId;

/// What the dialog shows now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Shown {
    /// The best match for the agent's words first.
    pub choices: Vec<Choice>,
    /// The agent named neither a machine nor an address.
    pub picks: bool,
    pub target: Target,
    /// The machine it is, where this app knows it.
    pub picked: Option<Choice>,
    /// The link that is there: of the machine, or of what answers at the address.
    pub held: Option<Held>,
    /// None until something is picked, and for one that is linked.
    pub way: Option<Way>,
    /// The code goes to an address and not to a machine this app reaches.
    pub to_address: bool,
    /// What a code is typed for: it goes nowhere else.
    pub key: String,
    pub ready: bool,
}

impl Shown {
    /// The link that is there can be used. One of an address may be of any machine: it is replaced.
    pub(crate) fn linked(&self) -> bool {
        matches!(self.target, Target::Machine(_)) && self.held.is_some()
    }

    pub(crate) fn drawn(&self) -> Drawn {
        Drawn {
            machine: self.picked.as_ref().map(|one| one.machine.clone()),
            held: self.held.clone(),
        }
    }
}

/// An answer that waits for its code, or for the server.
#[derive(Clone, Debug)]
pub(super) struct Wanted {
    /// The server whose agent asked, and the dialog.
    from: String,
    pane: PaneId,
    dialog: u64,
    /// The thread and the card that asked.
    asked: (String, String),
    to: Machine,
    access: String,
}

impl App {
    /// "Review link…" of a card.
    pub(crate) fn review_link(&mut self, item: &str) {
        if let Some(main) = self.main_mut() {
            main.open_peer_link(item);
        }
        self.settle_link_pick();
    }

    /// Picks the machine that the agent's words name, once: when the dialog opens, or when the
    /// first machines are there and nothing was touched before. True when it did.
    pub(crate) fn settle_link_pick(&mut self) -> bool {
        let server = self.shown_server().to_owned();
        let open = { self.server_screen(&server) }.and_then(|main| main.link_cards.dialog());
        let Some(open) = open.filter(|open| open.awaits_pick()) else {
            return false;
        };
        let hint = open.asked.hint.clone();
        let choices = self.link_choices(&server);
        if choices.is_empty() {
            return false;
        }
        let best = request::best(&choices, hint.as_deref(), |one| &one.machine.label);
        let pick = best.map(|one| Target::Machine(one.machine.environment_id.clone()));
        if let Some(main) = self.server_mut(&server) {
            main.settle_peer_pick(pick);
        }
        true
    }

    /// Drops from the open dialog what no longer counts, see [`App::stale_link_choices`]. True when
    /// something changed.
    pub(super) fn tend_asked_choices(&mut self) -> bool {
        let server = self.shown_server().to_owned();
        let open = { self.server_screen(&server) }.and_then(|main| main.link_cards.dialog());
        let Some(open) = open else {
            return false;
        };
        let failed = open.no_code.as_deref();
        let no_code = failed.is_some_and(|id| self.stale_link_choices(true, id).0);
        let by_hand = { open.by_hand.as_deref() }
            .is_some_and(|id| self.stale_link_choices(failed == Some(id), id).1);
        if !no_code && !by_hand {
            return false;
        }
        if let Some(main) = self.server_mut(&server) {
            main.drop_peer_choices(no_code, by_hand);
        }
        true
    }

    /// The open dialog of `server`'s pane with the keyboard.
    pub(crate) fn link_asked(&self, server: &str) -> Option<Shown> {
        let main = self.server_screen(server)?;
        let open = main.link_cards.dialog()?;
        let mut choices = self.link_choices(server);
        let hint = open.asked.hint.as_deref();
        request::rank_by_hint(&mut choices, hint, |one| &one.machine.label);
        // With no machine to pick it is an address.
        let none = || choices.is_empty().then_some(Target::Address);
        let choice = open.pick.clone().or_else(none);
        let machines: Vec<Machine> = choices.iter().map(|one| one.machine.clone()).collect();
        let target = request::target(&open.asked, &machines, choice.as_ref());
        let picked = match &target {
            Target::Machine(id) => { choices.iter() }
                .find(|one| one.machine.environment_id == *id)
                .cloned(),
            _ => None,
        };
        let to_address = target != Target::None && { picked.as_ref() }
            .is_none_or(|one: &Choice| one.machine.urls.is_empty());
        let key = match (&target, to_address) {
            (Target::Machine(id), false) => id.clone(),
            (Target::Machine(id), true) => format!("{id} {}", request::destination(open.address())),
            _ => request::destination(open.address()),
        };
        let links = main.links_since(open.lists);
        let held = match (&target, links) {
            (Target::Machine(id), Some(Ok(_))) => main.link_held(Some(id), ""),
            (Target::Address, Some(Ok(_))) => main.link_held(None, open.address()),
            _ => None,
        };
        let linked = matches!(target, Target::Machine(_)) && held.is_some();
        let some = target != Target::None && !linked;
        let way = some.then(|| {
            match links {
                None => return Way::Unlisted(None),
                Some(Err(why)) => return Way::Unlisted(Some(why.clone())),
                Some(Ok(_)) => {}
            }
            let id = picked.as_ref().map(|one| &one.machine.environment_id);
            let hand = Hand {
                no_code: id.is_some() && open.no_code.as_ref() == id,
                by_hand: id.is_some() && open.by_hand.as_ref() == id,
                typed: !open.code.text.trim().is_empty() && !open.stale(&key),
            };
            self.link_way(hand, picked.as_ref())
        });
        let addressed = !to_address || !open.address().trim().is_empty();
        let typed = !open.code.text.trim().is_empty() && !open.stale(&key);
        let ready = !open.busy
            && main.link_cards.allowed()
            && match &way {
                None => linked,
                Some(Way::Made) => true,
                Some(Way::Typed(_)) => addressed && typed,
                Some(Way::Checking | Way::Away(_) | Way::Unlisted(_)) => false,
            };
        Some(Shown {
            choices,
            picks: open.picks(),
            target,
            picked,
            held,
            way,
            to_address,
            key,
            ready,
        })
    }

    /// "Link" or "Use this link". `drawn`: what stood there when it was pressed. A machine that is
    /// called, reached or linked otherwise by now has to be looked at first.
    pub(crate) fn answer_link(&mut self, drawn: &Drawn) {
        let server = self.shown_server().to_owned();
        let shown = self.link_asked(&server);
        let Some(shown) = shown.filter(|shown| shown.ready && shown.drawn() == *drawn) else {
            return;
        };
        let used = shown.held.clone().filter(|_| shown.linked());
        let machine = shown.picked.map(|one| one.machine);
        let Some(main) = self.server_mut(&server) else {
            return;
        };
        // What is typed stays in the dialog. No code is made on the other machine either, as the
        // answer with it would not arrive.
        if main.no_answer_now().is_some() {
            main.say_no_answer();
            return;
        }
        if let Some(held) = used {
            return main.use_peer_link(&held.id);
        }
        match machine {
            Some(to) if shown.way == Some(Way::Made) => {
                let Some((dialog, asked, access)) = main.wait_for_peer_code() else {
                    return;
                };
                let (pane, maker) = (main.pane(), to.environment_id.clone());
                let wanted = Wanted {
                    from: server,
                    pane,
                    dialog,
                    asked,
                    to,
                    access: access.clone(),
                };
                self.send_errand(&maker, 0, Step::CodeOfAsked(wanted), |main, errand| {
                    main.errand_code(errand, &access);
                });
            }
            machine => main.send_peer_link(machine.filter(|_| !shown.to_address).as_ref()),
        }
    }

    /// What the machine said that was asked for a code: the answer goes out, or the dialog asks for
    /// a code. Where the dialog is gone the code is ended.
    pub(super) fn code_of_asked_came(
        &mut self,
        wanted: Wanted,
        code: Result<(String, Secret), Failure>,
    ) {
        let maker = wanted.to.environment_id.clone();
        let same = { self.known_for_link(&maker) }.is_some_and(|known| known.machine == wanted.to);
        let from = self.server_screen(&wanted.from);
        // No link came to it since the press.
        let linked = from.is_some_and(|main| !main.still_held(&maker, None));
        let waits = from.and_then(|main| {
            main.with_pane(wanted.pane, |main| main.waiting_link(wanted.dialog))
                .flatten()
        });
        let (id, secret) = match code {
            Ok(code) => code,
            Err(why) => {
                if let Some(main) = self.server_mut(&wanted.from) {
                    main.in_pane(wanted.pane, |main| {
                        main.no_peer_code(wanted.dialog, &maker, why);
                    });
                }
                return;
            }
        };
        let waits = waits.filter(|asked| same && !linked && *asked == wanted.asked);
        let call = waits.and_then(|(thread, item)| {
            request::link_machine(&thread, &item, &wanted.to, &wanted.access, secret.reveal())
        });
        let Some(call) = call else {
            self.end_code(&maker, id);
            let why = if same { RELINKED } else { CHANGED };
            return self.asked_came(&wanted, Err(why.to_owned()));
        };
        let from = wanted.from.clone();
        let step = Step::AnswerOfAsked { wanted, code: id };
        self.send_errand(&from, 0, step, |main, errand| {
            main.errand_answer(errand, call, |refusal: Refusal| Failure {
                what: "Could not link",
                why: Some(told(refusal)),
            });
        });
    }

    pub(super) fn answer_of_asked_came(
        &mut self,
        wanted: &Wanted,
        code: String,
        came: Result<(), Failure>,
    ) {
        self.end_code(&wanted.to.environment_id, code);
        let came = came.map_err(|why| why.why.unwrap_or_else(|| why.what.to_owned()));
        self.asked_came(wanted, came);
    }

    fn asked_came(&mut self, wanted: &Wanted, came: Result<(), String>) {
        if let Some(main) = self.server_mut(&wanted.from) {
            main.in_pane(wanted.pane, |main| {
                main.peer_link_answered(wanted.dialog, came);
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use talia_native_client::access::Ask;
    use talia_native_client::{Action, Store};

    use super::super::{Main, Server};
    use super::*;

    /// How many answers went to the card's server, and the codes that were ended.
    fn done(app: &mut App) -> (usize, Vec<String>) {
        let mut actions = |server: &str| {
            let main = app.server_mut(server).expect("a screen");
            let Server::Scripted(actions) = &main.server else {
                unreachable!("a script")
            };
            actions.clone()
        };
        let answers = actions("env-desk").into_iter().filter(
            |one| matches!(one, Action::Call { call, .. } if call.method == request::METHOD),
        );
        let ended = { actions("env-attic").into_iter() }.filter_map(|one| match one {
            Action::Access {
                ask: Ask::RevokeLink { id },
                ..
            } => Some(id),
            _ => None,
        });
        (answers.count(), ended.collect())
    }

    /// An agent on "Desk" asks for "my attic".
    fn asked_for_attic() -> App {
        let folder = std::env::temp_dir().join("talia-native-link-ask-no-session");
        let mut app = App::new(Store::new(folder), || crate::scenes::NOW);
        let (_, fill) = { crate::machines_map_scenes::ALL.iter() }
            .find(|(name, _)| *name == "link-asked")
            .expect("the scene");
        fill(&mut app);
        app
    }

    /// The dialog was opened for one card, and the code comes for `thread` and `card`.
    fn a_code_comes_for(thread: &str, card: &str, later: u64) -> (usize, Vec<String>) {
        let mut app = asked_for_attic();
        let from = app.shown_server().to_owned();
        let shown = app.link_asked(&from).expect("a dialog");
        let main = app.main_mut().expect("the screen");
        let (dialog, asked, access) = main.wait_for_peer_code().expect("it waits");
        assert_eq!(asked, ("t1".to_owned(), "waits".to_owned()));
        let wanted = Wanted {
            from,
            pane: main.pane(),
            dialog: dialog + later,
            asked: (thread.to_owned(), card.to_owned()),
            to: shown.picked.expect("Attic").machine,
            access,
        };
        let code = ("the-code".to_owned(), Secret::new("MADE-UP"));
        app.code_of_asked_came(wanted, Ok(code));
        done(&mut app)
    }

    #[test]
    fn a_code_for_another_thread_or_card_than_the_open_one_is_ended_and_sends_nothing() {
        assert_eq!(a_code_comes_for("t1", "waits", 0), (1, Vec::new()));
        let ended = (0, vec!["the-code".to_owned()]);
        assert_eq!(a_code_comes_for("t2", "waits", 0), ended);
        assert_eq!(a_code_comes_for("t1", "another", 0), ended);
        // The same card, whose dialog was closed and opened again.
        assert_eq!(a_code_comes_for("t1", "waits", 1), ended);
    }

    /// The dialog opens before this app knows a machine, and then they come. What is picked.
    fn machines_come_after(touch: impl FnOnce(&mut Main)) -> Option<Target> {
        let mut app = asked_for_attic();
        let known = app.machines.known.clone();
        app.machines
            .known
            .retain(|one| one.environment_id == "env-desk");
        app.review_link("waits");
        let server = app.shown_server().to_owned();
        let shown = app.link_asked(&server).expect("a dialog");
        assert_eq!((shown.choices.len(), shown.target), (0, Target::Address));
        touch(app.main_mut().expect("the screen"));
        app.machines.known = known;
        app.settle_link_pick();
        let main = app.main().expect("the screen");
        main.link_cards.dialog().expect("a dialog").pick.clone()
    }

    #[test]
    fn machines_that_come_later_are_not_picked_under_an_open_list() {
        let attic = Target::Machine("env-attic".to_owned());
        assert_eq!(machines_come_after(|_| ()), Some(attic));
        let listed = machines_come_after(Main::toggle_link_access);
        assert_eq!(listed, Some(Target::Address));
    }
}

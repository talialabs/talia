//! The dialog of a card that asks for a link (`LinkRequestDialog`), as far as it is about machines
//! this app knows: which one it is, whether it is linked already, and whether the app makes the
//! pairing code there itself.
//!
//! The code is made after "Link", for the machine as it was drawn, and goes into one answer that
//! names it. It is ended whatever the answer is: the server also says yes to a link that failed, and
//! one that was used is not there any more. The steps go through the errands of
//! `app/link_several.rs`.

use talia_native_client::Refusal;
use talia_native_client::access::Secret;
use talia_native_client::handoff_link::Machine;
use talia_native_client::link_request::{self as request, Target};

use super::App;
use super::link::told;
use super::link_one::{Choice, Hand, Way};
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
    /// None until something is picked, and for one that is linked.
    pub way: Option<Way>,
    /// The code goes to an address and not to a machine this app reaches.
    pub to_address: bool,
    /// What a code is typed for: it goes nowhere else.
    pub key: String,
    pub ready: bool,
}

impl Shown {
    /// The link that is there can be used.
    pub(crate) fn linked(&self) -> bool {
        self.picked.as_ref().is_some_and(|one| one.linked)
    }
}

/// An answer that waits for its code, or for the server.
#[derive(Clone, Debug)]
pub(super) struct Wanted {
    /// The server whose agent asked, and the dialog.
    from: String,
    pane: PaneId,
    dialog: u64,
    to: Machine,
    access: String,
}

impl App {
    /// The open dialog of `server`'s pane with the keyboard.
    pub(crate) fn link_asked(&self, server: &str) -> Option<Shown> {
        let main = self.server_screen(server)?;
        let open = main.link_cards.dialog()?;
        let mut choices = self.link_choices(server);
        let hint = open.asked.hint.as_deref();
        request::rank_by_hint(&mut choices, hint, |one| &one.machine.label);
        let picks = open.asked.url.is_none() && open.asked.machine.is_none();
        // With no machine to pick it is an address.
        let first = || match choices.first() {
            None => Some(Target::Address),
            Some(one) => request::fits(&one.machine.label, hint)
                .then(|| Target::Machine(one.machine.environment_id.clone())),
        };
        let choice = open.pick.clone().or_else(first);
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
        let linked = picked.as_ref().is_some_and(|one| one.linked);
        let some = target != Target::None && !linked;
        let way = some.then(|| {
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
                Some(Way::Checking | Way::Away(_)) => false,
            };
        Some(Shown {
            choices,
            picks,
            target,
            picked,
            way,
            to_address,
            key,
            ready,
        })
    }

    /// "Link" or "Use this link". `drawn`: the machine that stood there when it was pressed. One
    /// that is called or reached otherwise by now has to be looked at first.
    pub(crate) fn answer_link(&mut self, drawn: Option<&Machine>) {
        let server = self.shown_server().to_owned();
        let Some(shown) = self.link_asked(&server).filter(|shown| shown.ready) else {
            return;
        };
        let linked = shown.linked();
        let machine = shown.picked.map(|one| one.machine);
        if machine.as_ref() != drawn {
            return;
        }
        let Some(main) = self.server_mut(&server) else {
            return;
        };
        match machine {
            Some(to) if linked => main.use_peer_link(&to.environment_id),
            Some(to) if shown.way == Some(Way::Made) => {
                let Some((dialog, access)) = main.wait_for_peer_code() else {
                    return;
                };
                let (pane, maker) = (main.pane(), to.environment_id.clone());
                let wanted = Wanted {
                    from: server,
                    pane,
                    dialog,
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
        let call = from.and_then(|main| {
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
        let call = { call.filter(|_| same) }.and_then(|(thread, item)| {
            request::link_machine(&thread, &item, &wanted.to, &wanted.access, secret.reveal())
        });
        let Some(call) = call else {
            self.end_code(&maker, id);
            return self.asked_came(&wanted, Err(CHANGED.to_owned()));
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

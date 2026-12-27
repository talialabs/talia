//! Linking one machine by picking it (`LinkEnvironmentDialog`, `linkPairing`): the dialog of
//! `app/linking.rs` lists the machines this app knows, and where the app may, it makes the pairing
//! code there itself. Then nothing is typed.
//!
//! The code is made for the machine that was picked, goes into one `peerLinks.link` that names it,
//! and is kept nowhere. What is kept is its id. A code that was not sent yet when the dialog goes is
//! ended; one that was sent is ended only if the link fails. A link that is there already is
//! replaced, so nothing is made before the list of links that was asked for with the dialog is there,
//! and the dialog says which one it is. The steps go through the errands of `app/link_several.rs`.

use talia_native_client::connection::State as Connection;
use talia_native_client::handoff::Link;
use talia_native_client::handoff_link::{Machine, urls};
use talia_native_client::link_batch::{Blocked, Known, Links, blocked};
use talia_native_client::linking::destination;
use talia_native_client::offline::details::advice;
use talia_native_client::offline::{awaiting, headline};
use talia_native_client::settings::Machine as Sign;

use super::link_several::{CHANGED, Failure, Step};
use super::linking::Pick;
use super::{App, Main};

pub(super) const RELINKED: &str = "What is linked is not known to be the same since you pressed \
                                   Link, so nothing was linked. Look at it and link it again.";

/// How the machine that was picked gets its code (`LinkPairing`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Way {
    /// This app makes it there.
    Made,
    /// It is not known yet whether it may.
    Checking,
    /// It cannot now, as it is not connected there.
    Away(Away),
    /// The person brings one, with the reason where there is one to say.
    Typed(Option<String>),
    /// It is not known what is linked already: the list is awaited, or failed for this reason.
    Unlisted(Option<String>),
}

/// A link that is there, which another one replaces.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Held {
    pub id: String,
    pub label: String,
    /// In words.
    pub access: &'static str,
}

/// What stood in the dialog when a button was pressed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Drawn {
    pub machine: Option<Machine>,
    pub held: Option<Held>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Away {
    pub title: String,
    pub detail: Option<String>,
    /// "Reconnect" may help.
    pub reconnect: bool,
}

/// What the person did about a code.
#[derive(Clone, Copy, Debug)]
pub(super) struct Hand {
    /// This app could not make one there.
    pub no_code: bool,
    /// "Use a pairing code instead".
    pub by_hand: bool,
    pub typed: bool,
}

/// A machine of the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Choice {
    pub machine: Machine,
    pub sign: Sign,
    /// It is linked already: another link renews that.
    pub linked: bool,
    pub connected: bool,
    /// Only the account has it, and not this app.
    pub of_account: bool,
}

/// What the dialog shows now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Shown {
    pub choices: Vec<Choice>,
    pub picked: Option<Choice>,
    /// The link to it that is there.
    pub held: Option<Held>,
    /// None until something is picked.
    pub way: Option<Way>,
    /// The address is typed.
    pub address: bool,
    pub ready: bool,
}

impl Shown {
    pub(crate) fn drawn(&self) -> Drawn {
        Drawn {
            machine: self.picked.as_ref().map(|one| one.machine.clone()),
            held: self.held.clone(),
        }
    }
}

/// A link that waits for its code, or for its answer.
#[derive(Clone, Debug)]
pub(super) struct One {
    /// The machine that links, and its dialog.
    from: String,
    form: u64,
    to: Machine,
    /// The link that it replaces, as the dialog said.
    held: Option<Held>,
    access: &'static str,
}

impl Main {
    /// The link of this server to a machine, or to what answers at an address.
    pub(super) fn link_held(&self, id: Option<&str>, address: &str) -> Option<Held> {
        let links = self.handoff.links.as_ref()?.as_ref().ok()?;
        let goes = destination(address);
        let there = |one: &&Link| {
            let same = one.urls.iter().any(|url| destination(url) == goes);
            one.status != "expired"
                && (id == Some(one.environment_id.as_str()) || (!goes.is_empty() && same))
        };
        links.iter().find(there).map(|one| Held {
            id: one.environment_id.clone(),
            label: one.label.clone(),
            access: one.access_words(),
        })
    }

    /// Whether the link to a machine is the one that was drawn, or none as it was then.
    pub(super) fn still_held(&self, id: &str, drawn: Option<&Held>) -> bool {
        matches!(self.handoff.links, Some(Ok(_))) && self.link_held(Some(id), "").as_ref() == drawn
    }

    /// "Try again" where the list of links failed.
    pub fn ask_links_anew(&mut self) {
        self.handoff.links = None;
        self.ask_links();
    }
}

impl App {
    /// The machines that `server` can be linked to: the saved ones in the order of their list, then
    /// those that only the account has (`linkableMachines`).
    pub(super) fn link_choices(&self, server: &str) -> Vec<Choice> {
        let links = { self.server_screen(server) }.and_then(|main| main.handoff.links.as_ref());
        let links = { links }.and_then(|links| links.as_ref().ok());
        let linked = |id: &str| {
            links.is_some_and(|all| {
                { all.iter() }.any(|one| one.environment_id == id && one.status != "expired")
            })
        };
        let saved = self.machines.known.iter().filter_map(|one| {
            let known = self.known_for_link(&one.environment_id)?;
            let sign = { self.screen_of(&one.environment_id) }
                .map_or_else(Sign::default, |main| main.drawn_config().machine());
            Some(Choice {
                sign,
                linked: linked(&one.environment_id),
                connected: known.connected,
                of_account: false,
                machine: known.machine,
            })
        });
        let is_saved =
            |id: &str| { self.machines.known.iter() }.any(|one| one.environment_id == id);
        let of_account = { self.not_added().into_iter() }
            .filter(|one| !is_saved(&one.linked.environment_id))
            .map(|one| Choice {
                sign: Sign::default(),
                linked: linked(&one.linked.environment_id),
                connected: false,
                of_account: true,
                machine: Machine {
                    environment_id: one.linked.environment_id.clone(),
                    label: one.label().to_owned(),
                    urls: urls(&serde_json::Value::Null, &[&one.linked.origin]),
                },
            });
        { saved.chain(of_account) }
            .filter(|one| one.machine.environment_id != server)
            .collect()
    }

    /// The open dialog of `server`.
    pub(crate) fn link_form(&self, server: &str) -> Option<Shown> {
        let main = self.server_screen(server)?;
        let form = main.handoff.link.form.as_ref()?;
        let choices = self.link_choices(server);
        let picked = match &form.pick {
            Some(Pick::Machine { id, .. }) => { choices.iter() }
                .find(|one| one.machine.environment_id == *id)
                .cloned(),
            _ => None,
        };
        // One that is no longer in the list has no address here either.
        let some = form.pick.is_some() || choices.is_empty();
        let address =
            some && { picked.as_ref() }.is_none_or(|one: &Choice| one.machine.urls.is_empty());
        let hand = Hand {
            no_code: form.no_code,
            by_hand: form.by_hand,
            typed: !form.code.text.trim().is_empty(),
        };
        let links = main.links_since(form.lists);
        let way = some.then(|| match links {
            None => Way::Unlisted(None),
            Some(Err(why)) => Way::Unlisted(Some(why.clone())),
            Some(Ok(_)) => self.link_way(hand, picked.as_ref()),
        });
        let typed = if address {
            form.address.text.as_str()
        } else {
            ""
        };
        let held = { links.and_then(|links| links.as_ref().ok()) }
            .and_then(|_| main.link_held(form.to().map(|(id, _)| id), typed));
        let ready = !form.busy
            && main.may_link()
            && match &way {
                Some(Way::Made) => true,
                Some(Way::Typed(_)) => form.typed(address),
                _ => false,
            };
        Some(Shown {
            choices,
            picked,
            held,
            way,
            address,
            ready,
        })
    }

    /// How the picked machine gets its code. None is picked where an address is typed.
    pub(super) fn link_way(&self, hand: Hand, picked: Option<&Choice>) -> Way {
        let known = { picked.filter(|one| !one.of_account) }
            .and_then(|one| self.known_for_link(&one.machine.environment_id));
        let Some(known) = known else {
            return Way::Typed(None);
        };
        let label = &known.machine.label;
        // Whether there is a link is said beside it: one that is there can be renewed.
        let own = match blocked(&Links::Loaded(Vec::new()), &known) {
            Some(Blocked::NotConnected) => Way::Away(self.link_away(&known)),
            Some(Blocked::MayUnknown) => Way::Checking,
            Some(Blocked::NoAccess) => Way::Typed(Some(format!(
                "Your session on {label} cannot create pairing codes."
            ))),
            Some(Blocked::NoCodes) => {
                Way::Typed(Some(format!("{label} cannot create codes for links.")))
            }
            Some(_) => Way::Typed(None),
            None if hand.no_code => Way::Typed(None),
            None => Way::Made,
        };
        match own {
            Way::Typed(_) => own,
            // One that was typed is used, whatever this app could do by now.
            _ if hand.typed => Way::Typed(None),
            Way::Made => own,
            _ if hand.by_hand => Way::Typed(None),
            _ => own,
        }
    }

    /// What no longer counts of the person's and the app's choices about a machine's code, as that
    /// comes and goes (`staleLinkChoices`). First that no code could be made there: not once it is
    /// away, so that it is tried again when it is back. Then that a code is typed instead: not once
    /// the app can make one, so that a later outage says "Reconnect".
    pub(super) fn stale_link_choices(&self, no_code: bool, id: &str) -> (bool, bool) {
        let Some(known) = self.known_for_link(id) else {
            return (false, false);
        };
        let why = blocked(&Links::Loaded(Vec::new()), &known);
        let away = why == Some(Blocked::NotConnected);
        (away, why.is_none() && !no_code)
    }

    /// Drops them from the open dialogs. True when something changed.
    pub(crate) fn tend_link_choices(&mut self) -> bool {
        let stale = |server: String| {
            let form = { self.server_screen(&server) }?
                .handoff
                .link
                .form
                .as_ref()?;
            let Some(Pick::Machine { id, .. }) = &form.pick else {
                return None;
            };
            let (no_code, by_hand) = self.stale_link_choices(form.no_code, id);
            let stale = (no_code && form.no_code, by_hand && form.by_hand);
            (stale.0 || stale.1).then_some((server, stale))
        };
        let all: Vec<_> = { self.all_servers().into_iter() }
            .filter_map(stale)
            .collect();
        for (server, (no_code, by_hand)) in &all {
            let main = self.server_mut(server);
            if let Some(form) = main.and_then(|main| main.handoff.link.form.as_mut()) {
                form.no_code &= !no_code;
                form.by_hand &= !by_hand;
            }
        }
        !all.is_empty() | self.tend_asked_choices()
    }

    /// Why this app is not connected to a machine, as its row in "Environments" says it.
    fn link_away(&self, known: &Known) -> Away {
        let (id, label) = (&known.machine.environment_id, &known.machine.label);
        let plain = |title: String| Away {
            title,
            detail: None,
            reconnect: false,
        };
        if self.is_switched_off(id) {
            // The switch would show that machine, and this dialog would go.
            return Away {
                detail: Some(
                    "Switch it on under Environments to link it without a pairing code.".to_owned(),
                ),
                ..plain(format!("{label} is switched off in this app."))
            };
        }
        let screen = self.screen_of(id);
        if let Some(main) = screen
            && let Some(why) = main.why_unconnected()
            && !self.ssh.connecting(id)
        {
            if main.awaits_approval() {
                return plain(format!("{}.", awaiting(label)));
            }
            let given_up = matches!(main.view.connection, Connection::Blocked { .. });
            return Away {
                title: format!("{}.", headline(label, why)),
                detail: Some(advice(label, why, given_up)),
                reconnect: true,
            };
        }
        match screen {
            Some(_) => plain(format!("Connecting to {label}…")),
            None => plain(format!("This app is not connected to {label}.")),
        }
    }

    /// "Link" of the dialog. `drawn`: what stood there when it was pressed. A machine that is called
    /// or reached otherwise by now, or linked otherwise, has to be looked at first.
    pub(crate) fn link_from_form(&mut self, server: &str, drawn: &Drawn) {
        let shown = self.link_form(server);
        let Some(shown) = shown.filter(|shown| shown.ready && shown.drawn() == *drawn) else {
            return;
        };
        let (machine, held) = (shown.picked.map(|one| one.machine), shown.held);
        let made = shown.way == Some(Way::Made);
        let Some(main) = self.server_mut(server) else {
            return;
        };
        match machine {
            Some(to) if made => {
                let Some((form, access)) = main.wait_for_code() else {
                    return;
                };
                let maker = to.environment_id.clone();
                let one = One {
                    from: server.to_owned(),
                    form,
                    to,
                    held,
                    access,
                };
                self.send_errand(&maker, 0, Step::CodeOfOne(one), |main, errand| {
                    main.errand_code(errand, access);
                });
            }
            machine => main.send_typed(machine.filter(|_| !shown.address).as_ref()),
        }
    }

    /// What the machine said that was asked for a code: the link is made, or the dialog says that
    /// one has to be typed. Where the dialog is gone the code is ended.
    pub(super) fn code_of_one_came(
        &mut self,
        one: One,
        code: Result<(String, talia_native_client::access::Secret), Failure>,
    ) {
        let maker = one.to.environment_id.clone();
        let waits =
            { self.server_screen(&one.from) }.is_some_and(|main| main.waits_for_code(one.form));
        let same = { self.known_for_link(&maker) }.is_some_and(|known| known.machine == one.to);
        let (id, secret) = match code {
            Ok(code) => code,
            Err(why) => {
                if let Some(main) = self.server_mut(&one.from).filter(|_| waits) {
                    main.no_code_came(one.form, why);
                }
                return;
            }
        };
        let linked = { self.server_screen(&one.from) }
            .is_some_and(|main| main.still_held(&maker, one.held.as_ref()));
        if !waits || !same || !linked {
            self.end_code(&maker, id);
            let why = if same { RELINKED } else { CHANGED };
            if let Some(main) = self.server_mut(&one.from).filter(|_| waits) {
                main.link_came(one.form, &one.to.label, Err(Failure::not_linked(why)));
            }
            return;
        }
        let (from, to, access) = (one.from.clone(), one.to.clone(), one.access);
        let step = Step::LinkOfOne { one, code: id };
        self.send_errand(&from, 0, step, |main, errand| {
            main.errand_link(errand, &to, &secret, access);
        });
    }

    pub(super) fn link_of_one_came(&mut self, one: &One, code: String, came: Result<(), Failure>) {
        if came.is_err() {
            self.end_code(&one.to.environment_id, code);
        }
        if let Some(main) = self.server_mut(&one.from) {
            main.link_came(one.form, &one.to.label, came);
        }
    }
}

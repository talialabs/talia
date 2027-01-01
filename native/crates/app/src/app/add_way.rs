//! "Add route" in the list of the ways to a saved server (`AddEnvironmentDialog.tsx` with its
//! `targetEnvironment`): the pairing page for one more way to this server alone. What answers there
//! has to say that it is this server before the code is used, no way that is saved gives its place,
//! and the server's screen goes on as it is.

use rune::Tx;
use talia_native_client::routes::same_address;
use talia_native_client::ssh::{Saved, Target};
use talia_native_client::{Added, Session};

use super::notices::Notice;
use super::outside::ByHand;
use super::settings::Page;
use super::ssh::Up;
use super::unwritten::{Change, Taken};
use super::{App, Phase, Screen, machines};

/// The address that was given is saved. The way there keeps its sign-in: "Pair again" is for one
/// that was refused.
pub(super) const KNOWN: &str = "This machine already has a route at that address.";
pub(crate) const OVER_SSH: &str =
    "This machine already has a route over SSH. Remove that one first to add another.";
const NOT_NOW: &str =
    "The route over Talia Connect is being changed at this moment. Try again in a moment.";
pub(super) const GONE: &str =
    "This machine is not saved any more. Add it as its own environment instead.";

/// How a way that was added goes over SSH: where to, and the connection that was made for it.
pub(super) type Tunnel = (Target, Box<Up>);

impl machines::State {
    /// Whether the server is saved with a way at this address.
    pub(super) fn has_way_at(&self, environment_id: &str, origin: &str) -> bool {
        let ways = self.ways.get(environment_id);
        ways.is_some_and(|ways| ways.iter().any(|way| same_address(way, origin)))
    }
}

impl App {
    /// The pairing page, for one more way to this server.
    pub fn add_route(&mut self, environment_id: &str) {
        // The app looks after that one itself.
        if self.is_this_computer(environment_id) {
            return;
        }
        let Some(label) = self.name_of(environment_id) else {
            return;
        };
        let by_hand = ByHand::Route(environment_id.to_owned());
        if { self.main_mut() }.is_some_and(|main| main.ask_before_pairing(by_hand)) {
            return;
        }
        self.add_environment(None);
        if let Screen::Pairing(pairing) = &mut self.screen {
            pairing.expected = Some((environment_id.to_owned(), label));
            pairing.adds_route = true;
        }
    }

    /// What a saved server is called: its screen hears of a new name before the list is read again.
    pub(super) fn name_of(&self, environment_id: &str) -> Option<String> {
        let mut known = self.machines.known.iter();
        let saved = known.find(|one| one.environment_id == environment_id)?;
        let screen = self.screen_of(environment_id);
        let named = screen.map(|main| &main.environment);
        let named = named.filter(|name| !name.is_empty());
        Some(named.unwrap_or(&saved.label).clone())
    }

    /// The server that the page adds a way to.
    pub(crate) fn adds_route_to(&self) -> Option<&str> {
        let Screen::Pairing(pairing) = &self.screen else {
            return None;
        };
        let (id, _) = pairing.expected.as_ref().filter(|_| pairing.adds_route)?;
        Some(id)
    }

    /// Whether the server is saved with a way over SSH: this app keeps how to get there once for
    /// each.
    pub(crate) fn has_way_over_ssh(&self, environment_id: &str) -> bool {
        self.place_of_ssh(environment_id).is_some()
    }

    /// Why a server gets no way over SSH: another running app may have changed it meanwhile.
    pub(super) fn takes_no_way_over_ssh(&mut self, environment_id: &str) -> Option<&'static str> {
        self.read_machines();
        if self.has_way_over_ssh(environment_id) {
            return Some(OVER_SSH);
        }
        self.name_of(environment_id).is_none().then_some(GONE)
    }

    /// Whether the pairing page waits for an answer.
    pub(crate) fn asks_to_pair(&self) -> bool {
        matches!(&self.screen, Screen::Pairing(pairing) if pairing.phase == Phase::Asking)
    }

    /// Whether the page offers the way over the account.
    pub(crate) fn offers_account_way(&self) -> bool {
        let Some(id) = self.adds_route_to() else {
            return false;
        };
        let mut listed = self.not_added().into_iter();
        listed.any(|one| one.linked.environment_id == id && one.other_version.is_none())
    }

    /// "Add Talia Connect" on the page, which is left once that is saved.
    pub fn add_account_way(&mut self, tx: &mut Tx) {
        let Some(id) = self.adds_route_to().map(str::to_owned) else {
            return;
        };
        if self.asks_to_pair() || self.ssh.adding() {
            return;
        }
        // Another running app may have removed it: it would come back with that way alone.
        self.read_machines();
        let gone = self.name_of(&id).is_none();
        if let Screen::Pairing(pairing) = &mut self.screen {
            pairing.phase = match gone {
                true => Phase::Refused(GONE.to_owned()),
                false => Phase::Asking,
            };
        }
        if gone {
            return;
        }
        if !self.begin_of_account(&id) {
            self.account_way_ended(&id, Err(NOT_NOW.to_owned()), Some(tx));
        }
    }

    /// What came of the way over the account, for the page that asked for it. False when that is
    /// not there.
    pub(super) fn account_way_ended(
        &mut self,
        id: &str,
        ended: Result<(), String>,
        tx: Option<&mut Tx>,
    ) -> bool {
        if !self.waits_for_way(id, false) {
            return false;
        }
        match (ended, &mut self.screen) {
            (Ok(()), _) => self.leave_route_page(tx),
            (Err(words), Screen::Pairing(pairing)) => pairing.phase = Phase::Refused(words),
            (Err(_), Screen::Main(_)) => {}
        }
        true
    }

    /// Keeps a way that was just paired, as one more to its server. Nobody need be on the page any
    /// more (`left`): the code is used up, so the way is kept all the same, as the web app does. It
    /// switches the server on, unless that was switched off after the request with this `number`.
    pub(super) fn take_way(
        &mut self,
        session: Session,
        tunnel: Option<Tunnel>,
        (left, number): (bool, u64),
    ) {
        let stays_off = self.is_off_since(&session.environment_id, number);
        self.ssh.keeps |= tunnel.is_some() && !left;
        if left && tunnel.is_some() {
            self.ssh.keeps_aside.insert(session.environment_id.clone());
        }
        let made = self.machines.times_paired(&session.environment_id);
        let saved = session.clone();
        let taken = Taken::default();
        let change = Change::AddWay {
            environment_id: session.environment_id.clone(),
            origin: session.origin.clone(),
            taken: taken.clone(),
        };
        self.keep_change(
            change,
            None,
            move |store| {
                let added = store.add_way(&saved);
                let is_kept = matches!(added, Ok(Added::Saved));
                taken.note(is_kept);
                // It is kept also where the server cannot be switched on.
                let on = match is_kept && !stays_off {
                    true => store.switch_off(&saved.environment_id, false).map(drop),
                    false => Ok(()),
                };
                (added, on)
            },
            move |app, (added, on), tx| {
                let id = &session.environment_id;
                let over_ssh = tunnel.is_some();
                app.ssh.keeps &= !over_ssh || left;
                if left && over_ssh {
                    app.ssh.keeps_aside.remove(id);
                }
                let on_page = !left && app.waits_for_way(id, over_ssh);
                app.read_machines();
                if !matches!(added, Ok(Added::Saved)) {
                    app.newer_one_came(id, &session.origin, false);
                }
                let words = match added {
                    Ok(Added::Saved) => {
                        app.note_an_hour(&session);
                        app.added_way_stays(&session, |app| match tunnel {
                            Some(tunnel) => app.hold_added_tunnel(&session, tunnel),
                            None => Ok(()),
                        })
                        .err()
                    }
                    Ok(Added::Known) => Some(KNOWN.to_owned()),
                    Ok(Added::OverSsh) => Some(OVER_SSH.to_owned()),
                    // Removed by the person, who left the page before.
                    Ok(Added::Gone) if !on_page => return,
                    Ok(Added::Gone) => Some(GONE.to_owned()),
                    Err(error) => Some(format!("The route could not be saved: {error}")),
                };
                if let Some(words) = words {
                    return app.route_not_added(id, words, on_page, over_ssh);
                }
                // Paired anew meanwhile: that connection asks for the tokens itself.
                if app.machines.times_paired(id) == made && on.is_ok() {
                    app.begin_added_way(session.clone());
                } else {
                    app.tell_ways(id);
                }
                if on_page {
                    app.leave_route_page(tx);
                }
                app.say_route_added(id, over_ssh);
                if let Err(error) = on
                    && let Some(label) = app.name_of(id)
                {
                    let title = format!("{label} could not be switched on");
                    app.notify_shown(Notice::error(title).text(error.to_string()));
                }
            },
        );
    }

    /// Whether the page is there that this way was asked on. Another one, opened since, has asked
    /// for nothing yet.
    fn waits_for_way(&self, environment_id: &str, over_ssh: bool) -> bool {
        self.adds_route_to() == Some(environment_id)
            && match &self.screen {
                Screen::Pairing(_) if over_ssh => self.ssh.form.is_some(),
                Screen::Pairing(pairing) => {
                    pairing.phase == Phase::Asking && pairing.asked.is_none()
                }
                Screen::Main(_) => false,
            }
    }

    /// The store has the way. An older sign-in at its address goes only once `hold` has what the way
    /// needs besides: without that it is taken out again ([`App::take_way_back`]).
    pub(super) fn added_way_stays(
        &mut self,
        session: &Session,
        hold: impl FnOnce(&mut Self) -> Result<(), String>,
    ) -> Result<(), String> {
        let stays = hold(self);
        self.newer_one_came(&session.environment_id, &session.origin, stays.is_ok());
        stays
    }

    /// Takes a way out of the store that was just added. An older sign-in at its address is good
    /// again after that.
    pub(super) fn take_way_back(&mut self, session: &Session) {
        let (of, way) = (session.environment_id.clone(), session.origin.clone());
        let change = Change::RemoveWay {
            environment_id: of.clone(),
            origin: way.clone(),
        };
        self.keep_change(
            change,
            None,
            move |store| store.remove_way(&of, &way),
            |app, _, _| {
                app.read_machines();
                app.save_asked_again();
            },
        );
    }

    /// Notes how the server is reached, and leads its door there. A way that this device could not
    /// follow again is not kept.
    fn hold_added_tunnel(&mut self, session: &Session, (target, up): Tunnel) -> Result<(), String> {
        let id = &session.environment_id;
        let written = Saved::change(&self.store, |all| {
            all.machines.insert(id.clone(), target.clone());
        });
        if let Err(error) = written {
            self.take_way_back(session);
            return Err(format!("Could not save SSH settings: {error}"));
        }
        self.ssh_hold(id, target, *up);
        Ok(())
    }

    fn route_not_added(&mut self, id: &str, words: String, on_page: bool, over_ssh: bool) {
        match (&mut self.screen, &mut self.ssh.form) {
            (_, Some(form)) if on_page && over_ssh => form.problem = Some(words),
            (Screen::Pairing(pairing), _) if on_page => pairing.phase = Phase::Refused(words),
            _ => {
                let label = self.name_of(id).unwrap_or_else(|| "a machine".to_owned());
                let title = format!("The route to {label} was not added");
                self.notify_shown(Notice::error(title).text(words));
            }
        }
    }

    fn say_route_added(&mut self, id: &str, over_ssh: bool) {
        let Some(label) = self.name_of(id) else {
            return;
        };
        let target = self.ssh.target(id).filter(|_| over_ssh);
        let words = match target {
            Some(target) => format!(
                "{label} can now be reached over SSH {}.",
                target.destination()
            ),
            None => format!("{label} now has another way to connect."),
        };
        self.notify_shown(Notice::success("Route added").text(words));
    }

    /// Back to the list on which "Add route" was pressed.
    fn leave_route_page(&mut self, tx: Option<&mut Tx>) {
        let back = self.machines.return_to.take();
        self.machines.turn += 1;
        self.machines.said = None;
        let back = back
            .filter(|id| self.machines.parked(id).is_some())
            .or_else(|| {
                let last = self.machines.every_parked_by_id().last();
                last.map(|(id, _)| id.to_owned())
            });
        if back.is_none_or(|id| !self.show_parked(&id, tx)) {
            self.screen = Screen::Pairing(Box::default());
            return;
        }
        if let Some(main) = self.main_mut()
            && main.settings_page() != Some(Page::Environments)
        {
            main.open_settings(Page::Environments);
        }
    }
}

//! Talia Connect in the window. This is the one place that says whether somebody is signed in to
//! it, and as whom ([`App::connect_who`]), and that opens the sign-in ([`App::sign_in_to_connect`]).
//!
//! The machines of the account become saved servers by themselves (`adoptDiscoveredEnvironments` in
//! upstream's `client-runtime/src/connection/layer.ts`) and go with the sign-in. One that is saved
//! already, by pairing or over SSH, stays as it is, and one that the person removed stays away until
//! it is added again or somebody signs in anew.

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

use rune::Tx;
use talia_native_client::Machine;
use talia_native_client::connect::{
    self, Account, Listed, Place, Reach, Refusal, Roster, SignIn, Step, over_connect,
};
use talia_native_client::first_run::{Marker, Status};

use super::notices::Notice;
use super::settings::Page;
use super::{App, Main, Phase, Screen};

/// How long the app that closes waits for a token that is being renewed: one that is cut off is a
/// lost sign-in.
const LAST_WRITE: Duration = Duration::from_secs(2);

/// Who is signed in, as the service names them. Either can be missing there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Who {
    pub user: Option<String>,
    /// For people to read.
    pub identity: Option<String>,
}

type Then = Box<dyn FnOnce(&mut App, bool, &mut Tx)>;

#[derive(Default)]
pub struct State {
    /// None in a picture, and where the variables of the service are wrong.
    account: Option<Account>,
    /// As of the last look.
    seen: Option<SignIn>,
    /// Somebody asked for the sign-in, which has not begun.
    wanted: bool,
    /// The page that was opened in the browser.
    opened: Option<String>,
    /// No browser opened: the person takes the address to one.
    pub(crate) unopened: bool,
    /// Who waits for the end of the sign-in.
    waits: Vec<Then>,
    /// The account's machines as of the last look.
    pub(crate) roster: Arc<Roster>,
    /// The sign-in whose machines were asked for.
    of: Option<String>,
    /// What the person removed from this device.
    removed: Vec<String>,
    /// Machines that are on their way into the saved servers, or out of them.
    moving: HashSet<String>,
    /// The page about the account that was open at the last look.
    page: Option<Page>,
    /// The machine whose Deregister waits to be confirmed.
    pub(crate) asked_out: Option<String>,
    /// The one that is being taken out of the account.
    pub(crate) going_out: Option<String>,
    left: Option<(Sender<Left>, Receiver<Left>)>,
}

impl State {
    /// For a scene, which has no account.
    pub(crate) fn shows(&mut self, sign_in: SignIn) {
        self.seen = Some(sign_in);
    }
}

/// What came of taking a machine out of the account.
type Left = Result<(), Refusal>;

/// Whether one press on "Remove" leaves the machine in the person's account.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum InAccount {
    Yes,
    No,
    /// The account was not heard of.
    Unknown,
}

/// The machines of the account and nothing else are saved so.
pub(crate) fn is_of_account(machine: &Machine) -> bool {
    over_connect(&machine.origin)
}

impl App {
    /// The account of this app, for the real app alone: a picture or a test has none, or its own
    /// ([`App::use_connect`]).
    pub(crate) fn open_connect(&mut self) {
        let Some(place) = Place::read(|name| std::env::var(name).ok()) else {
            return;
        };
        let waker = self.waker.clone();
        let wake = move || {
            if let Some(waker) = &waker {
                waker();
            }
        };
        // Without a thread for it there is no account, as in a picture.
        if let Ok(account) = Account::open(self.store.clone(), place, wake) {
            self.use_connect(account);
        }
    }

    pub fn use_connect(&mut self, account: Account) {
        self.connect.seen = Some(account.sign_in_state());
        self.connect.account = Some(account);
    }

    /// Whether somebody is signed in to Talia Connect in this app, and as whom. None also while the
    /// sign-in is read at the start.
    #[must_use]
    pub fn connect_who(&self) -> Option<Who> {
        match self.connect_sign_in()? {
            SignIn::In { user, identity, .. } => Some(Who {
                user: user.clone(),
                identity: identity.clone(),
            }),
            _ => None,
        }
    }

    /// The same with what is under way and why nobody is, for what draws it. None where this app
    /// has no Talia Connect.
    pub(crate) fn connect_sign_in(&self) -> Option<&SignIn> {
        self.connect.seen.as_ref()
    }

    /// Opens the page for signing in to Talia Connect in the browser, unless somebody is signed in.
    /// `then` is called once, when that is over: with true when somebody is signed in, with false
    /// when it was given up or refused; why is in the row of the sign-in. Whoever asks while one is
    /// under way waits for that one.
    pub fn sign_in_to_connect(&mut self, then: impl FnOnce(&mut App, bool, &mut Tx) + 'static) {
        self.connect.wanted = true;
        self.connect.waits.push(Box::new(then));
    }

    pub fn cancel_connect_sign_in(&mut self) {
        self.connect.wanted = false;
        if let Some(account) = &self.connect.account {
            account.cancel();
        }
    }

    /// Signs out on this device: every machine of the account is gone from it.
    pub fn sign_out_of_connect(&mut self) {
        self.connect.wanted = false;
        if let Some(account) = &self.connect.account {
            account.sign_out();
        }
    }

    pub(super) fn connect_tick(&mut self, tx: &mut Tx) -> bool {
        let connect = &mut self.connect;
        let mut changed = false;
        // A scene says itself what is to be seen.
        if let Some(account) = &connect.account {
            let mut now = account.sign_in_state();
            if connect.wanted && matches!(now, SignIn::Out { .. }) {
                // This thread opens the page, below: the browser is asked for by the window.
                account.sign_in(|_| true);
                now = account.sign_in_state();
            }
            if now != SignIn::Loading {
                connect.wanted = false;
            }
            changed = connect.seen.as_ref() != Some(&now);
            connect.seen = Some(now);
        } else {
            connect.wanted = false;
        }
        if let Some(SignIn::Under(Step::Browser { address, .. })) = &connect.seen
            && connect.opened.as_ref() != Some(address)
        {
            connect.opened = Some(address.clone());
            connect.unopened = false;
            let asked = tx.open_url_redacted_then(address, |app: &mut App, opened, _| {
                app.connect.unopened = opened.is_err();
            });
            connect.unopened = asked.is_err();
        }
        let done = match &connect.seen {
            Some(SignIn::Loading | SignIn::Under(_)) => None,
            Some(SignIn::In { .. }) => Some(true),
            Some(SignIn::Out { .. }) | None => Some(false),
        };
        if let Some(signed_in) = done {
            connect.opened = None;
            for then in std::mem::take(&mut connect.waits) {
                then(self, signed_in, tx);
            }
        }
        changed |= self.hear_left();
        changed |= self.follow_roster();
        changed | self.keep_with_account()
    }

    /// Asks for the machines when somebody has signed in and when a page about them is opened, and
    /// takes what has come.
    fn follow_roster(&mut self) -> bool {
        let page = { self.main().and_then(Main::settings_page) }
            .filter(|page| matches!(page, Page::Environments | Page::Connect));
        let connect = &mut self.connect;
        let opened = page.is_some() && connect.page != page;
        connect.page = page;
        // What was not answered on the page is not there to be answered later.
        if page != Some(Page::Connect) {
            connect.asked_out = None;
        }
        let Some(account) = &connect.account else {
            return false;
        };
        let now = match &connect.seen {
            Some(SignIn::In { id, .. }) => Some(id.clone()),
            _ => None,
        };
        if connect.of != now {
            connect.moving.clear();
            connect.removed = { now.as_ref() }
                .map(|id| self.store.removed_by_person(id))
                .unwrap_or_default();
            connect.of = now;
            account.refresh();
        } else if opened {
            account.refresh();
        }
        let roster = account.roster();
        if Arc::ptr_eq(&roster, &connect.roster) {
            return false;
        }
        let before = std::mem::replace(&mut connect.roster, Arc::clone(&roster));
        for listed in &roster.machines {
            let id = &listed.linked.environment_id;
            let Some(main) = self.server_mut(id).filter(|main| main.over_connect()) else {
                continue;
            };
            main.origin.clone_from(&listed.linked.origin);
            // It is reached again: its screen does not wait until it tries by itself.
            let was = { before.machines.iter() }
                .find(|one| one.linked.environment_id == *id)
                .map(|one| &one.reach);
            if listed.reach == Reach::Online && was.is_some_and(|was| *was != Reach::Online) {
                self.connect_now(id);
            }
        }
        true
    }

    /// The saved servers follow the account: its machines come, and those of a sign-in that is over
    /// go, also when another copy of the app signed out or this one ended in between.
    fn keep_with_account(&mut self) -> bool {
        let Some(account) = &self.connect.account else {
            return false;
        };
        let over = |machine: &Machine| match &self.connect.of {
            Some(id) => !connect::is_of(&machine.origin, id),
            None => account.is_out(),
        };
        let gone: Vec<String> = { self.machines.known.iter() }
            .filter(|one| is_of_account(one) && over(one))
            .map(|one| one.environment_id.clone())
            .filter(|id| !self.connect.moving.contains(id))
            .collect();
        for id in &gone {
            self.connect.moving.insert(id.clone());
            let id = id.clone();
            let asked = id.clone();
            self.keep(
                None,
                move |store| store.remove(&asked),
                move |app, removed, tx| {
                    // One that could not be removed is removed at the next start.
                    if removed.is_ok() {
                        app.connect.moving.remove(&id);
                        app.forget_signed_out(&id, tx);
                    }
                },
            );
        }
        let come: Vec<Listed> = if self.connect.of.is_some() && !self.awaits_this_computer() {
            let here = self.server_of_this_computer();
            { self.connect.roster.machines.iter() }
                .filter(|one| {
                    let id = &one.linked.environment_id;
                    one.reach != Reach::Checking
                        && !one.other_version
                        && here.as_ref() != Some(id)
                        && !self.connect.removed.contains(id)
                        && !self.connect.moving.contains(id)
                        && !self.is_known(id)
                })
                .cloned()
                .collect()
        } else {
            Vec::new()
        };
        for one in &come {
            self.take_of_account(one);
        }
        !gone.is_empty() || !come.is_empty()
    }

    fn is_known(&self, environment_id: &str) -> bool {
        let mut known = self.machines.known.iter();
        known.any(|one| one.environment_id == environment_id)
    }

    /// The server on this computer, which the account may have too: it is reached without it.
    fn server_of_this_computer(&self) -> Option<String> {
        let known = self.here.environment_id().map(str::to_owned);
        known.or_else(|| Marker::read(&self.store).environment_id)
    }

    /// Nobody knows yet which of the machines this computer is.
    fn awaits_this_computer(&self) -> bool {
        self.here.looked_after()
            && matches!(self.here.status, None | Some(Status::Starting))
            && self.server_of_this_computer().is_none()
    }

    /// Saves a machine of the account and connects to it. What is shown stays, unless there is
    /// nothing yet.
    fn take_of_account(&mut self, listed: &Listed) {
        let Some(of) = &self.connect.of else {
            return;
        };
        let id = listed.linked.environment_id.clone();
        let mut session = connect::saved(of, &listed.linked);
        listed.label().clone_into(&mut session.label);
        self.connect.moving.insert(id.clone());
        self.connect.removed.retain(|one| *one != id);
        let nothing_yet = matches!(&self.screen, Screen::Pairing(pairing)
            if !self.can_go_back()
                && pairing.link.text.is_empty()
                && !matches!(pairing.phase, Phase::Asking | Phase::Replace { .. }));
        if nothing_yet {
            self.take_session(session);
        } else {
            self.take_session_aside(session.clone());
            self.connect_aside(session);
        }
        // Where the store waits for another app it is listed once it is saved.
        self.keep(
            None,
            |_| (),
            move |app, (), _| {
                app.read_machines();
                app.connect.moving.remove(&id);
            },
        );
    }

    /// "Add" of a machine of the account that is not saved.
    pub(crate) fn add_of_account(&mut self, environment_id: &str) {
        let mut listed = self.connect.roster.machines.iter();
        let listed = listed.find(|one| one.linked.environment_id == environment_id);
        let Some(listed) = listed.filter(|one| !one.other_version).cloned() else {
            return;
        };
        if self.is_known(environment_id) || self.connect.moving.contains(environment_id) {
            return;
        }
        self.take_of_account(&listed);
        if let Some(main) = self.main_mut() {
            let words = format!("Connecting to {} through Talia Connect.", listed.label());
            main.notify(Notice::success("Environment added").text(words));
        }
    }

    /// The machines of the account that are not among the saved servers.
    pub(crate) fn not_added(&self) -> Vec<&Listed> {
        let here = self.server_of_this_computer();
        { self.connect.roster.machines.iter() }
            .filter(|one| {
                let id = &one.linked.environment_id;
                here.as_ref() != Some(id) && !self.is_known(id)
            })
            .collect()
    }

    /// The person removes a server: it does not come back by itself. Gives the sign-in it is noted
    /// under.
    pub(super) fn removed_by_person(&mut self, environment_id: &str) -> Option<String> {
        self.connect.removed.push(environment_id.to_owned());
        self.connect.of.clone()
    }

    pub(crate) fn in_account(&self, environment_id: &str) -> InAccount {
        let roster = &self.connect.roster;
        let mut listed = roster.machines.iter();
        if listed.any(|one| one.linked.environment_id == environment_id) {
            InAccount::Yes
        } else if roster.sign_in.is_some() && roster.problem.is_none() {
            InAccount::No
        } else {
            InAccount::Unknown
        }
    }

    pub fn refresh_connect(&self) {
        if let Some(account) = &self.connect.account {
            account.refresh();
        }
    }

    /// Something happened that may have changed how the machines are.
    pub(super) fn look_at_connect_again(&self) {
        if let Some(account) = &self.connect.account {
            account.look_again();
        }
    }

    pub(crate) fn ask_to_deregister(&mut self, environment_id: Option<&str>) {
        if self.connect.going_out.is_none() {
            self.connect.asked_out = environment_id.map(str::to_owned);
        }
    }

    /// "Deregister" of the question: the machine is taken out of the account, for every device. The
    /// saved server stays, as upstream's does.
    pub(crate) fn deregister(&mut self, environment_id: &str) {
        let connect = &mut self.connect;
        if connect.going_out.is_some() || connect.asked_out.as_deref() != Some(environment_id) {
            return;
        }
        let Some(account) = &connect.account else {
            return;
        };
        connect.going_out = Some(environment_id.to_owned());
        let (tell, _) = connect.left.get_or_insert_with(channel);
        let tell = tell.clone();
        account.deregister_then(environment_id.to_owned(), move |done| {
            let _ = tell.send(done);
        });
    }

    fn hear_left(&mut self) -> bool {
        let connect = &mut self.connect;
        let heard = connect
            .left
            .as_ref()
            .and_then(|(_, hears)| hears.try_recv().ok());
        let Some(done) = heard else {
            return false;
        };
        connect.going_out = None;
        connect.asked_out = None;
        let notice = match done {
            Ok(()) => Notice::success("Server deregistered")
                .text("Talia Connect access was revoked and a host space is now available."),
            Err(refusal) => {
                Notice::error("Could not deregister server").text(refusal.short().to_owned())
            }
        };
        self.refresh_connect();
        if let Some(main) = self.main_mut() {
            main.notify(notice);
        }
        true
    }

    /// A machine of the account, to connect to.
    pub(super) fn machine_of_account(&self, id: &str) -> std::io::Result<connect::Machine> {
        let account = self.connect.account.as_ref();
        { account.and_then(|account| account.machine(id)) }.ok_or_else(|| {
            std::io::Error::other("Sign in to Talia Connect to connect to this machine.")
        })
    }

    /// The app closes.
    pub(super) fn leave_connect(&mut self) {
        if let Some(account) = self.connect.account.take() {
            // What it could not write is asked for again by a sign-in: nothing can be done here.
            let _ = account.finish(LAST_WRITE);
        }
    }
}

impl Main {
    /// Whether this server is reached by the person's Talia Connect account.
    pub(crate) fn over_connect(&self) -> bool {
        self.sharing.saved.as_deref().is_some_and(over_connect)
    }
}

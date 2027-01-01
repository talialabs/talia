//! Talia Connect in the window. This is the one place that says whether somebody is signed in to
//! it, and as whom ([`App::connect_who`]), and that opens the sign-in ([`App::sign_in_to_connect`]).
//!
//! The machines of the account become saved servers by themselves (`adoptDiscoveredEnvironments` in
//! upstream's `client-runtime/src/connection/layer.ts`) and go with the sign-in. One that is saved
//! already, by pairing or over SSH, stays as it is, and one that the person removed stays away until
//! it is added again or somebody signs in anew. A machine with something on its screen that is
//! nowhere else does not go from under the person (the web app takes it at once): they agree to lose
//! that when they sign out, and after an end that nobody asked for its screen stays.

use std::cell::RefCell;
use std::collections::HashSet;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

use rune::Tx;
use talia_native_client::connect::{
    self, Account, Apps, DeviceKey, Listed, Place, Reach, Refusal, Roster, SignIn, Step,
    over_connect,
};
use talia_native_client::first_run::{Marker, Status};
use talia_native_client::time::{self, Millis};
use talia_native_client::{Adopted, Dropped, InUse, Left, Machine, Session};

use super::add_way::GONE;
use super::machines::Goes;
use super::notices::Notice;
use super::settings::Page;
use super::{App, Main, Phase, Screen};

/// How long the app that closes waits for a token that is being renewed: one that is cut off is a
/// lost sign-in.
const LAST_WRITE: Duration = Duration::from_secs(2);

const ANOTHER_SIGN_IN: &str =
    "You are not signed in as before. Look at Talia Connect in the settings.";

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
    /// What a person asked of the account where there is none, as in a picture: nothing else tells
    /// such a press from one that does nothing.
    unheard: RefCell<Vec<&'static str>>,
    /// As of the last look.
    seen: Option<SignIn>,
    /// Somebody asked for the sign-in, which has not begun.
    wanted: bool,
    /// The page of that lets the person choose the account.
    chooses: bool,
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
    /// Those that were good in this app and are over.
    ended: Vec<String>,
    /// What the person removed from this device.
    removed: Vec<String>,
    /// That is read from the disk. Until then no machine comes.
    removed_read: bool,
    /// Machines that are on their way into the saved servers, or out of them.
    moving: HashSet<String>,
    /// Those that could not be saved or opened: not tried again by themselves.
    unsaved: HashSet<String>,
    /// Those whose sign-in is over and whose screen stays, for what is on it alone.
    pub(super) held: HashSet<String>,
    /// Those that the person let go of when they signed out, with what was on their screens.
    let_go: HashSet<String>,
    /// What signing out would lose, while that waits to be confirmed: a line for each machine.
    pub(crate) signing_out: Option<Vec<String>>,
    /// That is asked for the sake of another account.
    pub(crate) for_another: bool,
    /// The person has signed out for another account, whose sign-in begins once the machines of this
    /// one are leaving.
    another: bool,
    /// They wanted another account and none was signed in: the page says that nobody is.
    pub(crate) no_other: bool,
    /// The page about the account that was open at the last look.
    page: Option<Page>,
    /// The machine whose Deregister waits to be confirmed.
    pub(crate) asked_out: Option<String>,
    /// The one that is being taken out of the account.
    pub(crate) going_out: Option<String>,
    left: Option<(Sender<Gone>, Receiver<Gone>)>,
    /// Machines with a way over the account that its list did not have at the last look.
    unlisted: HashSet<String>,
    /// The machine that was last taken out of the account here, which was said.
    taken_out: Option<String>,
    /// Those that the store let stay as they are when their way over the account was to go. They are
    /// looked at again with the next list, or sign-in.
    pub(super) settled: HashSet<String>,
    /// Those that went as they are not in the account any more, for what is still kept of them.
    pub(super) dropped: Vec<Dropped>,
    /// For a scene, which has no account: a machine that lets this device in without the service, and
    /// until when.
    without: Option<(String, Millis)>,
}

impl State {
    /// For a scene, which has no account.
    pub(crate) fn shows(&mut self, sign_in: SignIn) {
        self.seen = Some(sign_in);
    }

    pub(crate) fn shows_without(&mut self, environment_id: &str, until: Millis) {
        self.without = Some((environment_id.to_owned(), until));
    }

    /// Until when the machine lets this device in although Talia Connect cannot be reached.
    fn let_in_until(&self, environment_id: &str) -> Option<Millis> {
        if let Some(account) = &self.account {
            return account.let_in_until(environment_id);
        }
        let (machine, until) = self.without.as_ref()?;
        (machine == environment_id).then_some(*until)
    }

    /// Where the account has a machine.
    pub(super) fn origin_of(&self, environment_id: &str) -> Option<&str> {
        let mut listed = self.roster.machines.iter().map(|one| &one.linked);
        let listed = listed.find(|one| one.environment_id == environment_id);
        listed.map(|one| one.origin.as_str())
    }

    pub(super) fn let_go(&self, environment_id: &str) -> bool {
        self.let_go.contains(environment_id)
    }

    pub(super) fn forgets(&mut self, environment_id: &str) {
        self.held.remove(environment_id);
    }

    pub(super) fn is_moving(&self, environment_id: &str) -> bool {
        self.moving.contains(environment_id)
    }

    pub(super) fn moves(&mut self, environment_id: &str) {
        self.moving.insert(environment_id.to_owned());
    }

    pub(super) fn moved(&mut self, environment_id: &str) {
        self.moving.remove(environment_id);
    }

    pub(super) fn ended(&self) -> Vec<String> {
        self.ended.clone()
    }

    /// Of these ways to machines that the account's list does not have, those that a list asked for
    /// since does not have either: another running app may have linked one after the first list, and
    /// put it into the file they share. One that is still there the next time is told again, without
    /// another question.
    pub(super) fn still_unlisted(
        &mut self,
        account: &Account,
        ways: Vec<(String, String)>,
    ) -> Vec<(String, String)> {
        if self.roster.asking || self.roster.sign_in != self.of {
            return Vec::new();
        }
        let now = ways.iter().map(|(id, _)| id.clone()).collect();
        let before = std::mem::replace(&mut self.unlisted, now);
        let (gone, new): (Vec<_>, Vec<_>) =
            { ways.into_iter() }.partition(|(id, _)| before.contains(id));
        if !new.is_empty() {
            account.refresh();
        }
        gone
    }

    /// Whether this app took the machine out of the account just now. Asked once, as it goes.
    pub(super) fn took_out(&mut self, environment_id: &str) -> bool {
        self.taken_out
            .take_if(|one| one == environment_id)
            .is_some()
            || self.going_out.as_deref() == Some(environment_id)
    }
}

/// What came of taking a machine out of the account.
type Gone = Result<(), Refusal>;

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

    /// This device's key, with which a server that is paired by its address is opened. The real app
    /// has one, whoever is signed in.
    pub(super) fn device_key(&self) -> Option<DeviceKey> {
        self.connect.account.as_ref().map(Account::device_key)
    }

    /// The account itself, for what is done with it.
    pub(super) fn connect_account(&self) -> Option<&Account> {
        self.connect.account.as_ref()
    }

    /// The same for what a person asks of it: `what` is noted where nobody is there to hear it.
    pub(super) fn ask_account(&self, what: &'static str) -> Option<&Account> {
        let account = self.connect_account();
        if account.is_none() {
            self.connect.unheard.borrow_mut().push(what);
        }
        account
    }

    /// What was asked of the account in a scene, which has none.
    #[must_use]
    pub fn asked_of_no_account(&self) -> Vec<&'static str> {
        self.connect.unheard.borrow().clone()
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
        let connect = &mut self.connect;
        connect.chooses &= connect.wanted;
        connect.wanted = true;
        connect.no_other = false;
        connect.waits.push(Box::new(then));
    }

    /// "Use another account" while nobody is signed in: the page in the browser waits, whoever is
    /// signed in there.
    pub(crate) fn sign_in_as_another(&mut self) {
        self.sign_in_to_connect(|app, signed_in, _| app.connect.no_other = !signed_in);
        self.connect.chooses = true;
    }

    /// The same while somebody is: they are signed out here first, with the one question that a
    /// sign-out may have.
    pub(crate) fn use_another_account(&mut self) {
        self.asks_to_sign_out(true);
    }

    pub fn cancel_connect_sign_in(&mut self) {
        self.connect.wanted = false;
        if let Some(account) = &self.connect.account {
            account.cancel();
        } else if matches!(self.connect.seen, Some(SignIn::Under(_))) {
            self.ask_account("cancel");
        }
    }

    /// "Sign out": at once, unless something would be lost with the machines. Then it is asked.
    pub fn ask_to_sign_out(&mut self) {
        self.asks_to_sign_out(false);
    }

    fn asks_to_sign_out(&mut self, for_another: bool) {
        self.connect.for_another = for_another;
        let loses = self.sign_out_loses();
        if loses.is_empty() {
            self.sign_out_of_connect();
            self.connect.another = for_another;
        } else {
            self.connect.signing_out = Some(loses);
        }
    }

    /// The answer. What would be lost is looked up again, as when a server is removed: where that is
    /// no longer what the question said, the question says it and waits.
    pub fn answer_sign_out(&mut self, sign_out: bool) {
        let Some(said) = self.connect.signing_out.take().filter(|_| sign_out) else {
            return;
        };
        let loses = self.sign_out_loses();
        if !loses.is_empty() && loses != said {
            self.connect.signing_out = Some(loses);
            return;
        }
        let known = self.machines.known.iter();
        self.connect.let_go = { known.filter(|one| is_of_account(one)) }
            .map(|one| one.environment_id.clone())
            .collect();
        self.sign_out_of_connect();
        self.connect.another = self.connect.for_another;
    }

    fn sign_out_loses(&self) -> Vec<String> {
        { self.machines.known.iter() }
            .filter(|one| is_of_account(one) && !self.has_own_way(&one.environment_id))
            .filter_map(|one| {
                let lost = self.lost_with_screen(&one.environment_id)?;
                Some(format!("“{}”: {lost}", one.label))
            })
            .collect()
    }

    /// Signs out on this device: every machine of the account goes from it, but for one with
    /// something on its screen that the person did not agree to lose.
    pub fn sign_out_of_connect(&mut self) {
        self.connect.wanted = false;
        self.connect.another = false;
        if let Some(account) = self.ask_account("sign out") {
            account.sign_out();
        }
    }

    /// For scenes and tests: what the service says of the account's apps.
    pub fn knows_apps_scripted(&mut self, apps: Option<Apps>) {
        Arc::make_mut(&mut self.connect.roster).apps = apps;
    }

    /// "Manage account": in the browser, where the sign-in service has its pages.
    pub(crate) fn manage_connect_account(&mut self, tx: &mut Tx) {
        let address = self.ask_account("manage").map(Account::manage_address);
        if let Some(address) = address {
            crate::about_view::open_link(self, &address, tx);
        }
    }

    pub(super) fn connect_tick(&mut self, tx: &mut Tx) -> bool {
        let connect = &mut self.connect;
        let mut changed = false;
        let mut returned = false;
        // A scene says itself what is to be seen.
        if let Some(account) = &connect.account {
            returned = account.takes_return();
            let mut now = account.sign_in_state();
            if connect.wanted && matches!(now, SignIn::Out { .. }) {
                // This thread opens the page, below: the browser is asked for by the window.
                if connect.chooses {
                    account.sign_in_as_another(|_| true);
                } else {
                    account.sign_in(|_| true);
                }
                now = account.sign_in_state();
            }
            if now != SignIn::Loading {
                connect.wanted = false;
            }
            changed = connect.seen.as_ref() != Some(&now);
            connect.seen = Some(now);
        } else if std::mem::take(&mut connect.wanted)
            && matches!(connect.seen, Some(SignIn::Out { .. }))
        {
            connect.unheard.get_mut().push("sign in");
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
        // The person is still looking at the browser, which has nothing more for them
        // (`focusWindow` of `@clerk/electron`).
        if returned {
            self.come_forward(tx);
        }
        changed |= self.hear_left();
        changed |= self.follow_roster();
        changed |= self.keep_with_account();
        changed |= self.goes_on_to_another();
        self.send_ways();
        changed
    }

    /// The sign-in that somebody has signed out for. Not before the machines of the one that is over
    /// have been looked at: a new sign-in forgets which of them the person has let go of.
    fn goes_on_to_another(&mut self) -> bool {
        let goes_on = std::mem::take(&mut self.connect.another)
            && matches!(self.connect.seen, Some(SignIn::Out { .. }));
        if goes_on {
            self.sign_in_as_another();
            if let Some(waker) = &self.waker {
                waker();
            }
        }
        goes_on
    }

    /// Asks for the machines when somebody has signed in and when a page about them is opened, and
    /// takes what has come.
    fn follow_roster(&mut self) -> bool {
        let page = { self.main().and_then(Main::settings_page) }
            .filter(|page| matches!(page, Page::Environments | Page::Connect));
        let left = self.main().is_some() && self.connect.page.is_some_and(|was| page != Some(was));
        let connect = &mut self.connect;
        // It was read.
        connect.no_other &= !left;
        let opened = page.is_some() && connect.page != page;
        connect.page = page;
        // What was not answered on the page is not there to be answered later.
        if page != Some(Page::Connect) {
            connect.asked_out = None;
            connect.signing_out = None;
        }
        let Some(account) = connect.account.clone() else {
            return false;
        };
        let now = match &connect.seen {
            Some(SignIn::In { id, .. }) => Some(id.clone()),
            _ => None,
        };
        if connect.of != now {
            connect.moving.clear();
            connect.settled.clear();
            connect.taken_out = None;
            connect.unlisted.clear();
            connect.unsaved.clear();
            connect.removed.clear();
            connect.removed_read = false;
            connect.asked_out = None;
            connect.signing_out = None;
            connect.no_other = false;
            connect.ended.extend(connect.of.take());
            connect.of.clone_from(&now);
            account.refresh();
            if let Some(id) = now {
                connect.let_go.clear();
                self.read_removed(id);
            }
        } else if opened {
            account.refresh();
        }
        let connect = &mut self.connect;
        let roster = account.roster();
        if Arc::ptr_eq(&roster, &connect.roster) {
            return false;
        }
        let before = std::mem::replace(&mut connect.roster, Arc::clone(&roster));
        if !roster.asking {
            connect.settled.clear();
        }
        // The question about a machine goes with it, and does not come up by itself when it is back.
        connect.asked_out.take_if(|id| {
            let mut listed = roster.machines.iter();
            !listed.any(|one| one.linked.environment_id == *id)
        });
        // Linked again: what is done with it from here on is something else.
        connect.taken_out.take_if(|id| {
            let mut listed = roster.machines.iter();
            !roster.asking && listed.any(|one| one.linked.environment_id == *id)
        });
        for listed in &roster.machines {
            let id = &listed.linked.environment_id;
            let Some(main) = self.server_mut(id) else {
                continue;
            };
            if main.over_connect() {
                // Reached at an address that it told itself, it is there.
                let over_it = |way: &InUse| over_connect(&way.saved);
                if main.view.way.as_ref().is_none_or(over_it) {
                    main.origin.clone_from(&listed.linked.origin);
                }
            } else if !main.told.is_over_account() {
                continue;
            }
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

    /// Reads what the person removed from this device under this sign-in.
    fn read_removed(&mut self, sign_in: String) {
        let of = sign_in.clone();
        self.keep(
            None,
            move |store| store.removed_by_person(&of),
            move |app, removed, _| {
                if app.connect.of.as_ref() == Some(&sign_in) {
                    app.connect.removed.extend(removed);
                    app.connect.removed_read = true;
                }
            },
        );
    }

    /// The saved servers follow the account: its machines come, and those of a sign-in that is over
    /// or that are not in it any more go, also when another copy of the app signed out or this one
    /// ended in between.
    fn keep_with_account(&mut self) -> bool {
        let Some(account) = self.connect.account.clone() else {
            return false;
        };
        let gone: Vec<Machine> = { self.machines.known.iter() }
            .filter(|one| self.is_left(&account, one))
            .filter(|one| !self.connect.moving.contains(&one.environment_id))
            .cloned()
            .collect();
        self.forget_dropped(&account);
        let mut changed = self.drop_second_ways(&account);
        for one in gone {
            if !self.stays(&one, Goes::SignedOut) {
                self.remove_left(&account, one);
                changed = true;
            }
        }
        let come: Vec<Listed> = if self.connect.of.is_some()
            && self.connect.removed_read
            && !self.awaits_this_computer()
        {
            let here = self.server_of_this_computer();
            { self.connect.roster.machines.iter() }
                .filter(|one| {
                    let id = &one.linked.environment_id;
                    one.reach != Reach::Checking
                        && one.other_version.is_none()
                        && here.as_ref() != Some(id)
                        && !self.connect.removed.contains(id)
                        && !self.connect.moving.contains(id)
                        && !self.connect.unsaved.contains(id)
                        && (!self.is_known(id) || self.is_held(id))
                })
                .cloned()
                .collect()
        } else {
            Vec::new()
        };
        for one in &come {
            self.take_of_account(one, false);
        }
        changed || !come.is_empty()
    }

    /// What is still kept of machines that went from the account goes with the sign-in.
    fn forget_dropped(&mut self, account: &Account) {
        let dropped = std::mem::take(&mut self.connect.dropped);
        let (over, rest): (Vec<_>, Vec<_>) =
            { dropped.into_iter() }.partition(|one| self.is_over(account, &one.origin));
        self.connect.dropped = rest;
        for one in over {
            let id = one.environment_id.clone();
            self.keep(
                None,
                move |store| store.forget_dropped(&one),
                move |app, forgotten, _| {
                    // Where the files cannot be written it is tried again at the next start.
                    if let Ok(true) = forgotten {
                        app.forgets_pages_of(&id);
                    }
                },
            );
        }
    }

    /// Whether this saved server is a machine of a sign-in that is over.
    fn is_left(&self, account: &Account, machine: &Machine) -> bool {
        is_of_account(machine)
            && self.is_over(account, &machine.origin)
            && !self.has_own_way(&machine.environment_id)
    }

    /// Whether the way that is saved at this address is of a sign-in that is over.
    pub(super) fn is_over(&self, account: &Account, saved: &str) -> bool {
        match &self.connect.of {
            Some(id) => !connect::is_of(saved, id),
            None => account.is_out(),
        }
    }

    /// It was paired since, or is reached over SSH. The saved servers may not say so yet, or could
    /// not be written.
    pub(super) fn has_own_way(&self, environment_id: &str) -> bool {
        let screen = self.screen_of(environment_id);
        screen.is_some_and(|main| !main.over_connect())
            || self.machines.waits_to_be_saved(environment_id)
    }

    /// Whether its screen is over a sign-in that has ended.
    fn is_cut_off(&self, environment_id: &str) -> bool {
        let screen = self.screen_of(environment_id);
        let saved = screen.and_then(|main| main.sharing.saved.as_ref());
        let account = self.connect.account.as_ref();
        { saved.zip(account) }
            .is_some_and(|(saved, account)| over_connect(saved) && self.is_over(account, saved))
    }

    fn is_held(&self, environment_id: &str) -> bool {
        self.connect.held.contains(environment_id) && !self.has_own_way(environment_id)
    }

    /// Whether a machine whose sign-in is over, or that is not in the account any more, keeps its
    /// screen: while something is on it that is nowhere else, unless the person let go of that, and
    /// from then on for as long as it is on the window. It would else be gone the moment the last words
    /// are cut out of a field.
    pub(super) fn stays(&mut self, machine: &Machine, goes: Goes) -> bool {
        let id = &machine.environment_id;
        if self.connect.let_go.contains(id) {
            return false;
        }
        let Some(aside) = self.screen_of(id).map(|main| main.aside) else {
            return false;
        };
        let lost = self.lost_with_screen(id);
        if lost.is_none() && (aside || !self.connect.held.contains(id)) {
            return false;
        }
        if let Some(lost) = lost
            && self.connect.held.insert(id.clone())
        {
            let (over, again) = match goes {
                Goes::Unlisted => (goes.words(), "link it again"),
                _ => (
                    "The Talia Connect sign-in is over, so nothing reaches it.",
                    "sign in again",
                ),
            };
            let words = format!(
                "{over} It stays here for what is on its screen alone: {lost}. Copy that, or {again} \
                 to go on with it."
            );
            let title = format!("“{}” is not connected any more", machine.label);
            self.notify_shown(Notice::warning(title).text(words).stays());
        }
        true
    }

    /// Takes a machine whose sign-in is over out of the saved servers, unless something else is
    /// saved for it by now.
    fn remove_left(&mut self, account: &Account, machine: Machine) {
        let id = machine.environment_id;
        self.connect.moving.insert(id.clone());
        let made = self.machines.times_paired(&id);
        let (place, ended) = (account.place(), self.connect.ended.clone());
        let left = id.clone();
        self.keep(
            None,
            move |store| store.remove_left(&place, &left, &machine.origin, &ended),
            move |app, removed, tx| {
                // Paired meanwhile: that is another way to it.
                if app.machines.times_paired(&id) != made {
                    app.connect.moving.remove(&id);
                    app.read_machines();
                    return;
                }
                match removed {
                    Ok(Left::Machine) => {
                        app.connect.moving.remove(&id);
                        app.forget_signed_out(&id, tx);
                    }
                    Ok(Left::Way | Left::Nothing) => app.goes_by_what_is_saved(&id, tx),
                    // One that could not be removed is removed at the next start.
                    Err(_) => {}
                }
            },
        );
    }

    /// Another running app has saved something else for this server: a way of its own, or it is
    /// signed in to the account. Its screen goes over to that, where this app can use it.
    fn goes_by_what_is_saved(&mut self, environment_id: &str, tx: Option<&mut Tx>) {
        self.read_machines();
        let mut known = self.machines.known.iter();
        let known = known.find(|one| one.environment_id == environment_id);
        let usable = known.is_some_and(|one| {
            let of = self.connect.of.as_ref();
            !is_of_account(one) || of.is_some_and(|of| connect::is_of(&one.origin, of))
        });
        if !usable {
            // It is of a sign-in that this app has not heard of: it stays in `moving`, so that it
            // is not judged again until this app has.
            self.forget_signed_out(environment_id, tx);
            return;
        }
        let id = environment_id.to_owned();
        let made = self.machines.times_paired(&id);
        let asked = id.clone();
        self.keep(
            tx,
            move |store| store.open(&asked),
            move |app, opened, _| {
                app.connect.moving.remove(&id);
                if app.machines.times_paired(&id) != made {
                    return;
                }
                match opened {
                    Some(Ok(session)) => app.put_in_place(session),
                    // Its screen goes over to that all the same where nothing else is left for it.
                    Some(Err(unopened)) if app.has_other_way(&unopened) || app.is_cut_off(&id) => {
                        let session = app.without_token(unopened);
                        app.put_in_place(session);
                    }
                    // Its token is not given: the page of the environments offers to try again.
                    _ => {
                        app.connect.unsaved.insert(id);
                    }
                }
            },
        );
    }

    fn is_known(&self, environment_id: &str) -> bool {
        let mut known = self.machines.known.iter();
        known.any(|one| one.environment_id == environment_id)
    }

    /// The server on this computer, which the account may have too: it is reached without it.
    pub(super) fn server_of_this_computer(&self) -> Option<String> {
        let known = self.here.environment_id().map(str::to_owned);
        known.or_else(|| Marker::read(&self.store).environment_id)
    }

    /// Nobody knows yet which of the machines this computer is.
    fn awaits_this_computer(&self) -> bool {
        self.here.looked_after()
            && matches!(self.here.status, None | Some(Status::Starting))
            && self.server_of_this_computer().is_none()
    }

    /// Saves a machine of the account and then connects to it, unless another running app did
    /// something else with it meanwhile. `asked`: the person pressed "Add", or "Add route" for one
    /// that is saved with a way of its own, which goes on as it is and has one more.
    fn take_of_account(&mut self, listed: &Listed, asked: bool) -> bool {
        let account = self.ask_account("add").map(Account::place);
        let Some((of, place)) = self.connect.of.clone().zip(account) else {
            return false;
        };
        let id = listed.linked.environment_id.clone();
        let mut session = connect::saved(&of, &listed.linked);
        listed.label().clone_into(&mut session.label);
        self.connect.moving.insert(id.clone());
        let made = self.machines.times_paired(&id);
        let (under, saved) = (of.clone(), session.clone());
        self.keep(
            None,
            move |store| store.adopt(&place, &under, &saved, asked),
            move |app, adopted, mut tx| {
                // Signed out or in anew meanwhile, which looks at what is saved itself.
                if app.connect.of.as_ref() != Some(&of) {
                    app.read_machines();
                    app.account_way_ended(&id, Err(ANOTHER_SIGN_IN.to_owned()), tx);
                    return;
                }
                app.connect.moving.remove(&id);
                // The page that asked for it, which has the words of what went wrong.
                let failed = match &adopted {
                    Ok(Adopted::Saved | Adopted::OwnWay) => None,
                    Ok(Adopted::Removed) => Some(GONE.to_owned()),
                    Ok(Adopted::Over) => Some(ANOTHER_SIGN_IN.to_owned()),
                    Err(error) => Some(format!("The route could not be saved: {error}")),
                };
                let ended = failed.map_or(Ok(()), Err);
                let on_page = app.account_way_ended(&id, ended, tx.as_deref_mut());
                // Paired meanwhile: that is saved after this.
                if app.machines.times_paired(&id) != made {
                    app.read_machines();
                    return;
                }
                match adopted {
                    Ok(Adopted::Saved) => {
                        app.connect.removed.retain(|one| *one != id);
                        app.read_machines();
                        let mut known = app.machines.known.iter();
                        if !known.any(|one| one.environment_id == id && !is_of_account(one)) {
                            app.put_in_place(session);
                            return;
                        }
                        app.say_way_added(&id);
                        // Another running app paired it, and this one had not heard of it.
                        if !app.has_own_way(&id) {
                            app.goes_by_what_is_saved(&id, tx);
                        }
                    }
                    Ok(Adopted::OwnWay) => app.goes_by_what_is_saved(&id, tx),
                    Ok(Adopted::Removed) => app.connect.removed.push(id),
                    // This app hears of it as it asks the service.
                    Ok(Adopted::Over) => {
                        app.connect.unsaved.insert(id);
                        app.refresh_connect();
                    }
                    Err(error) => {
                        app.connect.unsaved.insert(id);
                        if !on_page {
                            app.say(format!("“{}” could not be saved: {error}", session.label));
                        }
                    }
                }
            },
        );
        true
    }

    /// Connects to a server that is saved already: in the place of its screen, where it has one,
    /// with what is written there. Else what is shown stays, unless there is nothing yet.
    pub(super) fn put_in_place(&mut self, session: Session) {
        let id = session.environment_id.clone();
        self.connect.held.remove(&id);
        if self.is_switched_off(&id) {
            return self.read_machines();
        }
        // The fields of these are not handed on to another connection.
        let screen = self.screen_of(&id);
        let card = screen.and_then(Main::being_written_anywhere);
        let card = card.map(|card| format!("What was typed into {card}"));
        let secrets = screen.map_or_else(Vec::new, |main| main.typed_secrets(false));
        let secrets = { secrets.into_iter() }.map(|name| format!("The typed secret of {name}"));
        let typed: Vec<String> = card.into_iter().chain(secrets).collect();
        // It may be listed by now.
        let mut known = self.machines.known.iter();
        let alone = known.all(|one| one.environment_id == id);
        let nothing_yet = matches!(&self.screen, Screen::Pairing(pairing)
            if alone
                && pairing.link.text.is_empty()
                && !matches!(pairing.phase, Phase::Asking | Phase::Replace { .. }));
        if self.machines.current.as_ref() == Some(&id) {
            let page = self.main().and_then(Main::settings_page);
            self.park();
            self.show_session(session);
            if let Some(page) = page
                && let Some(main) = self.main_mut()
            {
                main.open_settings(page);
            }
        } else if nothing_yet {
            self.show_session(session);
        } else {
            self.hold_session_aside(session.clone());
            self.connect_aside(session);
        }
        self.read_machines();
        for typed in typed {
            let notice = Notice::warning(format!("{typed} is gone"));
            self.notify_shown(notice.text("Its machine was connected anew."));
        }
    }

    /// "Add" of a machine of the account that is not saved, and "Add route" of one that is saved
    /// without it.
    pub(crate) fn add_of_account(&mut self, environment_id: &str) {
        self.begin_of_account(environment_id);
    }

    /// The same. False when nothing was begun: the machine is not to be added, or something else is
    /// being done with it.
    pub(super) fn begin_of_account(&mut self, environment_id: &str) -> bool {
        let mut listed = self.connect.roster.machines.iter();
        let listed = listed.find(|one| one.linked.environment_id == environment_id);
        let Some(listed) = listed.filter(|one| one.other_version.is_none()).cloned() else {
            return false;
        };
        let has_own = self.lacks_way_over_account(environment_id);
        if (self.is_known(environment_id) && !has_own)
            || self.connect.moving.contains(environment_id)
            || self.server_of_this_computer().as_deref() == Some(environment_id)
        {
            return false;
        }
        self.connect.unsaved.remove(environment_id);
        let begun = self.take_of_account(&listed, true);
        if let Some(main) = self.main_mut().filter(|_| !has_own) {
            let words = format!("Connecting to {} through Talia Connect.", listed.label());
            main.notify(Notice::success("Environment added").text(words));
        }
        begun
    }

    /// The machines of the account that are not among the saved servers, or without the way over it.
    pub(crate) fn not_added(&self) -> Vec<&Listed> {
        let here = self.server_of_this_computer();
        { self.connect.roster.machines.iter() }
            .filter(|one| {
                let id = &one.linked.environment_id;
                here.as_ref() != Some(id) && (!self.is_known(id) || self.lacks_way_over_account(id))
            })
            .collect()
    }

    /// The person removes a server: it does not come back by itself. Gives the sign-in it is noted
    /// under.
    pub(super) fn removed_by_person(&mut self, environment_id: &str) -> Option<String> {
        self.connect.removed.push(environment_id.to_owned());
        self.connect.of.clone()
    }

    /// What is said at a machine that lets this device in although Talia Connect cannot be reached.
    pub(crate) fn without_connect(&self, environment_id: &str) -> Option<String> {
        let until = self.connect.let_in_until(environment_id)?;
        let until = time::end(until, self.time());
        Some(format!(
            "Talia Connect cannot be reached. This machine lets this device in without it until {until}."
        ))
    }

    pub(crate) fn in_account(&self, environment_id: &str) -> InAccount {
        let roster = &self.connect.roster;
        let mut listed = { roster.machines.iter() }
            .map(|one| &one.linked.environment_id)
            .chain(&roster.unusable);
        if listed.any(|id| id == environment_id) {
            InAccount::Yes
        } else if roster.sign_in.is_some() && roster.problem.is_none() {
            InAccount::No
        } else {
            InAccount::Unknown
        }
    }

    /// How many tunnels of the account are in use, and how many it may have. None until the service
    /// has said both.
    pub(crate) fn tunnels(&self) -> Option<(usize, usize)> {
        let roster = &self.connect.roster;
        roster.sign_in.as_ref()?;
        let used = { roster.machines.iter() }.filter(|one| one.linked.tunnel);
        Some((used.count(), roster.tunnels?))
    }

    /// Whether the account is being asked for its machines at this moment.
    #[must_use]
    pub fn asks_connect(&self) -> bool {
        let account = self.connect.account.as_ref();
        account.is_some_and(|account| account.roster().asking)
    }

    pub fn refresh_connect(&self) {
        if let Some(account) = self.ask_account("refresh") {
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

    /// "Deregister" of the question: the machine is taken out of the account, for every device. Its
    /// saved server follows the account ([`App::keep_with_account`]).
    pub(crate) fn deregister(&mut self, environment_id: &str) {
        let connect = &self.connect;
        if connect.going_out.is_some() || connect.asked_out.as_deref() != Some(environment_id) {
            return;
        }
        let Some(account) = self.ask_account("deregister").cloned() else {
            return;
        };
        let connect = &mut self.connect;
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
        let went = connect.going_out.take();
        if done.is_ok() {
            connect.taken_out = went;
        }
        connect.asked_out = None;
        let notice = match done {
            Ok(()) => Notice::success("Server deregistered")
                .text("Talia Connect access was revoked and a host space is now available."),
            Err(refusal) => {
                let notice =
                    Notice::error("Could not deregister server").text(refusal.short().to_owned());
                match refusal.trace().map(str::to_owned) {
                    // It is what a report needs: one button to copy, not two.
                    Some(trace) => {
                        let copy = move |_: &mut Main, tx: &mut Tx| tx.copy(trace);
                        notice.no_copy().action_tx("Copy trace ID", copy)
                    }
                    None => notice,
                }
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
            self.last_work.add(move || {
                let _ = account.finish(LAST_WRITE);
            });
        }
    }
}

impl Main {
    /// Whether this server is reached by the person's Talia Connect account.
    pub(crate) fn over_connect(&self) -> bool {
        self.sharing.saved.as_deref().is_some_and(over_connect)
    }
}

#[cfg(test)]
mod tests {
    use rune::{Env, Runtime, TextEdit};
    use talia_native_client::unsent::Shelf;
    use talia_native_client::{Store, Vault};

    use super::*;

    fn scene(name: &str) -> App {
        let folder = std::env::temp_dir().join("talia-native-connect-no-session");
        let mut app = App::new(Store::new(folder), || 0);
        let (_, draw) = { crate::connect_scenes::ALL.iter() }
            .find(|(one, _)| *one == name)
            .expect("the scene");
        draw(&mut app);
        app
    }

    #[test]
    fn other_machines_are_told_where_one_of_the_account_is() {
        let app = scene("connect-map");
        let saved = |app: &App, id: &str| {
            let mut known = app.machines.known.iter();
            known
                .find(|one| one.environment_id == id)
                .cloned()
                .expect("saved")
        };
        let studio = saved(&app, "studio");
        assert_eq!(app.link_urls(&studio), ["https://studio.example.org"]);
        // Over SSH it is reached from this computer alone.
        let over_ssh = Machine {
            origin: "http://made-up.ssh.invalid".to_owned(),
            ..saved(&app, "workshop")
        };
        assert_eq!(app.link_urls(&over_ssh), Vec::<String>::new());
        // One that is paired is also where the account has it.
        let paired = Machine {
            origin: "https://studio.example.net".to_owned(),
            ..studio
        };
        assert_eq!(
            app.link_urls(&paired),
            ["https://studio.example.net", "https://studio.example.org"]
        );
        // It is offered first where this app reaches it now: at home, though it is saved as one of
        // the account.
        let mut app = scene("connect-routes");
        let mut workshop = saved(&app, "workshop");
        let near = "http://192.168.1.21:3773";
        let screen = app.screen_of_mut("workshop").expect("its screen");
        let way = screen.view.way.as_mut().expect("a way");
        near.clone_into(&mut way.origin);
        workshop.origin.clone_from(&way.saved);
        assert_eq!(
            app.link_urls(&workshop),
            [near, "https://workshop.example.org"]
        );
        let mut app = scene("connect-map");
        app.connect.roster = Arc::default();
        let studio = saved(&app, "studio");
        assert_eq!(app.link_urls(&studio), Vec::<String>::new());
    }

    #[test]
    fn the_map_names_the_way_over_the_account() {
        let app = scene("connect-map");
        let graph = app.machines_graph(app.main().expect("the main screen"));
        let ways: Vec<_> = graph.routes.iter().map(|one| one.route.as_str()).collect();
        assert!(ways.contains(&"Talia Connect"), "{ways:?}");
    }

    #[test]
    fn words_typed_just_before_the_end_are_kept_and_the_rest_is_told() {
        let folder = tempfile::tempdir().expect("a folder");
        let store = Store::new(folder.path());
        let mut app = App::new(store.clone(), || 0);
        crate::scenes::tools(&mut app, false);
        app.machines.current = Some("one".to_owned());
        let main = app.main_mut().expect("the main screen");
        main.keep_unsent_of(&store, "one", false);
        main.draft.replace_text("my own words");
        main.write_comment("issue");
        main.issues.comment = TextEdit::new("half a comment");
        app.forget_signed_out("one", None);
        assert!(app.main().is_none());
        let (_, kept) = Shelf::open(&store, "one");
        assert_eq!(kept[0].written.text, "my own words");
        let said = app.machines.said().expect("it is told");
        assert!(said.contains("what is written on 1 issue"), "{said}");
    }

    /// The person signs in again, or pairs it again: the machine has another connection.
    #[test]
    fn a_rewritten_issue_goes_over_to_the_new_connection() {
        use crate::app::issues::Wording;
        let folder = tempfile::tempdir().expect("a folder");
        let mut app = App::new(Store::new(folder.path()), || 0);
        crate::issues_scenes::rewrite(&mut app, false);
        app.machines.current = Some("one".to_owned());
        let main = app.main_mut().expect("the main screen");
        let id = main.issues.selected().expect("an issue").to_owned();
        let editor = main.issue_editor(&id, Wording::Body).expect("its text");
        editor.field = TextEdit::new("another description");
        // Its answer goes with the old connection.
        main.save_issue_text(&id, Wording::Body);
        let lost = app.lost_with_screen("one").expect("it is unsaved");
        assert!(lost.contains("what is written on 1 issue"), "{lost}");

        app.put_in_place(Session {
            origin: "http://127.0.0.1:1".to_owned(),
            environment_id: "one".to_owned(),
            label: "Studio".to_owned(),
            token: "made-up".into(),
        });
        let lost = app.lost_with_screen("one").expect("it is unsaved still");
        assert!(lost.contains("what is written on 1 issue"), "{lost}");
        let main = app.main_mut().expect("the main screen");
        let opened = main.issues.opened(&id).expect("the issue");
        assert_eq!(crate::app::issues::id(&opened.reference), id);
        assert!(opened.detail.is_some() && opened.problem.is_some());
        let editor = main.issue_editor(&id, Wording::Body).expect("its text");
        assert_eq!(editor.field.text.to_string(), "another description");
        assert!(!editor.saving);
    }

    /// Gives and takes nothing.
    #[derive(Debug)]
    struct Shut;

    impl Vault for Shut {
        fn get(&self, _: &str) -> std::io::Result<Option<String>> {
            Err(std::io::Error::other("locked"))
        }

        fn set(&self, _: &str, _: &str) -> std::io::Result<()> {
            Err(std::io::Error::other("locked"))
        }

        fn delete(&self, _: &str) -> std::io::Result<bool> {
            Err(std::io::Error::other("locked"))
        }
    }

    fn wait(runtime: &mut Runtime<App>, done: impl Fn(&App) -> bool) {
        for _ in 0..2_000 {
            runtime.frame(0.016);
            if done(&runtime.state) {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("it did not come");
    }

    /// Its code is used up: its session is held to be saved again, and the file still has the
    /// machine of the account.
    #[test]
    fn a_machine_that_was_paired_and_not_saved_stays_when_nobody_is_signed_in() {
        let folder = tempfile::tempdir().expect("a folder");
        let store = Store::new(folder.path()).kept_in(Arc::new(Shut));
        let linked = connect::Linked {
            environment_id: "studio".to_owned(),
            label: "Studio".to_owned(),
            origin: "https://studio.example.org".to_owned(),
            linked_at: None,
            tunnel: true,
        };
        let of_account = connect::saved("over", &linked);
        store.save(&of_account).expect("saved");
        let host = crate::host_with(store.clone(), || 0);
        let mut runtime = host.headless_runtime(crate::SIZE, Env::new(false, 1.0));
        let paired = Session {
            origin: "http://127.0.0.1:1".to_owned(),
            token: "made-up".into(),
            ..of_account.clone()
        };
        runtime.state.take_session(paired);
        wait(&mut runtime, |app| app.machines.unsaved());
        let place = Place::read(|name| match name {
            "TALIA_CONNECT_CLERK_KEY" => Some("pk_test_MTI3LjAuMC4xOjEk".to_owned()),
            "TALIA_CONNECT_URL" | "TALIA_CONNECT_PAGE_URL" => Some("http://127.0.0.1:1".to_owned()),
            _ => Some("made-up".to_owned()),
        });
        let account = Account::open_at(store.clone(), place.expect("a place"), 0);
        let account = account.expect("a thread");
        let heard = account.clone();
        runtime.state.use_connect(account);
        wait(&mut runtime, |_| heard.is_out());
        for _ in 0..20 {
            runtime.frame(0.016);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(runtime.state.machines.unsaved());
        assert!(runtime.state.main().is_some());
        assert_eq!(store.machines()[0].origin, of_account.origin);
    }
}

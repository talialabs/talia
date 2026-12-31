//! Sharing & access: whether a machine is in the person's Talia Connect account, and switching
//! that. What is done is the client library's ([`talia_native_client::connect`]); here is what is
//! known of each server, and which press is under way.
//!
//! It is the server's own state and not the page's: the settings can be closed, or be about another
//! machine, and what came of a press is there and said all the same.

use rune::{Tx, WakeKey};
use talia_native_client::Action;
use talia_native_client::access;
use talia_native_client::connect::{
    Account, Ask, AtHome, Control, Facts, Failure, Heard, Hold, Known, LinkState, LinkStep, May,
    Place, PortAtHome, Roster, Row, SignIn, Told, looks_like_a_tunnel, over_connect,
};
use talia_native_client::connection::State as Connection;
use talia_native_client::network;
use talia_native_client::time::Millis;

use super::notices::Notice;
use super::settings::Page;
use super::{App, Main};

const WAKE: WakeKey = WakeKey::new(290);
/// As the web app: the machine looks at its tunnel again as often.
const AGAIN: Millis = 30_000;
/// While the row has a command to run on the machine, or an app in a cloud waits for the tunnel: what
/// came of it is seen soon.
const SOON: Millis = 5_000;

const READ: &str = "relay:read";
const WRITE: &str = "relay:write";
const CONFIGURE: &str = "relay:configure";

#[derive(Default)]
pub struct State {
    known: Known,
    /// The last address of its tunnel that was heard, whatever became of it: a link never names it
    /// as if it were an ordinary one.
    tunnel: Option<String>,
    /// The connection was away since then.
    stale: bool,
    /// The question under way how it stands.
    asking: Option<u64>,
    /// The question that a press on "Check again" asked.
    looking: Option<u64>,
    /// When it is asked next. None: at once, when the page is shown.
    due: Option<Millis>,
    /// The page was shown at the last look.
    shown: bool,
    /// It was heard over the connection there is now, and the page was not closed since: an address
    /// of the time before may lead nowhere.
    fresh: bool,
    /// The setup after a sign-in needs it, or the page about phones, whatever page is shown.
    wanted: bool,
    /// When it is asked again what this session may do, where that was refused.
    verify: Option<Millis>,
    /// The press under way.
    switching: Option<Switching>,
    /// The press on "Hold webhooks while offline" or "Local network access" that is under way.
    holding: Option<Holding>,
    /// How the last one ended, when not well.
    failure: Option<Failure>,
    /// The last press sent nothing, as nothing encrypts the way to the machine at this address: the row
    /// asks whether to go on.
    unencrypted: Option<String>,
    /// It is to be turned on once somebody is signed in.
    waits: bool,
    /// As of the last look. None where the app has no Talia Connect.
    sign_in: Option<SignIn>,
    /// The address of the account service. None in a picture.
    service: Option<String>,
    /// Where the account has the machine, as of the last look.
    listed: Option<String>,
    /// A press has ended, and the account's list is of before it.
    unlisted: bool,
    /// It is the server of the computer that the app runs on.
    this_computer: bool,
}

/// How a phone that is signed in to the page of Talia Connect gets to a machine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PhoneWay {
    Asking,
    Reached,
    /// The tunnel is open, and nobody has looked yet whether it leads here.
    On,
    /// It is open, and does not lead here.
    Shut {
        why: Option<String>,
    },
    /// The machine is in no account.
    Off,
    /// It is in another account than that of whoever is signed in here.
    Anothers,
    /// The machine is away, too old or does not say it to this session.
    Unknown,
}

struct Switching {
    number: u64,
    on: bool,
    step: LinkStep,
    /// It has ended, and how the machine stands since is being asked.
    ended: bool,
    /// It was pressed on a connection that another one has replaced since.
    behind: bool,
}

struct Holding {
    number: u64,
    which: Kept,
    on: bool,
    /// It has failed, and how the machine stands since is being asked.
    ended: bool,
}

/// What the machine keeps for its link, each with a switch under that of Talia Connect.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kept {
    Webhooks,
    AtHome,
}

impl State {
    /// The server was paired anew. What is under way is the account's and goes on, and so does what
    /// waits for the sign-in.
    pub(super) fn take_over(&mut self, old: Self) {
        let switching = old.switching.map(|one| Switching {
            behind: true,
            ..one
        });
        *self = Self {
            switching,
            // Asked again on the new connection.
            stale: true,
            asking: None,
            due: None,
            shown: false,
            fresh: false,
            wanted: false,
            // Its answer goes with the old connection. The machine is asked how it stands.
            holding: None,
            // Another way may be there now: the next press finds out.
            unencrypted: None,
            ..old
        };
    }
}

/// None when it is not known.
fn is_on(known: &Known) -> Option<bool> {
    match known {
        Known::Read(link) => Some(link.is_on()),
        _ => None,
    }
}

impl Main {
    /// What the page shows. None where the app has no Talia Connect.
    #[must_use]
    pub fn connect_row(&self) -> Option<Row> {
        let mut row = Row::of(&self.connect_facts()?);
        // One change at a time.
        if self.connect_switch.holding.is_some()
            && let Control::Switch { ready, .. } = &mut row.control
        {
            *ready = false;
        }
        Some(row)
    }

    /// Whether webhooks are held for the machine while it is away. None where there is nothing to
    /// hold for.
    #[must_use]
    pub fn hold_row(&self) -> Option<Hold> {
        let mut row = Hold::of(&self.connect_facts()?, self.keeping(Kept::Webhooks))?;
        row.ready &= self.connect_switch.holding.is_none();
        Some(row)
    }

    /// Whether the devices of the machine's account get to it at home without the tunnel. None where
    /// it has none, or cannot let them.
    #[must_use]
    pub fn at_home_row(&self) -> Option<AtHome> {
        let told = network::at_home(self.server_config().value());
        let mut row = AtHome::of(&self.connect_facts()?, self.keeping(Kept::AtHome), &told)?;
        row.ready &= self.connect_switch.holding.is_none();
        Some(row)
    }

    /// Whether they get in there, as far as it is known.
    #[must_use]
    pub fn port_at_home(&self) -> PortAtHome {
        let state = &self.connect_switch;
        let told = network::is_open_at_home(self.server_config().value());
        PortAtHome::of(&state.known, state.stale, self.keeping(Kept::AtHome), told)
    }

    /// Whether this app reaches the server over that port now. Nothing encrypts what goes over it, so
    /// the server makes no code, link or address of a webhook there.
    #[must_use]
    pub fn is_at_the_port_at_home(&self) -> bool {
        let is_connected = matches!(self.view.connection, Connection::Connected { .. });
        let way = self.view.way.as_ref().filter(|_| is_connected);
        way.is_some_and(|way| self.view.found.is_account_only(&way.saved))
    }

    /// What a press that is not answered yet turns `which` to.
    fn keeping(&self, which: Kept) -> Option<bool> {
        let holding = self.connect_switch.holding.as_ref();
        holding.filter(|one| one.which == which).map(|one| one.on)
    }

    /// Whether the service keeps webhook requests while the machine is away, as the machine last
    /// said it. None where it has not, or where they do not come through the service.
    pub(super) fn webhooks_are_held(&self) -> Option<bool> {
        match &self.connect_switch.known {
            Known::Read(state) if !self.connect_switch.stale => state.holds_webhooks(),
            _ => None,
        }
    }

    fn connect_facts(&self) -> Option<Facts<'_>> {
        let state = &self.connect_switch;
        let sign_in = state.sign_in.as_ref()?;
        Some(Facts {
            known: &state.known,
            service: state.service.as_deref(),
            may: May {
                read: self.may(READ),
                write: self.may(WRITE),
                configure: self.may(CONFIGURE),
                access: self.may(access::WRITE),
            },
            sign_in,
            waits: state.waits,
            doing: state.switching.as_ref().map(|one| one.step),
            failure: state.failure.as_ref(),
            unencrypted: state.unencrypted.as_deref(),
            away: state.stale,
            own: match &self.view.way {
                Some(way) => !over_connect(&way.saved),
                None => !self.over_connect(),
            },
            this_computer: state.this_computer,
            name: self.connect_name(),
            ssh: self.open_in.ssh.as_ref(),
        })
    }

    /// What the app calls the machine, as in [`Main::server_label`].
    fn connect_name(&self) -> Option<&str> {
        let said = self.server_config().value()["environment"]["label"].as_str();
        let own = Some(self.environment.as_str()).filter(|name| !name.is_empty());
        own.or(said).filter(|name| !name.trim().is_empty())
    }

    /// The switch "Hold webhooks while offline".
    pub fn hold_webhooks(&mut self, on: bool) {
        if !self.hold_row().is_some_and(|row| row.ready && row.on != on) {
            return;
        }
        self.keep(Kept::Webhooks, on);
    }

    /// The switch "Local network access".
    pub fn let_in_at_home(&mut self, on: bool) {
        if { self.at_home_row() }.is_some_and(|row| row.ready && row.on != on) {
            self.keep(Kept::AtHome, on);
        }
    }

    fn keep(&mut self, which: Kept, on: bool) {
        let number = self.next_access();
        let state = &mut self.connect_switch;
        // What was asked before the press says nothing about after it.
        state.asking = None;
        state.holding = Some(Holding {
            number,
            which,
            on,
            ended: false,
        });
        let ask = match which {
            Kept::Webhooks => Ask::Hold { on },
            Kept::AtHome => Ask::AtHome { on },
        };
        self.act(Action::Connect { number, ask });
    }

    fn link_kept(&mut self, number: u64, held: Result<LinkState, Failure>) {
        let state = &mut self.connect_switch;
        let Some(holding) = state.holding.as_mut().filter(|one| one.number == number) else {
            return;
        };
        let (which, on) = (holding.which, holding.on);
        let notice = match held {
            Ok(link) => {
                state.holding = None;
                state.tunnel = link.tunnel().or(state.tunnel.take());
                state.known = Known::Read(Box::new(link));
                if which == Kept::AtHome {
                    // Where it is open now: the port opens right after the answer.
                    state.due = None;
                }
                let (title, words) = match (which, on) {
                    (Kept::Webhooks, true) => (
                        "Webhooks held while offline",
                        "Talia Connect keeps webhook requests for up to 24 hours while this \
                         environment is offline.",
                    ),
                    (Kept::Webhooks, false) => (
                        "Webhooks no longer held",
                        "Requests to an offline environment now fail. Anything already held is \
                         still delivered.",
                    ),
                    (Kept::AtHome, true) => (
                        "Local network access is on",
                        "Devices signed in to the machine's Talia Connect account can connect \
                         without the tunnel. Each asks first where nothing encrypts the way.",
                    ),
                    (Kept::AtHome, false) => (
                        "Local network access is off",
                        "The port is closed, and whoever was connected there goes on through the \
                         tunnel.",
                    ),
                };
                Notice::success(title).text(words)
            }
            Err(failure) => {
                // It may have been changed all the same.
                holding.ended = true;
                state.due = None;
                Notice::error("Could not update Talia Connect").text(failure.short)
            }
        };
        self.notify(notice);
    }

    /// The connection is away: what was last heard may no longer hold.
    pub(super) fn connect_switch_lost(&mut self) {
        let state = &mut self.connect_switch;
        state.stale = true;
        state.fresh = false;
        state.unencrypted = None;
        state.due = None;
        // Whatever comes of that is from before.
        state.asking = None;
    }

    /// Another sign-in may do more with the link, so the machine is asked again.
    pub(super) fn connect_switch_signed_in_anew(&mut self) {
        let state = &mut self.connect_switch;
        state.due = None;
        state.asking = None;
    }

    fn connect_there(&self) -> bool {
        matches!(self.view.connection, Connection::Connected { .. })
    }

    pub(crate) fn ask_connect_state(&mut self, now: Millis) {
        let number = self.next_access();
        self.connect_switch.asking = Some(number);
        self.connect_switch.due = Some(now + AGAIN);
        let ask = Ask::State;
        self.act(Action::Connect { number, ask });
    }

    /// Whether the machine can be told to look again how it is reached, for somebody who waits for
    /// that: None where it would change nothing, and false while it does.
    #[must_use]
    pub fn looks_again(&self) -> Option<bool> {
        let row = self.connect_row()?;
        let helps = match row.control {
            Control::Unknown | Control::Switch { on: true, .. } => true,
            Control::Nothing => row.command.is_some(),
            _ => false,
        };
        let state = &self.connect_switch;
        let is_free = state.switching.is_none() && state.holding.is_none();
        let can = helps && is_free && self.connect_there() && self.may(READ) == Some(true);
        can.then_some(state.looking.is_none() || state.looking != state.asking)
    }

    /// "Check again".
    pub fn look_again(&mut self, now: Millis) {
        if self.looks_again() != Some(true) {
            return;
        }
        let number = self.next_access();
        let state = &mut self.connect_switch;
        state.asking = Some(number);
        state.looking = Some(number);
        state.due = Some(now + AGAIN);
        let ask = Ask::Look;
        self.act(Action::Connect { number, ask });
    }

    /// Has the state of the link and what this session may do asked for, also when the page is
    /// closed.
    pub(crate) fn want_connect_state(&mut self, wanted: bool, now: Millis) {
        let new = !std::mem::replace(&mut self.connect_switch.wanted, wanted) && wanted;
        if !wanted || !self.connect_there() {
            return;
        }
        // One that could not be asked is asked again when the page is opened.
        if self.may(READ).is_none() && (new || self.session_unverified().is_none()) {
            self.ask_session();
        }
        if new {
            self.connect_switch.due = None;
        }
        self.tend_connect_link(now);
    }

    /// Nothing was heard of the link yet.
    pub(super) fn connect_unread(&self) -> bool {
        matches!(self.connect_switch.known, Known::Unread)
    }

    /// What this session may do with the link. None until the server has said all of it.
    pub(super) fn may_connect(&self) -> Option<bool> {
        let may = [self.may(READ)?, self.may(WRITE)?, self.may(CONFIGURE)?];
        Some(may.iter().all(|one| *one))
    }

    /// Whether a press on the switch is under way.
    pub(crate) fn switches_connect(&self) -> bool {
        self.connect_switch.switching.is_some()
    }

    /// Whether it is on for the account that is signed in here, as far as it was heard.
    pub(crate) fn connect_is_on(&self) -> bool {
        is_on(&self.connect_switch.known) == Some(true) && !self.connect_is_anothers()
    }

    /// Where its tunnel leads to it, for a pairing link: only while it is linked with Talia Connect,
    /// the tunnel is open, and nothing is being changed about that. Over a way over which the machine's
    /// word does not count for that, only where the account has it too.
    pub(crate) fn connect_address(&self) -> Option<String> {
        self.current_link()?.address(self.listed_at())
    }

    /// Whether it leads there, and the app does not say where, as it is not sure of it.
    pub(crate) fn withholds_connect_address(&self) -> bool {
        { self.current_link() }.is_some_and(|link| link.withholds_address(self.listed_at()))
    }

    fn listed_at(&self) -> Option<&str> {
        self.connect_switch.listed.as_deref()
    }

    /// Its link with Talia Connect as it is now, with nothing being changed about it.
    fn current_link(&self) -> Option<&LinkState> {
        let state = &self.connect_switch;
        let Known::Read(link) = &state.known else {
            return None;
        };
        let service = state.service.as_deref();
        let elsewhere = service.is_some_and(|service| link.is_elsewhere(service));
        let holds = state.fresh && !state.stale && state.switching.is_none() && !elsewhere;
        holds.then_some(link.as_ref())
    }

    /// Whether the machine was reached at that address when it last looked.
    pub(super) fn connect_reached(&self) -> Option<bool> {
        match &self.connect_switch.known {
            Known::Read(link) => link.is_reached(),
            _ => None,
        }
    }

    /// Whether a phone gets to this machine by the page of the account, for whoever is signed in here
    /// (`PhoneConnectLink` of the web app's welcome).
    #[must_use]
    pub fn phone_way(&self) -> PhoneWay {
        let state = &self.connect_switch;
        let refused = self.may(READ).is_none() && self.session_unverified().is_some();
        if !self.connect_there() || self.may(READ) == Some(false) || refused {
            return PhoneWay::Unknown;
        }
        if !state.fresh || state.stale || state.switching.is_some() {
            return PhoneWay::Asking;
        }
        let link = match &state.known {
            Known::Read(link) => link,
            Known::Unread => return PhoneWay::Asking,
            Known::Old | Known::Failed(_) => return PhoneWay::Unknown,
        };
        let service = state.service.as_deref();
        if !link.linked || !link.is_on() || service.is_some_and(|one| link.is_elsewhere(one)) {
            return PhoneWay::Off;
        }
        if self.connect_is_anothers() {
            return PhoneWay::Anothers;
        }
        match link.is_reached() {
            Some(true) => PhoneWay::Reached,
            Some(false) => PhoneWay::Shut {
                why: self.connect_row().and_then(|row| row.note),
            },
            None => PhoneWay::On,
        }
    }

    /// Whether an address is that of its tunnel, also while it is not offered or nothing was heard
    /// yet: the app may have been paired there.
    pub(super) fn is_tunnel(&self, address: &str) -> bool {
        self.connect_switch.tunnel.as_deref() == Some(address) || looks_like_a_tunnel(address)
    }

    /// Whether it is on for another account than the one that is signed in here.
    pub(crate) fn connect_is_anothers(&self) -> bool {
        let user = match &self.connect_switch.sign_in {
            Some(SignIn::In { user, .. }) => user.as_deref(),
            _ => None,
        };
        matches!(&self.connect_switch.known, Known::Read(link) if link.is_anothers(user))
    }

    /// Links the machine, or ends its link, unless something is under way. `unencrypted` as in
    /// [`Ask::Switch`].
    pub(super) fn switch_connect(
        &mut self,
        account: Account,
        on: bool,
        unencrypted: Option<String>,
    ) {
        if self.connect_switch.switching.is_some() || self.connect_switch.holding.is_some() {
            return;
        }
        let number = self.next_access();
        let state = &mut self.connect_switch;
        state.waits = false;
        state.failure = None;
        state.unencrypted = None;
        // What was asked before the press says nothing about after it.
        state.asking = None;
        state.switching = Some(Switching {
            number,
            on,
            step: if on {
                LinkStep::Asking
            } else {
                LinkStep::Closing
            },
            ended: false,
            behind: false,
        });
        let ask = Ask::Switch {
            account,
            on,
            unencrypted,
        };
        self.act(Action::Connect { number, ask });
    }

    pub(super) fn connect_heard(&mut self, number: u64, heard: Heard) {
        match heard {
            Heard::State(known) => {
                let state = &mut self.connect_switch;
                if state.asking != Some(number) {
                    return;
                }
                state.asking = None;
                state.stale = false;
                state.fresh = true;
                state.holding = None;
                let ended = { state.switching.as_ref() }.is_some_and(|one| one.ended);
                if ended {
                    state.switching = None;
                } else if is_on(&state.known) != is_on(&known) {
                    // Why it failed is of a time when the machine stood otherwise. That the account
                    // may still list the machine holds until it is linked again.
                    let on = is_on(&known) == Some(true);
                    state.failure = state.failure.take().filter(|why| why.listed && !on);
                }
                if is_on(&known) == Some(true) {
                    state.unencrypted = None;
                }
                if let Known::Read(link) = &known {
                    state.tunnel = link.tunnel().or(state.tunnel.take());
                }
                state.known = known;
            }
            Heard::Held(held) => self.link_kept(number, held),
            Heard::Told(told) => {
                let switching = self.connect_switch.switching.as_mut();
                let Some(switching) = switching.filter(|one| one.number == number) else {
                    return;
                };
                match told {
                    Told::Step(step) => switching.step = step,
                    Told::Done(done) => {
                        switching.ended = true;
                        let on = switching.on;
                        self.connect_done(on, done);
                    }
                    Told::Unencrypted(address) => {
                        // Nothing was done: the machine stands as before the press.
                        self.connect_switch.switching = None;
                        self.connect_switch.unencrypted = Some(address);
                        // Whoever has left the page would take it for on.
                        if !self.connect_switch.shown {
                            let notice = Notice::info("Talia Connect is not on yet");
                            let words = "Nothing encrypts the way to the machine. The switch in \
                                         Sharing & access asks whether to go on.";
                            self.notify(notice.text(words));
                        }
                    }
                }
            }
        }
    }

    /// For a picture or a test, which has no account to press with.
    pub fn show_connect_step(&mut self, step: LinkStep) {
        self.connect_switch.switching = Some(Switching {
            number: 0,
            on: true,
            step,
            ended: false,
            behind: false,
        });
    }

    pub(crate) fn show_connect_question(&mut self, address: &str) {
        self.connect_switch.unencrypted = Some(address.to_owned());
    }

    pub(crate) fn show_connect_failure(&mut self, failure: Failure) {
        self.connect_switch.failure = Some(failure);
    }

    fn connect_done(&mut self, on: bool, done: Result<Option<String>, Failure>) {
        // Whatever it ended with, the machine says how it stands. Until then the row keeps saying
        // what was done last: a change that failed may have been made in part.
        self.connect_switch.due = None;
        self.connect_switch.unlisted = true;
        if on {
            // It may have been given the right.
            self.ask_session();
        }
        let notice = match done {
            Ok(note) => {
                let (title, words) = if on {
                    (
                        "Talia Connect linked",
                        "This environment is available through Talia Connect.",
                    )
                } else {
                    (
                        "Talia Connect unlinked",
                        "This environment is no longer available through Talia Connect.",
                    )
                };
                Notice::success(title).text(note.unwrap_or_else(|| words.to_owned()))
            }
            Err(failure) => {
                let notice = Notice::error("Could not update Talia Connect").text(&failure.short);
                self.connect_switch.failure = Some(failure);
                notice
            }
        };
        self.notify(notice);
    }

    /// Whether the account's list has to be asked for, because a press has ended.
    fn asks_connect_list(&mut self, roster: &Roster) -> bool {
        // What is on its way may have been asked before the press.
        !roster.asking && std::mem::take(&mut self.connect_switch.unlisted)
    }

    /// What the account's list says of the last press. True when that is something new.
    fn hear_connect_list(&mut self, server: &str, roster: &Roster) -> bool {
        let state = &mut self.connect_switch;
        let mut machines = roster.machines.iter();
        let is_new = !roster.asking && !state.unlisted;
        let known = is_new && roster.sign_in.is_some() && roster.problem.is_none();
        if !known || machines.any(|one| one.linked.environment_id == server) {
            return false;
        }
        let Some(failure) = state.failure.take_if(|failure| failure.listed) else {
            return false;
        };
        state.failure = failure.unlisted();
        true
    }

    /// Whoever waits for the state waits for what this session may do first. Where that was refused,
    /// it is asked again after a while: nothing else would.
    fn verify_again(&mut self, now: Millis) -> Option<Millis> {
        let refused = self.may(READ).is_none() && self.session_unverified().is_some();
        let state = &mut self.connect_switch;
        if !refused || !state.wanted {
            state.verify = None;
            return None;
        }
        let due = *state.verify.get_or_insert(now + SOON);
        if due > now {
            return Some(due);
        }
        state.verify = Some(now + SOON);
        self.ask_session();
        Some(now + SOON)
    }

    /// What there is to do now, with when to look again.
    fn tend_connect_link(&mut self, now: Millis) -> Option<Millis> {
        let shown = self.own_settings_page() == Some(Page::Access);
        let opened = !std::mem::replace(&mut self.connect_switch.shown, shown) && shown;
        let there = self.connect_there();
        // An app without Talia Connect asks too: the page says who gets to the machine, and only its
        // answer tells whether devices of an account do.
        let state = &mut self.connect_switch;
        if !shown && !state.wanted {
            state.fresh = false;
        }
        if opened {
            state.due = None;
        }
        let ended = state.switching.as_ref().map(|one| one.ended);
        if !there {
            if ended == Some(true) {
                // It cannot be asked. The row says that it is not known.
                state.switching = None;
            }
            state.holding.take_if(|one| one.ended);
            return None;
        }
        if { state.holding.as_ref() }.is_some_and(|one| !one.ended) {
            return None;
        }
        // Under way: it is asked at the end, also when the page is closed by then.
        if ended == Some(false)
            || !(shown || state.wanted || ended == Some(true))
            || state.asking.is_some()
        {
            return None;
        }
        if self.may(READ) != Some(true) && ended.is_none() {
            return self.verify_again(now);
        }
        // Somebody waits for it in "Use in another app (MCP)", too.
        let runs = self.connect_row().is_some_and(|row| row.command.is_some())
            || (self.mcp_wizard().is_some() && self.connect_reached() != Some(true));
        let sooner = if runs { AGAIN - SOON } else { 0 };
        let due = self.connect_switch.due.map(|due| due - sooner);
        match due.filter(|due| *due > now) {
            Some(due) => Some(due),
            None => {
                self.ask_connect_state(now);
                None
            }
        }
    }
}

impl App {
    /// The machine that the page about phones speaks of, and whether that is this computer: else it
    /// is the shown one, where the app has none here.
    pub(crate) fn computer_for_phone(&self) -> (&str, bool) {
        match self.this_computer() {
            Some(here) => (here, true),
            None => (self.shown_server(), false),
        }
    }

    /// Where the person's machines are in any browser.
    pub(crate) fn connect_page_address(&self) -> &str {
        self.connect_account()
            .map_or(Place::usual_page(), Account::page_address)
    }

    /// After the servers were heard, and before the row is drawn.
    pub(super) fn tend_connect_switch(&mut self, tx: &mut Tx) -> bool {
        let now = self.time();
        let account = self.connect_account().cloned();
        let service = account.as_ref().map(Account::service);
        let roster = account.as_ref().map(Account::roster);
        let sign_in = self.connect_sign_in().cloned();
        let (mut changed, mut due, mut asks) = (false, None, false);
        for server in self.all_servers() {
            let listed = self.connect.origin_of(&server).map(str::to_owned);
            // As the setup after a sign-in names it.
            let here = self.this_computer() == Some(&*server);
            let Some(main) = self.server_mut(&server) else {
                continue;
            };
            changed |= main.hear_link_behind();
            let state = &mut main.connect_switch;
            changed |= std::mem::replace(&mut state.this_computer, here) != here;
            changed |= state.listed != listed;
            state.listed = listed;
            if state.sign_in != sign_in || state.service.as_deref() != service {
                state.sign_in.clone_from(&sign_in);
                state.service = service.map(str::to_owned);
                changed = true;
            }
            // Its end may have been said to a connection that is gone altogether.
            if let (Some(account), Some(one)) = (&account, &mut state.switching)
                && one.behind
                && !account.is_switching(&server)
            {
                one.ended = true;
            }
            if let Some(roster) = &roster {
                // Before it is asked again: this list is of before the press.
                changed |= main.hear_connect_list(&server, roster);
                asks |= main.asks_connect_list(roster);
            }
            let next = main.tend_connect_link(now);
            due = due.into_iter().chain(next).min();
        }
        if asks {
            self.refresh_connect();
        }
        if let Some(due) = due {
            tx.wake_at_unix_key(WAKE, due);
        }
        changed
    }

    /// The switch of the shown machine. Without a sign-in, turning it on leads there first and goes
    /// on after it.
    pub fn press_connect_switch(&mut self, on: bool) {
        let server = self.shown_server().to_owned();
        if on && self.connect_who().is_none() {
            let Some(main) = self.main_mut() else {
                return;
            };
            if std::mem::replace(&mut main.connect_switch.waits, true) {
                return;
            }
            main.connect_switch.failure = None;
            self.sign_in_to_connect(move |app, signed_in, _| {
                let account = app.connect_account().cloned();
                // A server that was taken out of the app meanwhile is not linked.
                let Some(main) = app.server_mut(&server) else {
                    return;
                };
                let waited = std::mem::take(&mut main.connect_switch.waits);
                if let Some(account) = account.filter(|_| waited && signed_in) {
                    main.switch_connect(account, true, None);
                }
            });
            return;
        }
        let account = self.connect_account().cloned();
        if let (Some(account), Some(main)) = (account, self.main_mut()) {
            main.switch_connect(account, on, None);
        }
    }

    /// "Use it" below the switch: the yes to the way that was asked about, for this one link. Where the
    /// client goes over another by now, it asks about that one.
    pub fn link_unencrypted(&mut self) {
        let row = self.main().and_then(Main::connect_row);
        if !row.is_some_and(|row| row.asks) {
            return;
        }
        let account = self.ask_account("link without encryption").cloned();
        if let (Some(account), Some(main)) = (account, self.main_mut()) {
            let address = main.connect_switch.unencrypted.clone();
            main.switch_connect(account, true, address);
        }
    }

    /// Gives up the sign-in that the switch led to.
    pub fn give_up_connect_switch(&mut self) {
        if let Some(main) = self.main_mut() {
            main.connect_switch.waits = false;
        }
        self.cancel_connect_sign_in();
    }
}

#[cfg(test)]
mod tests {
    use super::super::Server;
    use super::*;

    fn fresh() -> Main {
        Main::new(Server::Scripted(Vec::new()))
    }

    #[test]
    fn what_is_under_way_goes_over_to_a_new_connection() {
        let mut old = fresh();
        old.connect_switch.sign_in = Some(SignIn::Out { why: None });
        old.show_connect_step(LinkStep::Making);
        old.connect_switch.waits = true;
        let mut new = fresh();
        new.take_over(old);
        assert!(new.connect_switch.waits);
        let words = |main: &Main| main.connect_row().expect("a row").words;
        assert_eq!(words(&new), LinkStep::Making.words());
        // The old connection goes on telling of it.
        new.connect_heard(0, Heard::Told(Told::Step(LinkStep::Opening)));
        assert_eq!(words(&new), LinkStep::Opening.words());
        new.connect_heard(0, Heard::Told(Told::Done(Ok(None))));
        let said = new.notices_said();
        assert!(
            said.iter()
                .any(|(_, title, _)| title == "Talia Connect linked")
        );

        // Why it failed goes over too.
        let failure = crate::connect_switch_scenes::no_place();
        new.connect_switch.switching = None;
        new.connect_switch.holding = Some(Holding {
            number: 1,
            which: Kept::Webhooks,
            on: true,
            ended: false,
        });
        new.show_connect_failure(failure.clone());
        let mut newer = fresh();
        newer.take_over(new);
        // Its answer comes to nobody.
        assert!(newer.connect_switch.holding.is_none());
        let note = newer.connect_row().expect("a row").note;
        assert_eq!(note, Some(failure.words));
    }
}

//! Sharing & access: whether a machine is in the person's Talia Connect account, and switching
//! that. What is done is the client library's ([`talia_native_client::connect`]); here is what is
//! known of each server, and which press is under way.
//!
//! It is the server's own state and not the page's: the settings can be closed, or be about another
//! machine, and what came of a press is there and said all the same.

use rune::{Tx, WakeKey};
use talia_native_client::Action;
use talia_native_client::connect::{
    Account, Ask, Facts, Failure, Heard, Known, LinkStep, May, Row, SignIn, Told,
};
use talia_native_client::connection::State as Connection;
use talia_native_client::time::Millis;

use super::notices::Notice;
use super::settings::Page;
use super::{App, Main};

const WAKE: WakeKey = WakeKey::new(290);
/// As the web app: the machine looks at its tunnel again as often.
const AGAIN: Millis = 30_000;

const READ: &str = "relay:read";
const WRITE: &str = "relay:write";
const CONFIGURE: &str = "relay:configure";

#[derive(Default)]
pub struct State {
    known: Known,
    /// The connection was away since then.
    stale: bool,
    /// The question under way how it stands.
    asking: Option<u64>,
    /// When it is asked next. None: at once, when the page is shown.
    due: Option<Millis>,
    /// The page was shown at the last look.
    shown: bool,
    /// The press under way.
    switching: Option<Switching>,
    /// How the last one ended, when not well.
    failure: Option<Failure>,
    /// It is to be turned on once somebody is signed in.
    waits: bool,
    /// As of the last look. None where the app has no Talia Connect.
    sign_in: Option<SignIn>,
}

struct Switching {
    number: u64,
    on: bool,
    step: LinkStep,
    /// It has ended, and how the machine stands since is being asked.
    ended: bool,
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
        let state = &self.connect_switch;
        let sign_in = state.sign_in.as_ref()?;
        Some(Row::of(&Facts {
            known: &state.known,
            may: May {
                read: self.may(READ),
                write: self.may(WRITE),
                configure: self.may(CONFIGURE),
            },
            sign_in,
            waits: state.waits,
            doing: state.switching.as_ref().map(|one| one.step),
            failure: state.failure.as_ref(),
            away: state.stale,
        }))
    }

    /// Whether the row about approving devices stands under it: only a tunnel lets them in. Where
    /// the app cannot tell, it stands.
    pub(crate) fn connect_lets_in(&self) -> bool {
        let state = &self.connect_switch;
        match &state.known {
            _ if state.sign_in.is_none() || self.may(READ) == Some(false) => true,
            Known::Read(link) => link.is_on(),
            Known::Unread => false,
            Known::Old | Known::Failed(_) => true,
        }
    }

    /// The connection is away: what was last heard may no longer hold.
    pub(super) fn connect_switch_lost(&mut self) {
        let state = &mut self.connect_switch;
        state.stale = true;
        state.due = None;
        // Whatever comes of that is from before.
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

    /// Links the machine, or ends its link, unless something is under way.
    fn switch_connect(&mut self, account: Account, on: bool) {
        if self.connect_switch.switching.is_some() {
            return;
        }
        let number = self.next_access();
        let state = &mut self.connect_switch;
        state.waits = false;
        state.failure = None;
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
        });
        let ask = Ask::Switch { account, on };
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
                let ended = { state.switching.as_ref() }.is_some_and(|one| one.ended);
                if ended {
                    state.switching = None;
                } else if is_on(&state.known) != is_on(&known) {
                    // Why it failed is of a time when the machine stood otherwise.
                    state.failure = None;
                }
                state.known = known;
            }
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
                }
            }
        }
    }

    /// For a picture, which has no account to press with.
    pub(crate) fn show_connect_step(&mut self, step: LinkStep) {
        self.connect_switch.switching = Some(Switching {
            number: 0,
            on: true,
            step,
            ended: false,
        });
    }

    pub(crate) fn show_connect_failure(&mut self, failure: Failure) {
        self.connect_switch.failure = Some(failure);
    }

    fn connect_done(&mut self, on: bool, done: Result<Option<&'static str>, Failure>) {
        // Whatever it ended with, the machine says how it stands. Until then the row keeps saying
        // what was done last: a change that failed may have been made in part.
        self.connect_switch.due = None;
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
                Notice::success(title).text(note.unwrap_or(words))
            }
            Err(failure) => {
                let notice = Notice::error("Could not update Talia Connect").text(&failure.short);
                self.connect_switch.failure = Some(failure);
                notice
            }
        };
        self.notify(notice);
    }

    /// What there is to do now, with when to look again.
    fn tend_connect_link(&mut self, now: Millis) -> Option<Millis> {
        let shown = self.own_settings_page() == Some(Page::Access);
        let opened = !std::mem::replace(&mut self.connect_switch.shown, shown) && shown;
        let there = self.connect_there();
        let state = &mut self.connect_switch;
        state.sign_in.as_ref()?;
        if opened {
            state.due = None;
        }
        let ended = state.switching.as_ref().map(|one| one.ended);
        if !there {
            if ended == Some(true) {
                // It cannot be asked. The row says that it is not known.
                state.switching = None;
            }
            return None;
        }
        // Under way: it is asked at the end, also when the page is closed by then.
        if ended == Some(false) || !(shown || ended == Some(true)) || state.asking.is_some() {
            return None;
        }
        if self.may(READ) != Some(true) && ended.is_none() {
            return None;
        }
        match self.connect_switch.due.filter(|due| *due > now) {
            Some(due) => Some(due),
            None => {
                self.ask_connect_state(now);
                None
            }
        }
    }
}

impl App {
    /// After the servers were heard, and before the row is drawn.
    pub(super) fn tend_connect_switch(&mut self, tx: &mut Tx) -> bool {
        let now = self.time();
        let sign_in = self.connect_sign_in().cloned();
        let sign_in = sign_in.or_else(|| self.pictured_sign_in.clone());
        let (mut changed, mut due) = (false, None);
        for server in self.all_servers() {
            let Some(main) = self.server_mut(&server) else {
                continue;
            };
            if main.connect_switch.sign_in != sign_in {
                main.connect_switch.sign_in.clone_from(&sign_in);
                changed = true;
            }
            let next = main.tend_connect_link(now);
            due = due.into_iter().chain(next).min();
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
                    main.switch_connect(account, true);
                }
            });
            return;
        }
        let account = self.connect_account().cloned();
        if let (Some(account), Some(main)) = (account, self.main_mut()) {
            main.switch_connect(account, on);
        }
    }

    /// Gives up the sign-in that the switch led to.
    pub fn give_up_connect_switch(&mut self) {
        if let Some(main) = self.main_mut() {
            main.connect_switch.waits = false;
        }
        self.cancel_connect_sign_in();
    }

    /// Draws the row as for somebody who is signed in or not, without an account: for a picture.
    pub fn picture_sign_in(&mut self, sign_in: SignIn) {
        self.pictured_sign_in = Some(sign_in);
    }
}

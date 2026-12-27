//! What comes after a sign-in to Talia Connect: the dialog that offers to link this computer's server
//! and shows the other machines (`ConnectOnboardingDialog.tsx` and `connectOnboarding.ts` of the web
//! app), and the question at the first start whether to sign in at all (`DesktopSignInStep.tsx`).
//!
//! The dialog opens by itself, so it must take nothing that was meant for something else: it waits
//! until no menu and no other dialog is open, nothing is being typed and the person has rested for a
//! moment, and what has only just come takes no press. Nothing is linked without a press, and what a
//! press links is the server that the dialog has named since it opened.

use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::{Duration, Instant};

use rune::{ElementInfo, Tx, WakeKey};
use serde_json::{Value, json};
use talia_native_client::access;
use talia_native_client::connect::{Command, Control, SignIn};
use talia_native_client::time::Millis;

use super::settings::Page;
use super::welcome_pages::Place;
use super::{App, Main, Screen};
use crate::composer;
use crate::keys::{LAYERS, settled};

const WAKE: WakeKey = WakeKey::new(292);
/// The web app's `CONNECT_ONBOARDING_OPT_OUT_STORAGE_KEY`, and the name of its list.
const OPT_OUT: &str = "t3code:connect-onboarding-opt-out:v1";
const ACCOUNTS: &str = "optOutAccounts";
/// The web app's `SKIPPED_STORAGE_KEY`.
const SKIPPED: &str = "t3code:desktop-welcome-sign-in-skipped:v1";
/// How long it is waited until this computer's server has said how it stands. The web app waits for
/// ever, and a server that is away would keep the other machines from being shown.
const PATIENCE: Millis = 10_000;
/// How often it is looked whether the dialog can open.
const LOOK: Millis = 500;
/// No key and no movement of the pointer for this long.
const REST: Duration = Duration::from_secs(1);
/// As the web app's `refreshWhileEmpty`.
const EMPTY_AGAIN: Millis = 5_000;

const NOT_SAVED: &str = "The server did not confirm that new devices need approval, so nothing was \
    linked. Try again.";
const ANOTHERS: &str = "It is linked to another Talia Connect account. To link it to yours, turn \
    Talia Connect off for it first: Settings → Sharing & access.";
const UNHEARD: &str = "The server on this computer has not said yet whether it can be linked. The \
    switch for it is in the settings, under Sharing & access.";

/// Whether somebody is signed in, as of the last look at which that was known.
#[derive(Default, PartialEq, Eq)]
enum Seen {
    #[default]
    NotYet,
    Out,
    In(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    Publish,
    Devices,
}

/// Whether this computer's server can be linked in the dialog.
pub(crate) enum Offer {
    /// It has not said it yet.
    Unknown,
    /// It cannot, with why, where there is a server.
    Not(Option<String>),
    Yes,
}

/// What "Continue" has set going.
enum Doing {
    /// New devices are to need approval. It hears why that was not saved.
    Approval(Receiver<Option<String>>),
    Linking,
}

/// The dialog.
pub(crate) struct Setup {
    /// Whose sign-in it is about.
    account: String,
    /// This computer's server when it opened: the one it names and links.
    pub(crate) server: Option<String>,
    pub(crate) step: Step,
    pub(crate) publish: bool,
    pub(crate) approval: bool,
    pub(crate) never_again: bool,
    doing: Option<Doing>,
    pub(crate) problem: Option<String>,
    /// When what can be pressed changed last, by the window's clock.
    changed: f64,
    /// When the account's machines were asked for last.
    listed_at: Option<Millis>,
}

impl Setup {
    fn new(account: String, server: Option<String>, step: Step, clock: f64) -> Self {
        Self {
            account,
            server,
            step,
            publish: true,
            // The owner's decision, and the web app's: only whoever ticks it has it.
            approval: false,
            never_again: false,
            doing: None,
            problem: None,
            changed: clock,
            listed_at: None,
        }
    }

    /// "Continue" is under way: nothing can be changed, and the dialog cannot be closed.
    pub(crate) fn is_busy(&self) -> bool {
        self.doing.is_some()
    }
}

/// Somebody has signed in, and the dialog has not opened yet.
struct Requested {
    account: String,
    since: Millis,
}

#[derive(Default)]
pub struct State {
    seen: Seen,
    requested: Option<Requested>,
    /// When it was looked last whether it can open.
    looked: Option<Millis>,
    pub(crate) open: Option<Setup>,
    /// Those that want no dialog, where that could not be written down.
    opted_out: Vec<String>,
    /// "Skip for now" was pressed, now or before. None until that was read.
    skipped: Option<bool>,
    /// Somebody was signed in since the start: the first start does not ask any more.
    passed: bool,
    /// When the person last pressed a key or moved the pointer. None: Rune is asked.
    last_input: Option<fn() -> Option<Instant>>,
}

/// Why the organization that manages this server does not allow Talia Connect, if so
/// (`managedCapabilityDenial`).
fn denied(config: &Value) -> Option<String> {
    let policy = &config["managedPolicy"];
    (policy["limits"]["connect"] == false).then(|| {
        let organization = policy["organization"].as_str();
        let organization = organization.unwrap_or("Your organization");
        format!("{organization}'s policy does not allow Talia Connect.")
    })
}

/// Whether something is open or being typed that the dialog would come over. `drafted`: there are
/// words in the message field, which has the keyboard also when nobody writes. Any other field is
/// taken for full: an empty one shows what is to be written there, as if it were in it. So is a web
/// page or a phone's screen for as long as it has the keyboard: what is typed there is not known
/// here, and on a Mac the keys go to the page's own view, so that [`REST`] does not hear them.
fn is_taken(shown: &[ElementInfo], drafted: bool) -> bool {
    { shown.iter().filter(|one| !one.exiting) }.any(|one| {
        let field = matches!(
            one.role,
            "textbox" | "searchbox" | "combobox" | "document" | "application"
        );
        let message = one.path.split('/').any(|part| part == composer::FIELD);
        // Another field of messages, as a side chat's, has its own words.
        let empty = message
            && !drafted
            && one.preedit_range.is_none()
            && one.edit_range.is_none_or(|range| range == [0, 0]);
        let typed = one.focused && field && !empty;
        typed || LAYERS.contains(&one.role)
    })
}

impl App {
    /// After the switches of the servers were tended.
    pub(super) fn tend_connect_setup(&mut self, tx: &mut Tx) -> bool {
        let now = self.time();
        let mut changed = self.follow_setup_account(now);
        changed |= self.follow_welcome_question();
        self.look_at_own_link(now);
        if self.connect_setup.requested.is_some() {
            self.wait_for_setup(now, tx);
        }
        changed | self.go_on_with_setup(now, tx)
    }

    /// Somebody who is signed in at the start is none who signs in.
    fn follow_setup_account(&mut self, now: Millis) -> bool {
        let seen = match self.connect_sign_in() {
            None | Some(SignIn::Loading) => return false,
            Some(SignIn::Out { .. } | SignIn::Under(_)) => Seen::Out,
            Some(SignIn::In { id, user, .. }) => Seen::In(user.as_ref().unwrap_or(id).clone()),
        };
        if self.connect_setup.seen == seen {
            return false;
        }
        let wants = matches!(&seen, Seen::In(account) if !self.opted_out(account));
        let state = &mut self.connect_setup;
        // It was about somebody who is gone. That it is not wanted again was not said to the end.
        state.requested = None;
        let same =
            |setup: &mut Setup| matches!(&seen, Seen::In(account) if *account == setup.account);
        let closed = state.open.take_if(|setup| !same(setup)).is_some();
        if let Seen::In(account) = &seen {
            state.passed = true;
            if wants && state.seen != Seen::NotYet {
                state.looked = None;
                state.requested = Some(Requested {
                    account: account.clone(),
                    since: now,
                });
            }
        }
        state.seen = seen;
        closed
    }

    /// Has this computer's server asked how it stands, while the dialog or the page about phones
    /// needs it, and each server whose webhook is looked at.
    fn look_at_own_link(&mut self, now: Millis) {
        let state = &self.connect_setup;
        let wanted = match &state.open {
            Some(setup) => setup.server.clone(),
            None if state.requested.is_some() => self.this_computer().map(str::to_owned),
            None => None,
        };
        let on_page = self.main().and_then(Main::settings_page) == Some(Page::Phone);
        let of_page = on_page.then(|| self.computer_for_phone().0.to_owned());
        for server in self.all_servers() {
            let is = [&wanted, &of_page].contains(&&Some(server.clone()));
            if let Some(main) = self.server_mut(&server) {
                let is = is || main.webhook_is_public();
                main.want_connect_state(is, now);
            }
        }
    }

    fn opted_out(&self, account: &str) -> bool {
        let kept = self.store.device().value(OPT_OUT);
        let mut kept = kept[ACCOUNTS].as_array().into_iter().flatten();
        let here = &self.connect_setup.opted_out;
        here.iter().any(|one| one == account) || kept.any(|one| one == account)
    }

    /// Opens the dialog when that takes nothing from the person.
    fn wait_for_setup(&mut self, now: Millis, tx: &mut Tx) {
        let Some(requested) = &self.connect_setup.requested else {
            return;
        };
        let patient = (0..PATIENCE).contains(&(now - requested.since));
        // On the empty first screen the machines of the account come by themselves
        // (`homeScreenAddsComputers`).
        let empty = matches!(self.screen, Screen::Pairing(_))
            && self.machines.known.is_empty()
            && !self.here.looked_after();
        if empty {
            self.connect_setup.requested = None;
            return;
        }
        if !matches!(self.screen, Screen::Main(_)) {
            return;
        }
        let last = self.connect_setup.looked.filter(|at| *at <= now);
        if let Some(due) = last.map(|at| at + LOOK).filter(|due| *due > now) {
            tx.wake_at_unix_key(WAKE, due);
            return;
        }
        self.connect_setup.looked = Some(now);
        tx.wake_at_unix_key(WAKE, now + LOOK);
        let server = self.this_computer().map(str::to_owned);
        let last_input = self.connect_setup.last_input.unwrap_or(rune::last_input);
        // A press on the switch that led to the sign-in goes on first.
        let main = server.as_deref().and_then(|id| self.screen_of(id));
        let switches = main.is_some_and(Main::switches_connect);
        let unknown = matches!(self.offer_of(server.as_deref()), Offer::Unknown);
        let rests = last_input().is_none_or(|at| at.elapsed() >= REST);
        if switches || unknown && patient || !rests {
            return;
        }
        tx.read_elements(|app: &mut App, shown, tx| {
            let drafted = app.main().is_some_and(|main| !main.draft.text.is_empty());
            if is_taken(shown, drafted) {
                tx.live_only();
            } else {
                app.open_setup(tx.clock());
            }
        });
    }

    fn open_setup(&mut self, clock: f64) {
        let Some(requested) = self.connect_setup.requested.take() else {
            return;
        };
        let server = self.this_computer().map(str::to_owned);
        let step = match self.offer_of(server.as_deref()) {
            Offer::Yes => Step::Publish,
            Offer::Not(_) | Offer::Unknown => Step::Devices,
        };
        self.connect_setup.open = Some(Setup::new(requested.account, server, step, clock));
    }

    /// For a picture, which has no account.
    pub(crate) fn show_setup(&mut self, step: Step) {
        let server = self.this_computer().map(str::to_owned);
        let setup = Setup::new("user_1".to_owned(), server, step, 0.0);
        self.connect_setup.open = Some(setup);
    }

    /// As if this account wanted no dialog, for tests that sign in for something else.
    pub fn never_set_up(&mut self, account: &str) {
        self.connect_setup.opted_out.push(account.to_owned());
    }

    /// Where the dialog hears of the person's last key and pointer, for tests, which have no window.
    pub fn rests_by(&mut self, last_input: fn() -> Option<Instant>) {
        self.connect_setup.last_input = Some(last_input);
    }

    /// Whether this server can be linked in the dialog, where it is this computer's.
    fn offer_of(&self, server: Option<&str>) -> Offer {
        let own = server.filter(|id| self.this_computer() == Some(*id));
        let Some(main) = own.and_then(|id| self.screen_of(id)) else {
            return Offer::Not(None);
        };
        if let Some(why) = denied(main.server_config().value()) {
            return Offer::Not(Some(why));
        }
        let Some(row) = main.connect_row() else {
            return Offer::Not(None);
        };
        if row.control == Control::Nothing {
            return Offer::Not(Some(row.words));
        }
        match main.may_connect() {
            _ if main.switches_connect() => Offer::Yes,
            // The dialog ends no link, and the server refuses a second one.
            _ if main.connect_is_anothers() => Offer::Not(Some(ANOTHERS.to_owned())),
            Some(false) if main.connect_is_on() => Offer::Not(Some(row.words)),
            // The server gives this session the right when it is pressed.
            Some(false)
                if matches!(
                    row.control,
                    Control::Switch {
                        on: false,
                        ready: true
                    }
                ) =>
            {
                Offer::Yes
            }
            Some(false) => Offer::Not(Some(row.note.unwrap_or(row.words))),
            Some(true) if !main.connect_unread() => Offer::Yes,
            _ => Offer::Unknown,
        }
    }

    pub(crate) fn setup_offer(&self) -> Offer {
        let setup = self.connect_setup.open.as_ref();
        self.offer_of(setup.and_then(|setup| setup.server.as_deref()))
    }

    /// Why this computer's server is left out, for the machines' step.
    pub(crate) fn setup_leaves_out(&self) -> Option<String> {
        match self.setup_offer() {
            Offer::Unknown => Some(UNHEARD.to_owned()),
            Offer::Not(why) => why,
            Offer::Yes => None,
        }
    }

    /// What to run on this computer instead, where the words say so.
    pub(crate) fn setup_command(&self) -> Option<Command> {
        let Offer::Not(Some(why)) = self.setup_offer() else {
            return None;
        };
        let server = self.connect_setup.open.as_ref()?.server.as_deref()?;
        let row = self.screen_of(server)?.connect_row()?;
        row.command.filter(|_| row.words == why)
    }

    /// The screen of the server that the dialog is about.
    pub(crate) fn setup_main(&self) -> Option<&Main> {
        self.screen_of(self.connect_setup.open.as_ref()?.server.as_deref()?)
    }

    /// The machines of the account but for this computer's.
    pub(crate) fn setup_machines(&self) -> Vec<&talia_native_client::connect::Listed> {
        let here = self.server_of_this_computer();
        let own = self.this_computer();
        { self.connect.roster.machines.iter() }
            .filter(|one| {
                let id = one.linked.environment_id.as_str();
                here.as_deref() != Some(id) && own != Some(id)
            })
            .collect()
    }

    fn go_on_with_setup(&mut self, now: Millis, tx: &mut Tx) -> bool {
        let Some(setup) = &mut self.connect_setup.open else {
            return false;
        };
        let clock = tx.clock();
        let mut changed = false;
        match &setup.doing {
            Some(Doing::Approval(hears)) => {
                let heard = match hears.try_recv() {
                    Err(TryRecvError::Empty) => return false,
                    Err(TryRecvError::Disconnected) => Some(NOT_SAVED.to_owned()),
                    Ok(failed) => failed,
                };
                setup.doing = None;
                let held = self.setup_main().is_some_and(|main| {
                    main.approval_required() == Some(true) && !main.approval_unsure()
                });
                match heard.or_else(|| (!held).then(|| NOT_SAVED.to_owned())) {
                    Some(why) => self.setup_failed(why, clock),
                    None => self.link_in_setup(clock),
                }
                changed = true;
            }
            Some(Doing::Linking) => {
                let main = self.setup_main();
                if main.is_some_and(Main::switches_connect) {
                    return false;
                }
                let on = main.is_some_and(Main::connect_is_on);
                if let Some(setup) = &mut self.connect_setup.open {
                    setup.doing = None;
                    setup.changed = clock;
                }
                // Why it did not work stands in the row.
                if on {
                    self.setup_goes_to(Step::Devices, clock);
                }
                changed = true;
            }
            None if setup.step == Step::Publish => {
                if matches!(self.setup_offer(), Offer::Not(_)) {
                    self.setup_goes_to(Step::Devices, clock);
                    changed = true;
                }
            }
            None => {}
        }
        self.list_for_setup(now, tx);
        changed
    }

    /// Asks for the account's machines when the step is opened, and again while there are none.
    fn list_for_setup(&mut self, now: Millis, tx: &mut Tx) {
        let none = self.setup_machines().is_empty();
        let asking = self.connect.roster.asking;
        let Some(setup) = &mut self.connect_setup.open else {
            return;
        };
        if setup.step != Step::Devices || !tx.window_visible() {
            return;
        }
        let last = setup.listed_at.filter(|at| *at <= now);
        let due = match last {
            Some(_) if !none => return,
            Some(at) => at + EMPTY_AGAIN,
            None => now,
        };
        if due > now {
            tx.wake_at_unix_key(WAKE, due);
            return;
        }
        setup.listed_at = Some(now);
        if !asking {
            self.refresh_connect();
        }
        if none {
            tx.wake_at_unix_key(WAKE, now + EMPTY_AGAIN);
        }
    }

    /// Whether a press in the dialog counts: what can be pressed has been there for longer than a
    /// press takes, and the key is not one that is still held down.
    pub(crate) fn takes_setup_press(&self, tx: &Tx) -> bool {
        let (clock, double) = (tx.clock(), tx.double_click_interval());
        let setup = self.connect_setup.open.as_ref();
        !tx.key_repeat() && setup.is_some_and(|setup| settled(setup.changed, clock, double))
    }

    /// The dialog is on the window.
    pub(crate) fn setup_appeared(&mut self, clock: f64) {
        if let Some(setup) = &mut self.connect_setup.open {
            setup.changed = clock;
        }
    }

    pub(crate) fn setup_goes_to(&mut self, step: Step, clock: f64) {
        if step == Step::Publish && !matches!(self.setup_offer(), Offer::Yes) {
            return;
        }
        if let Some(setup) = &mut self.connect_setup.open
            && !setup.is_busy()
        {
            setup.step = step;
            setup.changed = clock;
            setup.problem = None;
            setup.listed_at = None;
        }
    }

    /// Changes what is ticked, unless that is on its way to the server.
    pub(crate) fn change_setup(&mut self, change: impl FnOnce(&mut Setup)) {
        if let Some(setup) = &mut self.connect_setup.open
            && !setup.is_busy()
        {
            change(setup);
        }
    }

    fn setup_failed(&mut self, why: String, clock: f64) {
        if let Some(setup) = &mut self.connect_setup.open {
            setup.doing = None;
            setup.problem = Some(why);
            setup.changed = clock;
        }
    }

    /// "Continue". That new devices need approval is saved first: the machine is never reachable
    /// without it when that fails.
    pub(crate) fn apply_setup(&mut self, clock: f64) {
        let Some(setup) = &mut self.connect_setup.open else {
            return;
        };
        if setup.is_busy() || setup.step != Step::Publish {
            return;
        }
        setup.problem = None;
        let (approval, server) = (setup.approval, setup.server.clone());
        let main = server.as_deref().and_then(|id| self.server_mut(id));
        let Some(main) = main else {
            return self.setup_goes_to(Step::Devices, clock);
        };
        let held = main.approval_required() == Some(true) && !main.approval_unsure();
        if !approval || held {
            return self.link_in_setup(clock);
        }
        if main.approval_saving().is_some() || main.may(access::WRITE) != Some(true) {
            return self.setup_failed(NOT_SAVED.to_owned(), clock);
        }
        let (tell, hears) = channel();
        main.save_approval(true, move |_, failed| {
            let _ = tell.send(failed);
        });
        if let Some(setup) = &mut self.connect_setup.open {
            setup.doing = Some(Doing::Approval(hears));
            setup.changed = clock;
        }
    }

    /// Links the server that the dialog names, if it is to be. One that is linked stays as it is.
    fn link_in_setup(&mut self, clock: f64) {
        let Some(setup) = &self.connect_setup.open else {
            return;
        };
        let (publish, server) = (setup.publish, setup.server.clone());
        let account = self.connect_account().cloned();
        let offered = matches!(self.setup_offer(), Offer::Yes);
        let main = server.as_deref().and_then(|id| self.server_mut(id));
        let Some(main) = main.filter(|_| publish && offered) else {
            return self.setup_goes_to(Step::Devices, clock);
        };
        match main.connect_row().map(|row| row.control) {
            Some(Control::Switch { on: true, .. }) if !main.switches_connect() => {
                return self.setup_goes_to(Step::Devices, clock);
            }
            Some(Control::Switch { ready: true, .. }) => {}
            // It is away, or something else is under way. The row says so.
            _ => return,
        }
        let Some(account) = account else {
            self.ask_account("link");
            return;
        };
        main.switch_connect(account, true, None);
        if main.switches_connect()
            && let Some(setup) = &mut self.connect_setup.open
        {
            setup.doing = Some(Doing::Linking);
            setup.changed = clock;
        }
    }

    /// "Done", and Escape.
    pub(crate) fn leave_setup(&mut self) {
        let setup = self.connect_setup.open.take_if(|setup| !setup.is_busy());
        let Some(setup) = setup.filter(|setup| setup.never_again) else {
            return;
        };
        let account = setup.account;
        let kept = self.store.change_device(OPT_OUT, |before| {
            let mut all: Vec<Value> = before[ACCOUNTS].as_array().cloned().unwrap_or_default();
            if !all.iter().any(|one| *one == account) {
                all.push(json!(account));
            }
            json!({ ACCOUNTS: all })
        });
        // One that cannot be written down holds until the app is closed.
        if kept.is_err() {
            self.connect_setup.opted_out.push(account);
        }
    }

    /// The page of the account, where a machine is taken out of it.
    pub(crate) fn leave_setup_for_account(&mut self) {
        self.leave_setup();
        if self.connect_setup.open.is_some() {
            return;
        }
        self.leave_provider_on();
        if let Some(main) = self.main_mut() {
            main.open_settings(Page::Connect);
        }
    }

    /// Whether the first start still has to ask whether to sign in. Not where the service is not
    /// known, somebody is or was signed in, it was skipped before or a policy forbids it.
    pub(super) fn may_ask_to_sign_in(&self) -> bool {
        matches!(
            self.connect_sign_in(),
            Some(SignIn::Loading | SignIn::Out { .. } | SignIn::Under(_))
        ) && !self.question_is_answered()
    }

    fn question_is_answered(&self) -> bool {
        let state = &self.connect_setup;
        let skipped = state.skipped;
        let config = self.main().map(|main| main.server_config().value());
        state.passed
            || skipped.unwrap_or_else(|| self.store.device().value(SKIPPED) == true)
            || config.is_none_or(|config| denied(config).is_some())
    }

    /// The last page of the first start is through once somebody is signed in and has closed the
    /// dialog that comes with that.
    fn follow_welcome_question(&mut self) -> bool {
        if self.connect_setup.skipped.is_none() {
            let kept = self.store.device().value(SKIPPED);
            self.connect_setup.skipped = Some(kept == true);
        }
        let asks = self.main().is_some_and(|main| {
            let welcome = main.first_run.welcome.as_ref();
            welcome.is_some_and(|one| one.place == Place::Connect) && main.welcome_shown()
        });
        let state = &self.connect_setup;
        if !asks
            || state.requested.is_some()
            || state.open.is_some()
            || !self.question_is_answered()
        {
            return false;
        }
        self.end_first_start();
        true
    }

    /// "Skip for now" on that page, which gives up a sign-in that is under way, and "Go on" once
    /// somebody is signed in: the settings have what the dialog would have offered.
    pub(crate) fn leave_welcome_question(&mut self) {
        if matches!(self.connect_sign_in(), Some(SignIn::In { .. })) {
            self.connect_setup.requested = None;
        } else {
            self.cancel_connect_sign_in();
            self.connect_setup.skipped = Some(true);
            // One that cannot be written down is asked again by the next first start.
            let _ = self.store.change_device(SKIPPED, |_| json!(true));
        }
        self.end_first_start();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn focused(role: &'static str, path: &str, caret: usize) -> ElementInfo {
        ElementInfo {
            role,
            focused: true,
            path: path.to_owned(),
            edit_range: Some([caret, caret]),
            ..ElementInfo::default()
        }
    }

    #[test]
    fn nothing_that_is_typed_or_open_is_covered() {
        let message = "window/composer/message";
        assert!(!is_taken(&[], false));
        assert!(!is_taken(&[focused("button", "window/send", 0)], false));
        assert!(!is_taken(&[focused("textbox", message, 0)], false));
        assert!(is_taken(&[focused("textbox", message, 0)], true));
        assert!(is_taken(&[focused("textbox", message, 4)], false));
        assert!(is_taken(&[focused("textbox", "window/terminal", 0)], false));
        // A page in the browser panel, and a phone's screen, while they have the keyboard.
        for role in ["document", "application"] {
            let mut page = focused(role, "window/panel/page", 0);
            page.edit_range = None;
            assert!(is_taken(std::slice::from_ref(&page), false), "{role}");
            page.focused = false;
            assert!(!is_taken(&[page], false), "{role}");
        }
        for role in LAYERS {
            let mut open = focused(role, "window/open", 0);
            open.focused = false;
            assert!(is_taken(std::slice::from_ref(&open), false), "{role}");
            open.exiting = true;
            assert!(!is_taken(&[open], false), "{role}");
        }
    }

    #[test]
    fn the_organization_is_named_when_it_does_not_allow_it() {
        assert_eq!(denied(&json!({})), None);
        let limits = json!({"connect": false});
        let config = json!({"managedPolicy": {"organization": "Example Corp", "limits": limits}});
        let words = "Example Corp's policy does not allow Talia Connect.";
        assert_eq!(denied(&config).as_deref(), Some(words));
    }
}

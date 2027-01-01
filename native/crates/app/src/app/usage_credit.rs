//! Using a banked reset credit (`useResetCredit`): asked first, sent once, and after an answer
//! that did not come the limits are read again before another can be sent.

use std::cell::RefCell;
use std::io;
use std::rc::{Rc, Weak};

use serde_json::{Value, json};
use talia_native_client::connection::State as Connection;
use talia_native_client::limits::Checks;
use talia_native_client::time::{Millis, millis};
use talia_native_client::usage::not_spent;
use talia_native_client::usage::pools::{self, Offer};
use talia_native_client::{Call, Refusal, Store, tools, trackers, updates};

use crate::app::notices::Notice;
use crate::app::pages::Page;
use crate::app::usage_segment::part_of;
use crate::app::{App, Main};
use crate::keys::settled;

const CONSUME: &str = "provider.consumeResetCredit";

/// How long after a redemption ended a check can say what it did: the server's redemption takes
/// at most 20 s, its confirmation some 10 s more.
const SETTLED: Millis = 60_000;

/// A credit on its way or one that may have been used: nothing more is redeemed for its login
/// until a check made well after has read that login.
pub(super) struct Lock {
    id: u64,
    /// Alive while the screen it was sent from waits for the answer.
    running: Weak<()>,
    /// When the answer came or was given up; none while it is on its way.
    ended: Option<Millis>,
    driver: String,
    /// The login's address. Where the server says none, the machine, the instance and the whole
    /// key stand for the login.
    email: String,
    /// One address may have several; empty where the server says none.
    workspace: String,
    machine: String,
    input: Value,
    login: String,
}

impl Lock {
    fn running(&self) -> bool {
        self.running.strong_count() > 0
    }

    /// The instance or account the credit was sent for.
    fn own(&self, machine: &str, input: &Value) -> bool {
        let same = |key: &str| self.input[key] == input[key];
        self.machine == machine
            && ["instanceId", "sourceId", "accountId"]
                .into_iter()
                .all(same)
    }

    /// `workspace`: of what the offer redeems for.
    fn holds(&self, offer: &Offer, workspace: &str) -> bool {
        let email = email_of(offer);
        if self.email.is_empty() || email.is_empty() {
            return self.own(&offer.machine, &offer.input);
        }
        self.driver == offer.driver
            && self.email == email
            && (self.workspace.is_empty() || workspace.is_empty() || self.workspace == workspace)
    }

    /// Where this machine's configuration has the login, as the inputs that name it.
    fn places(&self, config: &Value, machine: &str) -> Vec<Value> {
        let mut found = signed_in(config, &self.driver, &self.email);
        if self.machine == machine {
            let mut input = self.input.clone();
            if let Some(input) = input.as_object_mut() {
                input.remove("creditId");
            }
            if !found.contains(&input) {
                found.push(input);
            }
        }
        found
    }

    /// Whether what `config` or an answer says of `input` is still this login. Where the credit
    /// was sent for, a reading that leaves the address or the workspace out counts.
    fn read_of(&self, config: &Value, machine: &str, input: &Value) -> bool {
        let Some(found) = pools::redeemed_for(config, input) else {
            return false;
        };
        let own = self.own(machine, input);
        let address = found["auth"]["email"]
            .as_str()
            .or_else(|| found["email"].as_str())
            .unwrap_or_default()
            .trim()
            .to_lowercase();
        let workspace = workspace_of(config, input);
        (address == self.email || own && (address.is_empty() || self.email.is_empty()))
            && (self.workspace.is_empty()
                || workspace == self.workspace
                || own && workspace.is_empty())
    }

    fn kept(&self) -> Value {
        json!({"driver": self.driver, "email": self.email, "workspace": self.workspace,
            "machine": self.machine, "input": self.input, "login": self.login,
            "ended": self.ended})
    }
}

fn email_of(offer: &Offer) -> &str {
    offer.login.split_once('\n').map_or("", |(_, email)| email)
}

fn workspace_of(config: &Value, input: &Value) -> String {
    let found = pools::redeemed_for(config, input);
    let workspace = found.and_then(|one| {
        let native = one["auth"]["workspaceId"].as_str();
        native.or_else(|| one["workspaceId"].as_str())
    });
    workspace.unwrap_or_default().trim().to_owned()
}

/// The locks of all machines. The app keeps them and writes them down, so that neither a machine
/// that is removed nor a restart loses one; every screen has the same list.
#[derive(Default)]
pub(crate) struct Ledger {
    next: u64,
    locks: Vec<Lock>,
    /// Logins whose limits are to be read again on every machine: driver and address.
    applied: Vec<(String, String)>,
    kept_in: Option<(Store, fn() -> Millis)>,
    /// What was written down could not be read: nothing goes out, and nothing is written over
    /// it.
    unread: bool,
}

pub(crate) type Book = Rc<RefCell<Ledger>>;

impl Ledger {
    /// What was written down before. One that was on its way then has ended by now.
    pub(crate) fn read(store: Store, clock: fn() -> Millis) -> Book {
        let mut book = Ledger::default();
        let kept = store.credit_locks();
        book.unread = kept.is_err();
        for one in kept.unwrap_or_default().as_array().into_iter().flatten() {
            let text = |key: &str| one[key].as_str().unwrap_or_default().to_owned();
            book.next += 1;
            book.locks.push(Lock {
                id: book.next,
                running: Weak::new(),
                ended: Some(one["ended"].as_i64().unwrap_or_else(clock)),
                driver: text("driver"),
                email: text("email"),
                workspace: text("workspace"),
                machine: text("machine"),
                input: one["input"].clone(),
                login: text("login"),
            });
        }
        book.kept_in = Some((store, clock));
        Rc::new(RefCell::new(book))
    }

    fn save(&self) -> io::Result<()> {
        let Some((store, _)) = &self.kept_in else {
            return Ok(());
        };
        if self.unread || store.credit_locks().is_err() {
            return Err(io::Error::other("the earlier ones cannot be read"));
        }
        let locks = self.locks.iter().map(Lock::kept).collect();
        store.keep_credit_locks(&Value::Array(locks))
    }

    /// Notes when the redemptions that are no longer waited for ended.
    fn note_ended(&mut self) {
        let Some(now) = self.kept_in.as_ref().map(|(_, clock)| clock()) else {
            return;
        };
        let mut noted = false;
        for one in &mut self.locks {
            // A time ahead of the clock, which was set back, counts as now.
            let over = one.ended.map_or(!one.running(), |ended| ended > now);
            if over {
                (one.ended, noted) = (Some(now), true);
            }
        }
        // What could not be written is in memory, and read as ended at the next start.
        if noted {
            let _ = self.save();
        }
    }

    fn drop_lock(&mut self, id: u64) {
        self.locks.retain(|one| one.id != id);
        // One that stays on disk only holds until the next refresh.
        let _ = self.save();
    }
}

/// What a person's refresh may open.
pub(super) struct Due {
    lock: u64,
    input: Value,
    /// The reading has to be newer than this.
    before: Millis,
}

/// How a login that waits is opened.
const OPENS: &str = "Refresh reads the limits again; a minute after sending, that opens it.";

/// The question before a credit is used.
#[derive(Clone)]
struct Asked {
    offer: Offer,
    /// The window whose bar it was asked from: the answer stands under that. Empty where it was
    /// asked elsewhere.
    window: String,
    /// When its dialog came up, on the window's clock.
    shown: Option<f64>,
    /// It came once the page had its figures, not with a press.
    alone: bool,
}

/// What came of a credit, or that it is on its way, for the bar it was asked from.
pub struct Told {
    pub driver: String,
    pub login: String,
    pub window: String,
    pub words: String,
    /// The machine whose screen says it, which says one thing at a time.
    pub machine: String,
}

#[derive(Default)]
pub struct State {
    asked: Option<Asked>,
    /// The credit that was pressed in the list over the message field, asked about as soon as it
    /// is known whether the session may use one.
    wished: Option<Value>,
    /// What is on its way, or what `said` is about.
    about: Option<Asked>,
    /// Held while what this screen sent is on its way.
    running: Option<Rc<()>>,
    book: Book,
    /// The environment of this screen.
    machine: String,
    said: Option<String>,
}

/// The credits are offered for the machines the page shows, and each is used, locked and
/// answered for by the screen of the machine it is sent to.
impl App {
    #[must_use]
    pub fn credit_offers(&self) -> Vec<Offer> {
        self.of_limits(pools::offers)
    }

    /// Something of the limits of the machines and providers that the page shows.
    pub(super) fn of_limits<T: Default>(
        &self,
        read: impl FnOnce(&[pools::Place<'_>], &[&str], Millis) -> T,
    ) -> T {
        let Some(main) = self.main() else {
            return T::default();
        };
        let hidden: Vec<&str> = main.usage.hidden().iter().map(|one| one.driver()).collect();
        let now = main.usage.limits_now();
        let machines = self.usage_machines();
        let places: Vec<pools::Place<'_>> = (machines.iter())
            .filter(|one| one.chosen)
            .filter_map(|one| {
                let screen = one.main.filter(|main| main.server_config().loaded())?;
                Some(pools::Place {
                    id: &one.id,
                    label: &one.label,
                    config: screen.server_config().value(),
                    checks: screen.limits_checks(true),
                })
            })
            .collect();
        read(&places, &hidden, now)
    }

    /// The screen of the machine a credit is sent to.
    #[must_use]
    pub fn credit_screen(&self, machine: &str) -> Option<&Main> {
        let mut machines = self.usage_machines().into_iter();
        machines.find(|one| one.id == machine)?.main
    }

    /// Gives every screen the app's list of locks, and tells it which machine it is.
    pub(super) fn credit_bind(&mut self) {
        self.credit_book.borrow_mut().note_ended();
        let book = self.credit_book.clone();
        let shown = self.machines.current.clone().unwrap_or_default();
        if let Some(main) = self.main_mut() {
            main.credit.book = book.clone();
            main.credit.machine = shown;
        }
        for (id, main) in self.machines.parked_mut() {
            main.credit.book = book.clone();
            main.credit.machine = id.to_owned();
        }
    }

    /// Has every machine read again the limits of a login that a credit was applied to.
    pub fn credit_tick(&mut self) -> bool {
        self.credit_bind();
        let applied = std::mem::take(&mut self.credit_book.borrow_mut().applied);
        if applied.is_empty() {
            return false;
        }
        let has = |main: &Main| {
            let config = main.server_config().value();
            (applied.iter()).any(|(driver, email)| !signed_in(config, driver, email).is_empty())
        };
        if let Some(main) = self.main_mut()
            && has(main)
        {
            main.read_credits_again();
        }
        for (_, main) in self.machines.parked_mut() {
            if matches!(main.view.connection, Connection::Connected { .. }) && has(main) {
                main.read_credits_again();
            }
        }
        true
    }

    /// Why this offer's credit cannot be used now, apart from the organisation's word.
    #[must_use]
    pub fn credit_off(&self, offer: &Offer) -> Option<String> {
        if self.credit_book.borrow().locks.iter().any(Lock::running) {
            return Some("Using…".to_owned());
        }
        match self.credit_screen(&offer.machine) {
            Some(screen) => screen.credit_locked(),
            None => Some("Not connected.".to_owned()),
        }
    }

    /// Why this login's credits wait, on whichever machine the credit was sent from.
    #[must_use]
    pub fn credit_held(&self, offer: &Offer) -> Option<&'static str> {
        let book = self.credit_book.borrow();
        let workspace = self
            .credit_screen(&offer.machine)
            .map_or_else(String::new, |screen| {
                workspace_of(screen.server_config().value(), &offer.input)
            });
        let held = (book.locks.iter()).any(|one| !one.running() && one.holds(offer, &workspace));
        held.then_some(
            "A credit may have been used. Refresh reads the limits again; a minute after \
             sending, that opens it.",
        )
    }

    /// Why this offer's credit cannot be used now, for whatever reason.
    #[must_use]
    pub fn credit_why_not(&self, offer: &Offer) -> Option<String> {
        self.credit_managed(offer)
            .or_else(|| self.credit_held(offer).map(str::to_owned))
            .or_else(|| self.credit_off(offer))
    }

    /// What the chosen machines say of the credits that were used last.
    #[must_use]
    pub fn credit_told(&self) -> Vec<Told> {
        let offers = self.credit_offers();
        // The shown machine says itself why a question went, chosen or not.
        let machines = { self.usage_machines().into_iter() }.filter(|one| one.chosen || one.shown);
        let told = machines.filter_map(|one| {
            let credit = &one.main?.credit;
            let Asked { offer, window, .. } = credit.about.as_ref()?;
            let words = if credit.running.is_some() {
                "Using reset credit…".to_owned()
            } else {
                let said = credit.said.clone()?;
                let mut theirs = (offers.iter())
                    .filter(|one| one.driver == offer.driver && one.login == offer.login);
                match theirs.any(|one| self.credit_held(one).is_some()) {
                    true => format!("{said} {OPENS}"),
                    false => said,
                }
            };
            Some(Told {
                driver: offer.driver.clone(),
                login: offer.login.clone(),
                window: window.clone(),
                words: format!("{}: {words}", offer.who),
                machine: one.id.clone(),
            })
        });
        told.collect()
    }

    /// The credit of the shown machine that `input` redeems is asked about on the limits page,
    /// which was just opened.
    pub fn wish_credit(&mut self, input: Value) {
        if let Some(main) = self.main_mut() {
            main.credit.wished = Some(input);
        }
        self.wish_settles(false);
    }

    /// The page's offer of the login whose credit the shown machine redeems with `input`. A login
    /// of several machines is redeemed on the one that read it last, which may be another.
    fn wished_offer(&self, input: &Value) -> Option<Offer> {
        let mut machines = self.usage_machines().into_iter();
        let shown = machines.find(|one| one.shown)?;
        let place = pools::Place {
            id: &shown.id,
            label: &shown.label,
            config: shown.main?.server_config().value(),
            checks: Checks::default(),
        };
        let now = self.main()?.usage.limits_now();
        let mut own = pools::offers(&[place], &[], now).into_iter();
        let own = own.find(|one| one.input == *input)?;
        let offers = self.credit_offers();
        let the_same = |one: &&Offer| one.input == own.input && one.machine == own.machine;
        // A login may have several kinds of credits: the one that was pressed, or none.
        let of_login = |one: &&Offer| {
            one.driver == own.driver && one.login == own.login && one.about == own.about
        };
        let found = { offers.iter().find(the_same) }.or_else(|| offers.iter().find(of_login));
        found.cloned()
    }

    /// `late`: the page had to wait for its figures, so what is asked now comes by itself.
    fn wish_settles(&mut self, late: bool) {
        let waits = self.main().is_none_or(|main| {
            main.credit.wished.is_none() || main.may_answer_providers().is_none()
        });
        if waits {
            return;
        }
        let there =
            self.main().is_some_and(Main::on_limits) && self.usage_asks_together().is_empty();
        let wished = self.main_mut().and_then(|main| main.credit.wished.take());
        let Some(wished) = wished.filter(|_| there) else {
            return;
        };
        let Some(offer) = self.wished_offer(&wished) else {
            if let Some(main) = self.main_mut() {
                main.notify(Notice::info(
                    "This account's reset credit is not among what the page shows",
                ));
            }
            return;
        };
        if self.credit_why_not(&offer).is_none() {
            self.ask_credit(offer, "");
            if let Some(asked) = self.main_mut().and_then(|main| main.credit.asked.as_mut()) {
                asked.alone = late;
            }
            return;
        }
        // Why not is said in the pop-up of the login.
        let part = self.of_limits(|places, hidden, now| {
            let pools = pools::read(places, hidden, now).pools.into_iter();
            let mut windows = pools
                .filter(|pool| pool.driver == offer.driver)
                .flat_map(|pool| pool.windows);
            let window = windows.find(|window| window.has(&offer.login))?;
            Some(part_of(&offer.driver, &window.key, &offer.login))
        });
        if let (Some(part), Some(main)) = (part, self.main_mut()) {
            main.close_segment();
            main.press_segment(&part);
        }
    }

    /// A question whose credit is no longer offered as it was goes, and says why.
    pub(super) fn credit_settles(&mut self) {
        self.wish_settles(true);
        let Some(asked) = self.main().and_then(|main| main.credit.asked.clone()) else {
            return;
        };
        if !self.credit_stands(&asked.offer)
            && let Some(main) = self.main_mut()
        {
            main.credit.asked = None;
            main.credit.changed(asked);
        }
    }

    fn credit_stands(&self, asked: &Offer) -> bool {
        self.credit_offers().iter().any(|one| one.is_still(asked))
    }

    /// Whether a refresh of the person's has to reach this screen, chosen or not: it has a
    /// login that waits.
    pub(super) fn credit_waits_for(&self, machine: &str, screen: &Main) -> bool {
        let config = screen.server_config().value();
        (self.credit_book.borrow().locks.iter())
            .any(|one| !one.running() && !one.places(config, machine).is_empty())
    }

    #[must_use]
    pub fn credit_managed(&self, offer: &Offer) -> Option<String> {
        self.credit_screen(&offer.machine)?.credit_managed(offer)
    }

    /// Asks whether this offer's credit is to be used, from the bar of `window`.
    pub fn ask_credit(&mut self, offer: Offer, window: &str) {
        if self.credit_why_not(&offer).is_some() {
            return;
        }
        if let Some(main) = self.main_mut() {
            main.credit.said = None;
            main.credit.asked = Some(Asked {
                offer,
                window: window.to_owned(),
                shown: None,
                alone: false,
            });
        }
        for (_, main) in self.machines.parked_mut() {
            main.credit.said = None;
        }
    }

    /// Uses the credit that was asked about, if it is still offered as it was.
    pub fn use_credit(&mut self) {
        let Some(main) = self.main_mut() else {
            return;
        };
        let Some(asked) = main.credit.asked.take() else {
            return;
        };
        if !main.on_limits() || self.credit_why_not(&asked.offer).is_some() {
            return;
        }
        if !self.credit_stands(&asked.offer) {
            if let Some(main) = self.main_mut() {
                main.credit.changed(asked);
            }
            return;
        }
        self.credit_bind();
        if let Some(screen) = self.usage_screen(&asked.offer.machine) {
            screen.send_credit(asked);
        }
    }
}

impl Main {
    #[must_use]
    pub fn credit_asked(&self) -> Option<&Offer> {
        self.credit.asked.as_ref().map(|asked| &asked.offer)
    }

    /// Whether the question came by itself.
    #[must_use]
    pub fn credit_question_came(&self) -> bool {
        self.credit.asked.as_ref().is_some_and(|asked| asked.alone)
    }

    #[must_use]
    pub fn credit_said(&self) -> Option<&str> {
        self.credit.said.as_deref()
    }

    /// Why no credit can be used now.
    #[must_use]
    pub fn credit_locked(&self) -> Option<String> {
        let why = match self.may_answer_providers() {
            None => "Checking…",
            Some(Err(())) => "Could not be checked.",
            Some(Ok(false)) => "This session may not manage the providers.",
            Some(Ok(true)) if self.credit.running.is_some() => "Using…",
            Some(Ok(true)) => return None,
        };
        Some(why.to_owned())
    }

    /// Why the organisation keeps this one as it is.
    #[must_use]
    pub fn credit_managed(&self, offer: &Offer) -> Option<String> {
        let path = if offer.input["sourceId"].is_string() {
            "providerInstances".to_owned()
        } else {
            format!("providerInstances.{}", offer.target())
        };
        tools::managed(self.server_config().value(), &path)
    }

    pub fn keep_credit(&mut self) {
        self.credit.asked = None;
    }

    fn on_limits(&self) -> bool {
        self.settings_page().is_none() && self.page() == Some(Page::Usage)
    }

    /// The question's dialog came up.
    pub fn credit_question_shown(&mut self, clock: f64) {
        if let Some(asked) = &mut self.credit.asked {
            asked.shown = Some(clock);
        }
    }

    /// Whether the question has stood for longer than a double click takes: a press before that
    /// was for what was there before.
    #[must_use]
    pub fn credit_question_stood(&self, clock: f64, double_click: f64) -> bool {
        let shown = self.credit.asked.as_ref().and_then(|asked| asked.shown);
        shown.is_some_and(|shown| settled(shown, clock, double_click))
    }

    fn send_credit(&mut self, asked: Asked) {
        self.credit.about = Some(asked.clone());
        let asked = asked.offer;
        let running = Rc::new(());
        let workspace = workspace_of(self.server_config().value(), &asked.input);
        let id = {
            let mut book = self.credit.book.borrow_mut();
            book.next += 1;
            let id = book.next;
            book.locks.push(Lock {
                id,
                running: Rc::downgrade(&running),
                ended: None,
                driver: asked.driver.clone(),
                email: email_of(&asked).to_owned(),
                workspace,
                machine: asked.machine.clone(),
                input: asked.input.clone(),
                login: asked.login.clone(),
            });
            // Written down before it goes, or it does not go.
            if let Err(error) = book.save() {
                book.locks.retain(|one| one.id != id);
                self.credit.said = Some(format!("Not sent: it could not be noted ({error})."));
                return;
            }
            id
        };
        self.credit.running = Some(running);
        let call = Call::change(CONSUME, asked.input);
        self.call(call, move |main, answer| {
            main.credit.running = None;
            match answer {
                Ok(result) => {
                    let said = result["warning"].as_str().map(str::to_owned);
                    let outcome = match result["outcome"].as_str() {
                        Some("reset") => Some("Reset applied. Your windows have cleared."),
                        Some("nothingToReset") => Some("Nothing to reset right now."),
                        Some("noCredit") => Some("No reset credit left."),
                        Some("alreadyRedeemed") => Some("That credit was already redeemed."),
                        _ => None,
                    };
                    if outcome.is_none() {
                        main.keep_lock();
                    } else {
                        if result["outcome"] == "reset" {
                            main.read_everywhere(id);
                        }
                        main.credit.book.borrow_mut().drop_lock(id);
                    }
                    main.credit.said = said.or_else(|| outcome.map(str::to_owned)).or_else(|| {
                        Some(
                            "No answer that can be read: the credit may have been used.".to_owned(),
                        )
                    });
                }
                Err(refusal) => main.credit_failed(id, &refusal),
            }
        });
    }

    fn read_everywhere(&mut self, id: u64) {
        let mut book = self.credit.book.borrow_mut();
        if let Some(lock) = book.locks.iter().find(|one| one.id == id)
            && !lock.email.is_empty()
        {
            let login = (lock.driver.clone(), lock.email.clone());
            book.applied.push(login);
        }
    }

    fn credit_failed(&mut self, id: u64, refusal: &Refusal) {
        if refusal.never_sent() {
            self.credit.book.borrow_mut().drop_lock(id);
            self.credit.said = Some("Not sent: there is no connection.".to_owned());
            return;
        }
        if not_spent(refusal) {
            self.credit.book.borrow_mut().drop_lock(id);
            self.credit.said = Some(trackers::why(refusal, ""));
            return;
        }
        let unanswered = updates::lost(refusal) || refusal.tag.is_empty();
        self.credit.said = Some(if unanswered {
            "No answer came: the credit may have been used.".to_owned()
        } else {
            trackers::why(refusal, "")
        });
        self.keep_lock();
    }

    /// The lock stays. What is read now may show the credit as gone; reading alone opens
    /// nothing.
    fn keep_lock(&mut self) {
        self.credit.book.borrow_mut().note_ended();
        self.read_credits_again();
    }

    fn read_credits_again(&mut self) {
        let payload = json!({"limitsOnly": true, "fresh": true});
        self.call(Call::read(pools::REFRESH, payload), |_, _| {});
    }

    /// The locks that a person's refresh, begun `now`, may open with what this machine reads.
    pub(super) fn credit_refresh_begins(&self, now: Millis) -> Vec<Due> {
        let config = self.server_config().value();
        let mut due = Vec::new();
        for one in &self.credit.book.borrow().locks {
            let Some(ended) = one.ended.filter(|ended| now - ended >= SETTLED) else {
                continue;
            };
            for input in one.places(config, &self.credit.machine) {
                // A source's accounts are not in the answer: what the configuration says of
                // them counts, and only a check made late enough.
                let before = if input["sourceId"].is_string() {
                    ended + SETTLED
                } else {
                    pools::checked_at(config, &input).unwrap_or(Millis::MIN)
                };
                due.push(Due {
                    lock: one.id,
                    input,
                    before,
                });
            }
        }
        due
    }

    /// The person's refresh answered: opens what it has read since.
    pub(super) fn credit_refreshed(&mut self, due: &[Due], answer: &Value) {
        let config = self.server_config().value();
        let opened: Vec<u64> = (self.credit.book.borrow().locks.iter())
            .filter(|one| {
                due.iter().filter(|due| due.lock == one.id).any(|due| {
                    let (of, read) = if due.input["sourceId"].is_string() {
                        (config, pools::checked_at(config, &due.input))
                    } else {
                        (answer, read_by(answer, &due.input))
                    };
                    one.read_of(of, &self.credit.machine, &due.input)
                        && read.is_some_and(|read| read > due.before)
                })
            })
            .map(|one| one.id)
            .collect();
        for id in opened {
            self.credit.book.borrow_mut().drop_lock(id);
        }
    }

    /// A question is not left waiting on a page or a tab that was left, or on a connection
    /// that was lost.
    pub(super) fn forget_credit_question(&mut self) {
        self.credit.asked = None;
        self.credit.wished = None;
    }
}

/// When the instance's limits were read, if the check that this answer is of read them: a
/// check stamps the instance and its limits with one time. One that failed to read leaves
/// the limits of before, and a turn's report stamps the limits alone.
fn read_by(answer: &Value, input: &Value) -> Option<Millis> {
    let mut providers = answer["providers"].as_array()?.iter();
    let provider = providers.find(|one| one["instanceId"] == input["instanceId"])?;
    let checked = millis(provider["checkedAt"].as_str()?)?;
    pools::checked_at(answer, input).filter(|read| *read == checked)
}

/// The instances and source accounts signed in to this address with this driver, as the inputs
/// that name them.
fn signed_in(config: &Value, driver: &str, email: &str) -> Vec<Value> {
    let here = |one: &Value, address: &Value| {
        let address = address.as_str().unwrap_or_default().trim().to_lowercase();
        !email.is_empty() && one["driver"] == driver && address == email
    };
    let providers = config["providers"].as_array().into_iter().flatten();
    let mut found: Vec<Value> = providers
        .filter(|one| here(one, &one["auth"]["email"]))
        .map(|one| json!({"instanceId": one["instanceId"]}))
        .collect();
    let sources = config["usageLimitSources"].as_array().into_iter().flatten();
    for source in sources {
        let accounts = source["accounts"].as_array().into_iter().flatten();
        found.extend(
            accounts
                .filter(|one| here(one, &one["email"]))
                .map(|one| json!({"sourceId": source["id"], "accountId": one["id"]})),
        );
    }
    found
}

impl State {
    fn changed(&mut self, asked: Asked) {
        self.about = Some(asked);
        self.said = Some("The limits have changed. Nothing was sent.".to_owned());
    }

    /// The server was paired again: the list goes over to its new screen, and what was on its
    /// way cannot be answered any more.
    pub(crate) fn take_over(&mut self, old: Self) {
        self.book = old.book;
        self.machine = old.machine;
        self.said = old.said;
        self.about = old.about;
        if old.running.is_some() {
            self.said = Some("No answer came: the credit may have been used.".to_owned());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Server;
    use talia_native_client::Action;

    fn offer() -> Offer {
        Offer {
            driver: "codex".to_owned(),
            login: "codex:someone@example.com\nsomeone@example.com".to_owned(),
            who: String::new(),
            summary: String::new(),
            count: 1,
            about: String::new(),
            action: "Use",
            input: json!({"instanceId": "codex"}),
            machine: String::new(),
        }
    }

    fn asked() -> Asked {
        Asked {
            offer: offer(),
            window: String::new(),
            shown: None,
            alone: false,
        }
    }

    #[test]
    fn a_lock_is_read_again_after_a_restart() {
        let folder = tempfile::tempdir().expect("a folder");
        let mut main = Main::new(Server::Scripted(Vec::new()));
        main.credit.book = Ledger::read(Store::new(folder.path()), || 5);
        main.send_credit(asked());
        // Quit with the answer still out.
        let again = Ledger::read(Store::new(folder.path()), || 9);
        let again = again.borrow();
        assert_eq!(again.locks.len(), 1);
        assert_eq!(again.locks[0].ended, Some(9));
        assert!(again.locks[0].holds(&offer(), ""));
    }

    #[test]
    fn a_lock_covers_an_offer_that_leaves_the_address_out_and_keeps_workspaces_apart() {
        let mut main = Main::new(Server::Scripted(Vec::new()));
        main.send_credit(asked());
        let book = main.credit.book.borrow();
        let lock = &book.locks[0];
        let mut unnamed = offer();
        unnamed.login = "here:codex\n".to_owned();
        assert!(lock.holds(&unnamed, ""));
        unnamed.input = json!({"instanceId": "other"});
        assert!(!lock.holds(&unnamed, ""));
        drop(book);
        let mut lock = main.credit.book.borrow_mut();
        let lock = &mut lock.locks[0];
        lock.workspace = "one".to_owned();
        assert!(lock.holds(&offer(), "one") && lock.holds(&offer(), ""));
        assert!(!lock.holds(&offer(), "two"));
        let read = |workspace: &str| {
            json!({"providers": [{"instanceId": "codex", "driver": "codex",
                "auth": {"email": "someone@example.com", "workspaceId": workspace}}]})
        };
        let input = json!({"instanceId": "codex"});
        assert!(lock.read_of(&read("one"), "", &input));
        assert!(!lock.read_of(&read("two"), "", &input));
    }

    #[test]
    fn a_clock_set_back_counts_from_now() {
        let folder = tempfile::tempdir().expect("a folder");
        let mut main = Main::new(Server::Scripted(Vec::new()));
        main.credit.book = Ledger::read(Store::new(folder.path()), || 5_000);
        main.send_credit(asked());
        main.credit.running = None;
        main.credit.book.borrow_mut().locks[0].ended = Some(90_000);
        main.credit.book.borrow_mut().note_ended();
        assert_eq!(main.credit.book.borrow().locks[0].ended, Some(5_000));
    }

    #[test]
    fn nothing_goes_out_while_the_earlier_locks_cannot_be_read() {
        let folder = tempfile::tempdir().expect("a folder");
        let file = folder.path().join("credit-locks.json");
        std::fs::write(&file, "[{\"driver\"").expect("written");
        let mut main = Main::new(Server::Scripted(Vec::new()));
        main.credit.book = Ledger::read(Store::new(folder.path()), || 5);
        main.send_credit(asked());
        assert!(main.credit_said().expect("words").starts_with("Not sent"));
        assert!(main.credit.book.borrow().locks.is_empty());
        assert_eq!(std::fs::read_to_string(file).expect("kept"), "[{\"driver\"");
    }

    #[test]
    fn a_credit_whose_lock_cannot_be_noted_is_not_sent() {
        let folder = tempfile::tempdir().expect("a folder");
        let file = folder.path().join("a-file");
        std::fs::write(&file, "").expect("written");
        let mut main = Main::new(Server::Scripted(Vec::new()));
        main.credit.book = Ledger::read(Store::new(file.join("in-it")), || 5);
        main.send_credit(asked());
        let Server::Scripted(actions) = &main.server else {
            panic!("a scripted server");
        };
        let sent =
            |one: &Action| matches!(one, Action::Call { call, .. } if call.method == CONSUME);
        assert!(!actions.iter().any(sent));
        assert!(main.credit_said().expect("words").starts_with("Not sent"));
        assert!(main.credit.book.borrow().locks.is_empty());
    }

    #[test]
    fn a_refusal_that_used_nothing_opens_at_once_and_any_other_waits() {
        let mut main = Main::new(Server::Scripted(Vec::new()));
        let mut refused = |text: &str| {
            main.send_credit(asked());
            main.credit.running = None;
            let id = main.credit.book.borrow().next;
            let refusal = Refusal {
                tag: "ProviderSetupError".to_owned(),
                text: text.to_owned(),
            };
            main.credit_failed(id, &refusal);
            assert_eq!(main.credit_said(), Some(text));
            main.credit.book.borrow().locks.len()
        };
        assert_eq!(refused("Codex could not redeem the reset credit."), 1);
        // It opens what it locked itself, and no other.
        assert_eq!(refused("This provider is disabled."), 1);
    }

    #[test]
    fn a_credit_that_may_be_used_stays_locked_after_pairing_again() {
        let mut old = Main::new(Server::Scripted(Vec::new()));
        let running = Rc::new(());
        old.credit.book.borrow_mut().locks.push(Lock {
            id: 1,
            running: Rc::downgrade(&running),
            ended: None,
            driver: "codex".to_owned(),
            email: "someone@example.com".to_owned(),
            workspace: String::new(),
            machine: "there".to_owned(),
            input: json!({"instanceId": "codex"}),
            login: "someone".to_owned(),
        });
        old.credit.running = Some(running);
        let mut new = Main::new(Server::Scripted(Vec::new()));
        new.take_over(old);
        let lost = Some("No answer came: the credit may have been used.");
        assert!(!new.credit.book.borrow().locks[0].running());
        assert_eq!(new.credit_said(), lost);
        // And once more, when nothing is on its way any more.
        let mut newer = Main::new(Server::Scripted(Vec::new()));
        newer.take_over(new);
        assert_eq!(newer.credit.book.borrow().locks.len(), 1);
        assert_eq!(newer.credit_said(), lost);
    }
}

//! Using a banked reset credit (`useResetCredit`): asked first, sent once, and after an answer
//! that did not come the limits are read again before another can be sent.

use std::cell::RefCell;
use std::rc::{Rc, Weak};

use serde_json::{Value, json};
use talia_native_client::time::{Millis, millis};
use talia_native_client::connection::State as Connection;
use talia_native_client::usage::pools::{self, Offer};
use talia_native_client::{Call, Refusal, tools, trackers, updates};

use crate::app::pages::Page;
use crate::app::usage::Metric;
use crate::app::{App, Main};

const CONSUME: &str = "provider.consumeResetCredit";

/// How long after sending a person's refresh can say that nothing was used: the server's
/// redemption takes at most 20 s, its confirmation some 10 s more.
const SETTLED: Millis = 60_000;

/// A credit on its way or one that may have been used: nothing more is redeemed for its login
/// until it is known.
pub(super) struct Lock {
    id: u64,
    /// Alive while the screen it was sent from waits for the answer.
    running: Weak<()>,
    /// The environment it was sent to.
    machine: String,
    driver: String,
    /// The login's address; empty where the server says none.
    email: String,
    input: Value,
    login: String,
    /// Whose the machine it was sent to said it was, and the credits it said were left.
    own: Option<(String, u64)>,
    /// When the limits it was sent over were read.
    read: Millis,
    sent: Millis,
}

impl Lock {
    fn running(&self) -> bool {
        self.running.strong_count() > 0
    }

    /// Whether the offer may spend the same credit. A login is its driver and address, whatever
    /// workspace each machine knows it by.
    fn holds(&self, offer: &Offer) -> bool {
        let here = self.machine == offer.machine;
        (!self.email.is_empty() && self.driver == offer.driver && self.email == email_of(offer))
            || (here && (self.login == offer.login || self.input == offer.input))
    }
}

fn email_of(offer: &Offer) -> &str {
    offer.login.split_once('\n').map_or("", |(_, email)| email)
}

/// The locks of all machines. The app keeps them, so that a machine that is removed or paired
/// again loses none; every screen has the same list.
#[derive(Default)]
pub(crate) struct Ledger {
    next: u64,
    locks: Vec<Lock>,
    /// Logins whose limits are to be read again on every machine: driver and address.
    applied: Vec<(String, String)>,
}

pub(crate) type Book = Rc<RefCell<Ledger>>;

/// What a person's refresh may open.
pub(super) struct Due {
    lock: u64,
    input: Value,
    /// The reading has to be newer than this.
    before: Millis,
    /// Read on the machine it was sent to.
    own: bool,
}

#[derive(Default)]
pub struct State {
    asked: Option<Offer>,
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
        let Some(main) = self.main() else {
            return Vec::new();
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
                })
            })
            .collect();
        pools::offers(&places, &hidden, now)
    }

    /// The screen of the machine a credit is sent to.
    #[must_use]
    pub fn credit_screen(&self, machine: &str) -> Option<&Main> {
        let mut machines = self.usage_machines().into_iter();
        machines.find(|one| one.id == machine)?.main
    }

    /// Gives every screen the app's list of locks, and tells it which machine it is.
    pub(super) fn credit_bind(&mut self) {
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
        let held = (book.locks.iter()).any(|one| !one.running() && one.holds(offer));
        held.then_some(
            "A credit may have been used. Refresh reads the limits again; a minute after \
             sending, that opens it.",
        )
    }

    /// A credit may have been used, and reading the limits again is how to know.
    #[must_use]
    pub fn credit_unsure(&self) -> bool {
        (self.credit_book.borrow().locks.iter()).any(|one| !one.running())
            && !self.main().is_some_and(|main| main.usage.limits_refreshing())
    }

    /// Whether a refresh of the person's has to reach this screen, chosen or not: it was sent
    /// the credit, or the machine that was is removed and this one has the login.
    pub(super) fn credit_waits_for(&self, machine: &str, screen: &Main) -> bool {
        let known = self.usage_machines();
        let config = screen.server_config().value();
        (self.credit_book.borrow().locks.iter()).any(|one| {
            one.machine == machine
                || (!known.iter().any(|other| other.id == one.machine)
                    && !signed_in(config, &one.driver, &one.email).is_empty())
        })
    }

    #[must_use]
    pub fn credit_managed(&self, offer: &Offer) -> Option<String> {
        self.credit_screen(&offer.machine)?.credit_managed(offer)
    }

    pub fn ask_credit(&mut self, offer: Offer) {
        if self.credit_off(&offer).is_some()
            || self.credit_held(&offer).is_some()
            || self.credit_managed(&offer).is_some()
        {
            return;
        }
        if let Some(main) = self.main_mut() {
            main.credit.said = None;
            main.credit.asked = Some(offer);
        }
        for (_, main) in self.machines.parked_mut() {
            main.credit.said = None;
        }
    }

    /// Uses the credit that was asked about, if it is still offered as it was.
    pub fn use_credit(&mut self, now: Millis) {
        let Some(main) = self.main_mut() else {
            return;
        };
        let Some(asked) = main.credit.asked.take() else {
            return;
        };
        let left = main.settings_page().is_some()
            || main.page() != Some(Page::Usage)
            || main.usage.metric != Metric::Limits;
        if left
            || self.credit_off(&asked).is_some()
            || self.credit_held(&asked).is_some()
            || self.credit_managed(&asked).is_some()
        {
            return;
        }
        if !self.credit_offers().contains(&asked) {
            if let Some(main) = self.main_mut() {
                main.credit.said = Some("The limits have changed. Nothing was sent.".to_owned());
            }
            return;
        }
        self.credit_bind();
        if let Some(screen) = self.usage_screen(&asked.machine) {
            screen.send_credit(asked, now);
        }
    }
}

impl Main {
    #[must_use]
    pub fn credit_asked(&self) -> Option<&Offer> {
        self.credit.asked.as_ref()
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

    fn send_credit(&mut self, asked: Offer, now: Millis) {
        let running = Rc::new(());
        let config = self.server_config().value();
        let id = {
            let mut book = self.credit.book.borrow_mut();
            book.next += 1;
            let id = book.next;
            book.locks.push(Lock {
                id,
                running: Rc::downgrade(&running),
                machine: asked.machine.clone(),
                driver: asked.driver.clone(),
                email: email_of(&asked).to_owned(),
                read: pools::checked_at(config, &asked.input).unwrap_or(Millis::MIN),
                own: pools::own_credits(config, &asked.input),
                input: asked.input.clone(),
                login: asked.login.clone(),
                sent: now,
            });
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
                        let applied = result["outcome"] == "reset";
                        main.drop_lock(id, applied);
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

    fn drop_lock(&mut self, id: u64, applied: bool) {
        let mut book = self.credit.book.borrow_mut();
        if applied
            && let Some(lock) = book.locks.iter().find(|one| one.id == id)
            && !lock.email.is_empty()
        {
            let login = (lock.driver.clone(), lock.email.clone());
            book.applied.push(login);
        }
        book.locks.retain(|one| one.id != id);
    }

    fn credit_failed(&mut self, id: u64, refusal: &Refusal) {
        if refusal.never_sent() {
            self.drop_lock(id, false);
            self.credit.said = Some("Not sent: there is no connection.".to_owned());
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
        self.open_credit_locks();
        self.read_credits_again();
    }

    fn read_credits_again(&mut self) {
        let payload = json!({"limitsOnly": true, "fresh": true});
        self.call(Call::read(pools::REFRESH, payload), |_, _| {});
    }

    /// Opens what a reading with fewer credits than at sending accounts for.
    pub(super) fn open_credit_locks(&mut self) {
        let machine = &self.credit.machine;
        let config = self.server_config().value();
        self.credit.book.borrow_mut().locks.retain(|one| {
            if one.running() || one.machine != *machine {
                return true;
            }
            let now = pools::own_credits(config, &one.input);
            !matches!((&one.own, now), (Some((whose, before)), Some((email, left)))
                if email == *whose && left < *before)
        });
    }

    /// The locks that a person's refresh, begun `now`, may open here. `known` are the machines
    /// the app has: the lock of one that was removed opens on another that has the login.
    pub(super) fn credit_refresh_begins(&self, now: Millis, known: &[String]) -> Vec<Due> {
        let config = self.server_config().value();
        let mut due = Vec::new();
        for one in &self.credit.book.borrow().locks {
            if one.running() || now - one.sent < SETTLED {
                continue;
            }
            if one.machine == self.credit.machine {
                // A source's accounts reach the configuration after the answer, so theirs is the
                // time at sending: their credit is sent by its id, and no second one goes with it.
                let shown = pools::checked_at(config, &one.input)
                    .filter(|_| !one.input["sourceId"].is_string());
                due.push(Due {
                    lock: one.id,
                    input: one.input.clone(),
                    before: shown.map_or(one.read, |at| at.max(one.read)),
                    own: true,
                });
            } else if !known.contains(&one.machine) {
                for instance in signed_in(config, &one.driver, &one.email) {
                    let input = json!({"instanceId": instance});
                    let before = pools::checked_at(config, &input).unwrap_or(Millis::MIN);
                    due.push(Due {
                        lock: one.id,
                        input,
                        before,
                        own: false,
                    });
                }
            }
        }
        due
    }

    /// The person's refresh answered: opens what it has read since.
    pub(super) fn credit_refreshed(&mut self, due: &[Due], answer: &Value) {
        let config = self.server_config().value();
        self.credit.book.borrow_mut().locks.retain(|one| {
            !due.iter().filter(|due| due.lock == one.id).any(|due| {
                let source = due.own && due.input["sourceId"].is_string();
                let (read, email) = if source {
                    let own = pools::own_credits(config, &due.input);
                    (pools::checked_at(config, &due.input), own.map(|own| own.0))
                } else {
                    (read_by(answer, &due.input), email_in(answer, &due.input))
                };
                // Of the same login still: another one's reading says nothing about this.
                let same = one.email.is_empty() || email.is_some_and(|email| email == one.email);
                same && read.is_some_and(|read| read > due.before)
            })
        });
    }

    /// A question is not left waiting on a page or a tab that was left, or on a connection
    /// that was lost.
    pub(super) fn forget_credit_question(&mut self) {
        self.credit.asked = None;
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

/// The instances that are signed in to this address with this driver.
fn signed_in(config: &Value, driver: &str, email: &str) -> Vec<String> {
    let providers = config["providers"].as_array().into_iter().flatten();
    let found = providers.filter(|one| {
        let address = one["auth"]["email"].as_str().unwrap_or_default();
        !email.is_empty() && one["driver"] == driver && address.trim().to_lowercase() == email
    });
    found
        .filter_map(|one| one["instanceId"].as_str().map(str::to_owned))
        .collect()
}

/// The address an answer says the instance is signed in to.
fn email_in(answer: &Value, input: &Value) -> Option<String> {
    let mut providers = answer["providers"].as_array()?.iter();
    let provider = providers.find(|one| one["instanceId"] == input["instanceId"])?;
    let email = provider["auth"]["email"].as_str()?;
    Some(email.trim().to_lowercase())
}

impl State {
    /// The server was paired again: the list goes over to its new screen, and what was on its
    /// way cannot be answered any more.
    pub(crate) fn take_over(&mut self, old: Self) {
        self.book = old.book;
        self.machine = old.machine;
        self.said = old.said;
        if old.running.is_some() {
            self.said = Some("No answer came: the credit may have been used.".to_owned());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Server;

    #[test]
    fn a_credit_that_may_be_used_stays_locked_after_pairing_again() {
        let mut old = Main::new(Server::Scripted(Vec::new()));
        let running = Rc::new(());
        old.credit.book.borrow_mut().locks.push(Lock {
            id: 1,
            running: Rc::downgrade(&running),
            machine: "there".to_owned(),
            driver: "codex".to_owned(),
            email: "someone@example.com".to_owned(),
            input: json!({"instanceId": "codex"}),
            login: "someone".to_owned(),
            own: None,
            read: 5,
            sent: 7,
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

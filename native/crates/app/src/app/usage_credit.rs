//! Using a banked reset credit (`useResetCredit`): asked first, sent once, and after an answer
//! that did not come the limits are read again before another can be sent.

use serde_json::{Value, json};
use talia_native_client::time::{Millis, millis};
use talia_native_client::usage::pools::{self, Offer};
use talia_native_client::{Call, Refusal, tools, trackers, updates};

use crate::app::Main;
use crate::app::pages::Page;
use crate::app::usage::Metric;

const CONSUME: &str = "provider.consumeResetCredit";

/// How long after sending a person's refresh can say that nothing was used: the server's
/// redemption takes at most 20 s, its confirmation some 10 s more.
const SETTLED: Millis = 60_000;

/// A credit that may have been used: nothing more is redeemed for its login until it is known.
#[derive(Clone)]
pub(super) struct Lock {
    input: Value,
    login: String,
    /// The credits the login had when it was sent.
    count: u64,
    /// When the limits it was sent over were read.
    read: Millis,
    sent: Millis,
}

/// What a person's refresh may open: the lock, and the time its reading has to be newer than.
pub(super) type Due = Vec<(Lock, Millis)>;

impl Lock {
    /// Whether it is about the same credits: of this login, or sent in the same words.
    fn holds(&self, login: &str, input: &Value) -> bool {
        self.login == login || self.input == *input
    }
}

#[derive(Default)]
pub struct State {
    asked: Option<Offer>,
    /// The newest sending; an older answer is nobody's.
    number: u64,
    running: bool,
    /// What is on its way.
    sent: Option<Lock>,
    locks: Vec<Lock>,
    said: Option<String>,
}

impl Main {
    #[must_use]
    pub fn credit_offers(&self) -> Vec<Offer> {
        let hidden: Vec<&str> = self.usage.hidden().iter().map(|one| one.driver()).collect();
        let now = self.usage.limits_now();
        pools::offers(self.server_config().value(), &hidden, now)
    }

    #[must_use]
    pub fn credit_asked(&self) -> Option<&Offer> {
        self.credit.asked.as_ref()
    }

    #[must_use]
    pub fn credit_said(&self) -> Option<&str> {
        self.credit.said.as_deref()
    }

    #[must_use]
    pub fn credit_running(&self) -> bool {
        self.credit.running
    }

    #[must_use]
    pub fn credit_unsure(&self) -> bool {
        !self.credit.locks.is_empty() && !self.usage.limits_refreshing()
    }

    /// Why this login's credits wait.
    #[must_use]
    pub fn credit_held(&self, offer: &Offer) -> Option<&'static str> {
        let mut locks = self.credit.locks.iter();
        let held = locks.any(|one| one.holds(&offer.login, &offer.input));
        held.then_some(
            "A credit may have been used. Refresh reads the limits again; a minute after \
             sending, that opens it.",
        )
    }

    /// Why no credit can be used now.
    #[must_use]
    pub fn credit_locked(&self) -> Option<String> {
        let why = match self.may_answer_providers() {
            None => "Checking…",
            Some(Err(())) => "Could not be checked.",
            Some(Ok(false)) => "This session may not manage the providers.",
            Some(Ok(true)) if self.credit.running => "Using…",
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

    pub fn ask_credit(&mut self, offer: Offer) {
        let held = self.credit_held(&offer).is_some();
        if !held && self.credit_locked().is_none() && self.credit_managed(&offer).is_none() {
            self.credit.said = None;
            self.credit.asked = Some(offer);
        }
    }

    pub fn keep_credit(&mut self) {
        self.credit.asked = None;
    }

    /// Uses the credit that was asked about, if it is still offered as it was.
    pub fn use_credit(&mut self, now: Millis) {
        let Some(asked) = self.credit.asked.take() else {
            return;
        };
        let left = self.settings_page().is_some()
            || self.page() != Some(Page::Usage)
            || self.usage.metric != Metric::Limits;
        if left
            || self.credit_locked().is_some()
            || self.credit_held(&asked).is_some()
            || self.credit_managed(&asked).is_some()
        {
            return;
        }
        if !self.credit_offers().contains(&asked) {
            self.credit.said = Some("The limits have changed. Nothing was sent.".to_owned());
            return;
        }
        self.credit.number += 1;
        self.credit.running = true;
        let config = self.server_config().value();
        self.credit.sent = Some(Lock {
            read: pools::checked_at(config, &asked.input).unwrap_or(Millis::MIN),
            count: pools::credits_left(config, &asked.login).unwrap_or(0),
            input: asked.input.clone(),
            login: asked.login,
            sent: now,
        });
        let number = self.credit.number;
        let call = Call::change(CONSUME, asked.input);
        self.call(call, move |main, answer| {
            if main.credit.number != number {
                return;
            }
            main.credit.running = false;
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
                        main.lock_credits();
                    }
                    main.credit.said = said.or_else(|| outcome.map(str::to_owned)).or_else(|| {
                        Some(
                            "No answer that can be read: the credit may have been used.".to_owned(),
                        )
                    });
                }
                Err(refusal) => main.credit_failed(&refusal),
            }
        });
    }

    fn credit_failed(&mut self, refusal: &Refusal) {
        if refusal.never_sent() {
            self.credit.said = Some("Not sent: there is no connection.".to_owned());
            return;
        }
        let unanswered = updates::lost(refusal) || refusal.tag.is_empty();
        self.credit.said = Some(if unanswered {
            "No answer came: the credit may have been used.".to_owned()
        } else {
            trackers::why(refusal, "")
        });
        self.lock_credits();
    }

    fn lock_credits(&mut self) {
        if let Some(lock) = self.credit.sent.clone() {
            self.credit
                .locks
                .retain(|one| !one.holds(&lock.login, &lock.input));
            self.credit.locks.push(lock);
        }
        self.open_credit_locks();
        // What it reads may show the credit as gone; reading alone opens nothing.
        let payload = json!({"limitsOnly": true, "fresh": true});
        self.call(Call::read(pools::REFRESH, payload), |_, _| {});
    }

    /// Opens what a reading with fewer credits than at sending accounts for.
    pub(super) fn open_credit_locks(&mut self) {
        let mut locks = std::mem::take(&mut self.credit.locks);
        let config = self.server_config().value();
        locks.retain(|one| {
            pools::credits_left(config, &one.login).is_none_or(|left| left >= one.count)
        });
        self.credit.locks = locks;
    }

    /// The locks that a person's refresh, begun `now`, may open.
    pub(super) fn credit_refresh_begins(&self, now: Millis) -> Due {
        let config = self.server_config().value();
        let due = self
            .credit
            .locks
            .iter()
            .filter(|one| now - one.sent >= SETTLED);
        due.map(|one| {
            // A source's accounts reach the configuration after the answer, so theirs is the
            // time at sending: their credit is sent by its id, and no second one goes with it.
            let shown = pools::checked_at(config, &one.input)
                .filter(|_| !one.input["sourceId"].is_string());
            (one.clone(), shown.map_or(one.read, |at| at.max(one.read)))
        })
        .collect()
    }

    /// The person's refresh answered: opens what it has read since.
    pub(super) fn credit_refreshed(&mut self, due: &Due, answer: &Value) {
        let mut locks = std::mem::take(&mut self.credit.locks);
        let config = self.server_config().value();
        locks.retain(|one| {
            let mut begun = due.iter();
            let Some((_, before)) = begun.find(|(due, _)| {
                due.login == one.login && due.input == one.input && due.sent == one.sent
            }) else {
                return true;
            };
            let read = if one.input["sourceId"].is_string() {
                pools::checked_at(config, &one.input)
            } else {
                read_by(answer, &one.input)
            };
            read.is_none_or(|read| read <= *before)
        });
        self.credit.locks = locks;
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

impl State {
    /// The server was paired again: the locks go over to its new screen, and what was on its
    /// way cannot be answered any more.
    pub(crate) fn take_over(&mut self, old: Self) {
        self.said = old.said;
        self.locks = old.locks;
        if old.running
            && let Some(lock) = old.sent
        {
            self.locks
                .retain(|one| !one.holds(&lock.login, &lock.input));
            self.locks.push(lock);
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
        old.credit.running = true;
        old.credit.sent = Some(Lock {
            input: json!({"instanceId": "claudeAgent"}),
            login: "someone".to_owned(),
            count: 1,
            read: 5,
            sent: 7,
        });
        let mut new = Main::new(Server::Scripted(Vec::new()));
        new.take_over(old);
        let lost = Some("No answer came: the credit may have been used.");
        assert_eq!(new.credit.locks.len(), 1);
        assert_eq!(new.credit_said(), lost);
        // And once more, when nothing is on its way any more.
        let mut newer = Main::new(Server::Scripted(Vec::new()));
        newer.take_over(new);
        assert_eq!(newer.credit.locks.len(), 1);
        assert_eq!(newer.credit_said(), lost);
    }
}

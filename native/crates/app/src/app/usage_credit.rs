//! Using a banked reset credit (`useResetCredit`): asked first, sent once, and after an answer
//! that did not come the limits are read again before another can be sent.

use serde_json::{Value, json};
use talia_native_client::time::Millis;
use talia_native_client::usage::pools::{self, Offer};
use talia_native_client::{Call, Refusal, tools, trackers, updates};

use crate::app::Main;
use crate::app::pages::Page;
use crate::app::usage::Metric;

const CONSUME: &str = "provider.consumeResetCredit";

#[derive(Default)]
pub struct State {
    asked: Option<Offer>,
    /// The newest sending or reading; an older answer is nobody's.
    number: u64,
    running: bool,
    /// What the limits are may miss a credit that was used: what was sent, and when the
    /// limits it was sent over were read.
    unsure: Option<(Value, Millis)>,
    /// What is on its way, in the same words.
    sent: Option<(Value, Millis)>,
    reading: bool,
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
        self.limits_miss_a_credit() && !self.credit.reading
    }

    /// Until the account's limits have been read again since the credit was sent.
    fn limits_miss_a_credit(&self) -> bool {
        self.credit.unsure.as_ref().is_some_and(|(input, before)| {
            let read = pools::checked_at(self.server_config().value(), input);
            read.is_none_or(|read| read <= *before)
        })
    }

    /// Why no credit can be used now.
    #[must_use]
    pub fn credit_locked(&self) -> Option<String> {
        let why = match self.may_answer_providers() {
            None => "Checking…",
            Some(Err(())) => "Could not be checked.",
            Some(Ok(false)) => "This session may not manage the providers.",
            Some(Ok(true)) if self.credit.running => "Using…",
            Some(Ok(true)) if self.limits_miss_a_credit() => {
                "The limits have to be read again first."
            }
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
        if self.credit_locked().is_none() && self.credit_managed(&offer).is_none() {
            self.credit.said = None;
            self.credit.asked = Some(offer);
        }
    }

    pub fn keep_credit(&mut self) {
        self.credit.asked = None;
    }

    /// Uses the credit that was asked about, if it is still offered as it was.
    pub fn use_credit(&mut self) {
        let Some(asked) = self.credit.asked.take() else {
            return;
        };
        let left = self.settings_page().is_some()
            || self.page() != Some(Page::Usage)
            || self.usage.metric != Metric::Limits;
        if left || self.credit_locked().is_some() || self.credit_managed(&asked).is_some() {
            return;
        }
        if !self.credit_offers().contains(&asked) {
            self.credit.said = Some("The limits have changed. Nothing was sent.".to_owned());
            return;
        }
        self.credit.number += 1;
        self.credit.running = true;
        let config = self.server_config().value();
        let before = pools::checked_at(config, &asked.input).unwrap_or(Millis::MIN);
        self.credit.sent = Some((asked.input.clone(), before));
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
        self.credit.unsure = self.credit.sent.clone();
        self.read_after_credit();
    }

    pub fn read_after_credit(&mut self) {
        self.credit.number += 1;
        self.credit.reading = true;
        let number = self.credit.number;
        let payload = json!({"limitsOnly": true, "fresh": true});
        self.call(Call::read(pools::REFRESH, payload), move |main, _| {
            if main.credit.number != number {
                return;
            }
            // The server answers `Ok` also where it could not read them: the limits
            // themselves say, when they arrive.
            main.credit.reading = false;
        });
    }

    /// A question is not left waiting on a page or a tab that was left, or on a connection
    /// that was lost.
    pub(super) fn forget_credit_question(&mut self) {
        self.credit.asked = None;
    }
}

impl State {
    /// The server was paired again: the lock goes over to its new screen, and what was on its
    /// way cannot be answered any more.
    pub(crate) fn take_over(&mut self, old: Self) {
        self.said = old.said;
        self.unsure = old.unsure;
        if old.running {
            self.unsure = old.sent;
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
        old.credit.sent = Some((serde_json::json!({"instanceId": "claudeAgent"}), 5));
        let mut new = Main::new(Server::Scripted(Vec::new()));
        new.take_over(old);
        let lost = Some("No answer came: the credit may have been used.");
        assert!(new.credit_unsure());
        assert!(new.credit_locked().is_some());
        assert_eq!(new.credit_said(), lost);
        // And once more, when nothing is on its way any more.
        let mut newer = Main::new(Server::Scripted(Vec::new()));
        newer.take_over(new);
        assert!(newer.credit_unsure());
        assert!(newer.credit_locked().is_some());
        assert_eq!(newer.credit_said(), lost);
    }
}

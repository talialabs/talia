//! Using a banked reset credit (`useResetCredit`): asked first, sent once, and after an answer
//! that did not come the limits are read again before another can be sent.

use serde_json::json;
use talia_native_client::usage::pools::{self, Offer};
use talia_native_client::{Call, Refusal, tools, trackers, updates};

use crate::app::Main;

const CONSUME: &str = "provider.consumeResetCredit";

#[derive(Default)]
pub struct State {
    asked: Option<Offer>,
    /// The newest sending or reading; an older answer is nobody's.
    number: u64,
    running: bool,
    /// What the limits are may miss a credit that was used.
    unsure: bool,
    reading: bool,
    said: Option<String>,
}

impl Main {
    #[must_use]
    pub fn credit_offers(&self) -> Vec<Offer> {
        let hidden: Vec<&str> = self.usage.hidden().iter().map(|one| one.driver()).collect();
        pools::offers(self.server_config().value(), &hidden)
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
        self.credit.unsure && !self.credit.reading
    }

    /// Why no credit can be used now.
    #[must_use]
    pub fn credit_locked(&self) -> Option<String> {
        tools::managed(self.server_config().value(), "providerInstances").or_else(|| {
            let why = if !self.may_manage_providers() {
                "This session may not manage the providers."
            } else if self.credit.running {
                "Using…"
            } else if self.credit.unsure {
                "The limits have to be read again first."
            } else {
                return None;
            };
            Some(why.to_owned())
        })
    }

    pub fn ask_credit(&mut self, offer: Offer) {
        if self.credit_locked().is_none() {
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
        if self.credit_locked().is_some() {
            return;
        }
        if !self.credit_offers().contains(&asked) {
            self.credit.said = Some("The limits have changed. Nothing was sent.".to_owned());
            return;
        }
        self.credit.number += 1;
        self.credit.running = true;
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
                    main.credit.said = Some(said.unwrap_or_else(|| {
                        match result["outcome"].as_str() {
                            Some("reset") => "Reset applied. Your windows have cleared.",
                            Some("nothingToReset") => "Nothing to reset right now.",
                            Some("noCredit") => "No reset credit left.",
                            Some("alreadyRedeemed") => "That credit was already redeemed.",
                            _ => "The server's answer could not be read.",
                        }
                        .to_owned()
                    }));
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
        self.credit.unsure = true;
        self.read_after_credit();
    }

    pub fn read_after_credit(&mut self) {
        self.credit.number += 1;
        self.credit.reading = true;
        let number = self.credit.number;
        let payload = json!({"limitsOnly": true, "fresh": true});
        self.call(Call::read(pools::REFRESH, payload), move |main, answer| {
            if main.credit.number != number {
                return;
            }
            main.credit.reading = false;
            if answer.is_ok() {
                main.credit.unsure = false;
            }
        });
    }

    /// A question asked before the connection was lost is not answered after it.
    pub(super) fn credit_reconnected(&mut self) {
        self.credit.asked = None;
    }
}

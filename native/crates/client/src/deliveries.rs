//! The requests a scheduled task's webhook took: the list of them and one of them
//! (`WebhookDeliveriesDialog`, `webhookDeliveryLabel`).
//!
//! What a request held is a stranger's and may hold secrets: `Debug` says none of it.

use std::fmt;

use serde_json::{Value, json};

use crate::time::{self, Millis};

pub const LIST: &str = "scheduledTasks.listWebhookDeliveries";
pub const GET: &str = "scheduledTasks.getWebhookDelivery";

/// The payload of [`LIST`]. An outcome newer than the app is taken too.
#[must_use]
pub fn list_of(task: &str) -> Value {
    json!({"id": task, "acceptAnyOutcome": true})
}

/// The payload of [`GET`].
#[must_use]
pub fn one_of(task: &str, delivery: &str) -> Value {
    json!({"id": task, "deliveryId": delivery, "acceptAnyOutcome": true})
}

/// How an outcome is coloured.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Good,
    Warning,
    Bad,
    Quiet,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Summary {
    pub id: String,
    pub received: Option<Millis>,
    pub method: String,
    pub outcome: String,
    pub signature_verified: bool,
    /// It opened a window that other requests join; the run waits for it to close.
    pub pending_window: bool,
    /// The placeholders of the prompt the request had nothing for.
    pub missing: Vec<String>,
    pub error: Option<String>,
}

impl fmt::Debug for Summary {
    fn fmt(&self, to: &mut fmt::Formatter<'_>) -> fmt::Result {
        to.debug_struct("Summary")
            .field("id", &self.id)
            .field("outcome", &self.outcome)
            .finish_non_exhaustive()
    }
}

impl Summary {
    fn read(value: &Value) -> Option<Self> {
        let text = |key: &str| value[key].as_str().map(str::to_owned);
        Some(Self {
            id: text("id")?,
            received: value["receivedAt"].as_str().and_then(time::millis),
            method: text("method")?,
            outcome: text("outcome")?,
            signature_verified: value["signatureVerified"] == true,
            pending_window: value["pendingWindow"] == true,
            missing: (value["missingFields"].as_array().into_iter().flatten())
                .filter_map(|field| field.as_str().map(str::to_owned))
                .collect(),
            error: text("error").filter(|error| !error.is_empty()),
        })
    }

    /// `webhookDeliveryLabel`.
    #[must_use]
    pub fn label(&self) -> String {
        let label = match self.outcome.as_str() {
            "accepted" if self.pending_window => "Opened window",
            "accepted" => "Ran",
            "dispatch_failed" => "Run failed",
            "duplicate" => "Duplicate",
            "coalesced" => "Coalesced",
            "filtered" => "Filtered",
            "rejected_signature" => "Bad signature",
            "disabled" => "Task paused",
            "rate_limited" => "Rate limited",
            "expired" => "Too old",
            newer => return newer.replace('_', " "),
        };
        label.to_owned()
    }

    /// `deliveryOutcomeVariant`.
    #[must_use]
    pub fn tone(&self) -> Tone {
        if self.pending_window {
            return Tone::Warning;
        }
        match self.outcome.as_str() {
            "accepted" => Tone::Good,
            "duplicate" | "coalesced" | "disabled" | "rate_limited" | "expired" => Tone::Warning,
            "dispatch_failed" | "rejected_signature" => Tone::Bad,
            _ => Tone::Quiet,
        }
    }
}

/// The deliveries of the answer of [`LIST`]; one that cannot be read is left out.
#[must_use]
pub fn read_list(answer: &Value) -> Vec<Summary> {
    (answer["deliveries"].as_array().into_iter().flatten())
        .filter_map(Summary::read)
        .collect()
}

#[derive(Clone, PartialEq, Eq)]
pub struct Delivery {
    pub summary: Summary,
    pub headers: Vec<(String, String)>,
    pub query: String,
    pub body: String,
    pub body_truncated: bool,
    /// The prompt the request made; none if no run was started.
    pub prompt: Option<String>,
}

impl fmt::Debug for Delivery {
    fn fmt(&self, to: &mut fmt::Formatter<'_>) -> fmt::Result {
        to.debug_struct("Delivery")
            .field("summary", &self.summary)
            .finish_non_exhaustive()
    }
}

/// The delivery of the answer of [`GET`].
#[must_use]
pub fn read_one(answer: &Value) -> Option<Delivery> {
    let value = &answer["delivery"];
    let text = |key: &str| value[key].as_str().unwrap_or_default().to_owned();
    Some(Delivery {
        summary: Summary::read(value)?,
        headers: (value["headers"].as_object().into_iter().flatten())
            .filter_map(|(name, value)| Some((name.clone(), value.as_str()?.to_owned())))
            .collect(),
        query: text("query"),
        body: text("body"),
        body_truncated: value["bodyTruncated"] == true,
        prompt: value["renderedPrompt"].as_str().map(str::to_owned),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outcomes_are_called_and_coloured_as_the_web_app_does() {
        let answers: Value =
            serde_json::from_str(include_str!("../tests/upstream/expected/webhook.json"))
                .expect("the answers");
        for case in answers["outcomes"].as_array().expect("outcomes") {
            let delivery = json!({"id": "d", "method": "POST", "outcome": case["outcome"],
                "pendingWindow": case["pendingWindow"]});
            let read = Summary::read(&delivery).expect("read");
            assert_eq!(read.label(), case["label"], "{case}");
            let tone = match read.tone() {
                Tone::Good => "success",
                Tone::Warning => "warning",
                Tone::Bad => "error",
                Tone::Quiet => "outline",
            };
            assert_eq!(tone, case["tone"], "{case}");
        }
    }
}

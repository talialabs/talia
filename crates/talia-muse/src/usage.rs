//! What is left of the account's allowance (`usageLimits.ts`). Only a running
//! Muse tells it (`usage/changed`); no check can ask for it.

use std::sync::{Arc, Mutex, PoisonError};

use serde_json::{Value, json};
use talia_prims::datetime::DateTimeUtc;

/// The latest report of an instance, as Muse sent it.
#[derive(Clone, Default)]
pub(crate) struct Latest(Arc<Mutex<Option<Value>>>);

fn iso(millis: &Value) -> Option<String> {
    #[allow(clippy::cast_possible_truncation)]
    DateTimeUtc::from_millis(millis.as_f64()? as i64).map(DateTimeUtc::format_iso)
}

fn percent(value: &Value) -> Value {
    let value = value.as_f64().unwrap_or_default().clamp(0.0, 100.0);
    json!(value)
}

/// `museUsageToLimits`: the windows, with the tier as the plan.
#[must_use]
pub fn limits(usage: &Value) -> Value {
    let window = &usage["window"];
    let weekly = &usage["weekly"];
    let mut report = json!({
        "checkedAt": iso(&usage["observedAtMs"]),
        "windows": [
            {
                "id": "session",
                "kind": "session",
                "label": "Session",
                "usedPercent": percent(&window["usedPercent"]),
                "resetsAt": iso(&window["resetsAtMs"]),
                "windowDurationMins": window["windowDurationMins"],
            },
            {
                "id": "weekly",
                "kind": "weekly",
                "label": "Weekly",
                "usedPercent": percent(&weekly["usedPercent"]),
                "resetsAt": iso(&weekly["resetsAtMs"]),
                "windowDurationMins": 7 * 24 * 60,
            },
        ],
    });
    let tier = talia_prims::js::trim(usage["tier"].as_str().unwrap_or_default());
    if !tier.is_empty() {
        report["authLabel"] = tier.into();
    }
    report
}

impl Latest {
    fn get(&self) -> std::sync::MutexGuard<'_, Option<Value>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Keeps a report unless a later one is held. Whether it was kept.
    pub fn keep(&self, usage: &Value) -> bool {
        let mut held = self.get();
        let older = held
            .as_ref()
            .is_some_and(|held| usage["observedAtMs"].as_f64() < held["observedAtMs"].as_f64());
        if !older {
            *held = Some(usage.clone());
        }
        !older
    }

    /// Adds the latest report to the instance's entry of the provider list
    /// (`withLatestUsage`).
    pub fn lay_over(&self, shown: &mut Value) {
        let Some(usage) = self.get().clone() else {
            return;
        };
        let report = limits(&usage);
        if let Some(label) = report.get("authLabel")
            && shown["auth"].is_object()
        {
            shown["auth"]["label"] = label.clone();
        }
        shown["usageLimits"] = json!({
            "checkedAt": report["checkedAt"],
            "windows": report["windows"],
        });
    }
}

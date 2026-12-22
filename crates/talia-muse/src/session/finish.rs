//! How a turn and a host end (`finish`, `failHost`,
//! `settleObservedChildren`).

use std::sync::Arc;

use serde_json::{Value, json};
use talia_contracts::{
    OrchestrationV2ProviderFailureClass as FailureClass,
    OrchestrationV2TurnItemStatus as ItemStatus,
};
use talia_provider::failure::{FailureInput, provider_failure};
use talia_provider::{AdapterError, AdapterEvent, Disposition, TerminalStatus, TurnFailure};

use super::{Shared, State, Turn};

/// How a turn ended.
pub(super) struct End<'a> {
    /// `completed`, `cancelled`, `interrupted` or `failed`.
    pub status: &'static str,
    pub detail: Option<&'a str>,
    /// The host takes no more turns.
    pub broken: bool,
    /// When the refusal says the quota is back.
    pub quota_resets_at_ms: Option<f64>,
}

impl<'a> End<'a> {
    pub(super) fn new(status: &'static str, detail: Option<&'a str>) -> Self {
        Self {
            status,
            detail,
            broken: false,
            quota_resets_at_ms: None,
        }
    }
}

/// `isMuseUsageLimitFailure`: a proxy may leave the quota out of a 429.
#[must_use]
pub fn is_usage_limit(message: Option<&str>) -> bool {
    let Some(message) = message else {
        return false;
    };
    static STATUS: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"(?-u:\b)429(?-u:\b)").expect("the pattern is a constant")
    });
    static WORDS: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"(?i)quota|usage limit").expect("the pattern is a constant")
    });
    STATUS.is_match(message) && WORDS.is_match(message)
}

/// The latest instant a JavaScript `Date` holds.
const LATEST_MS: f64 = 8.64e15;

fn iso(millis: f64) -> Option<String> {
    #[allow(clippy::cast_possible_truncation)]
    talia_prims::datetime::DateTimeUtc::from_millis(millis as i64)
        .map(talia_prims::datetime::DateTimeUtc::format_iso)
}

/// `museUsageLimitResetAt`: only once every used-up window has reset.
#[must_use]
pub fn reset_at(
    usage: Option<&Value>,
    now_ms: f64,
    quota_ms: Option<f64>,
    message: Option<&str>,
) -> Option<String> {
    static NAMED: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(
            r"(?i)(?-u:\b)resets at ([0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}(?:\.[0-9]+)?(?:Z|[+-][0-9]{2}:[0-9]{2}))",
        )
        .expect("the pattern is a constant")
    });
    let named = message
        .and_then(|message| NAMED.captures(message))
        .and_then(|found| talia_prims::datetime::DateTimeUtc::parse(&found[1]))
        .map(|at| {
            #[allow(clippy::cast_precision_loss)]
            let millis = at.millis() as f64;
            millis
        });
    let used_up = ["window", "weekly"].map(|name| {
        let window = &usage?[name];
        (window["usedPercent"].as_f64()? >= 100.0).then(|| window["resetsAtMs"].as_f64())?
    });
    used_up
        .into_iter()
        .chain([quota_ms, named])
        .flatten()
        .filter(|it| it.is_finite() && *it > now_ms && *it <= LATEST_MS)
        .reduce(f64::max)
        .and_then(iso)
}

impl State {
    /// `finish`. Does nothing for a turn that is not the running one any more.
    pub(super) fn finish(&mut self, turn: &mut Turn, end: &End<'_>) {
        if self.active.as_deref() != Some(&turn.native)
            || !self.finished.insert(turn.native.clone())
        {
            return;
        }
        let completed = self.now();
        let status = end.status;
        let items: Vec<_> = turn.items.values().cloned().collect();
        for item in items {
            let running = State::status_of(&item) == "running";
            // A subagent without a session never launched, so nothing will
            // ever finish it once its turn has.
            let launched = item.kind == "workflow"
                || (item.kind == "subagent"
                    && item
                        .child_session_id
                        .as_deref()
                        .is_some_and(|it| !it.is_empty()));
            if launched && running && status == "completed" && !end.broken {
                continue;
            }
            if turn.dirty.contains(&item.item_id) || running {
                let terminal = running.then(|| {
                    if item.kind == "subagent" && status == "completed" {
                        "failed"
                    } else {
                        status
                    }
                });
                self.publish_item(turn, &item, terminal);
            }
        }
        turn.dirty.clear();
        // A failed turn has its own row; the retry rows only say it stopped.
        self.settle_retries(
            turn,
            if status == "completed" {
                ItemStatus::Completed
            } else {
                ItemStatus::Interrupted
            },
        );
        self.cancel_requests(true);
        turn.record.insert("status".to_owned(), status.into());
        turn.record
            .insert("completedAt".to_owned(), json!(completed));
        self.last_turn = Some(turn.record.clone());
        self.turn_updated(Some(&turn.thread), &turn.record);
        let mut patch = json!({ "status": if end.broken { "error" } else { "idle" } });
        if !turn.compact && status == "completed" {
            patch["nativeConversationHeadRef"] = self.native_ref(&turn.native);
        }
        self.thread_changed(patch);
        self.session_status(if end.broken { "error" } else { "ready" }, end.detail);
        self.active = None;
        let terminal = match status {
            "failed" => {
                let limited =
                    !end.broken && (end.quota_resets_at_ms.is_some() || is_usage_limit(end.detail));
                let class = if end.broken {
                    FailureClass::TransportError
                } else if limited {
                    FailureClass::UsageLimit
                } else {
                    FailureClass::ProviderError
                };
                #[allow(clippy::cast_precision_loss)]
                let reset = limited
                    .then(|| {
                        reset_at(
                            self.usage.as_ref(),
                            completed.epoch_millis() as f64,
                            end.quota_resets_at_ms,
                            end.detail,
                        )
                    })
                    .flatten();
                let failure = provider_failure(FailureInput {
                    class: Some(class),
                    message: Some(end.detail.unwrap_or("Muse turn failed.")),
                    reset_at: reset.as_deref(),
                    ..FailureInput::default()
                });
                let native = format!("failure:{}", turn.native);
                let base = self.base(turn, &native, completed);
                let ordinal = base.ordinal;
                let mut row = base.fields;
                for (name, value) in [
                    ("type", "error".into()),
                    ("status", "failed".into()),
                    (
                        "title",
                        limited
                            .then_some("Usage limit reached")
                            .map_or(Value::Null, Value::from),
                    ),
                    ("completedAt", json!(completed)),
                    ("failure", json!(failure)),
                ] {
                    row.insert(name.to_owned(), value);
                }
                self.item(Value::Object(row));
                TerminalStatus::Failed(Box::new(TurnFailure {
                    failure,
                    item_ordinal: i64::try_from(ordinal).unwrap_or(i64::MAX),
                    item_id: None,
                    rate_limited: None,
                    model_cooldown: None,
                    retry: None,
                    retry_started_at: None,
                    child_turns_continue: false,
                }))
            }
            "interrupted" => TerminalStatus::Interrupted { reason: None },
            "cancelled" => TerminalStatus::Cancelled { reason: None },
            _ => TerminalStatus::Completed { reason: None },
        };
        self.emit(AdapterEvent::TurnTerminal {
            provider_thread: turn.provider_thread.clone(),
            turn: turn.id.clone(),
            run_ordinal: turn.run_ordinal,
            status: terminal,
            disposition: if end.broken {
                Disposition::Broken
            } else {
                Disposition::Reusable
            },
            prompt_dropped: false,
            retained_requests: None,
        });
        turn.done.send_replace(true);
    }

    /// [`Self::finish`] of a turn that is still held by the state.
    pub(super) fn finish_native(&mut self, native: &str, end: &End<'_>) {
        if let Some(mut turn) = self.take_turn(native) {
            self.finish(&mut turn, end);
            self.put_turn(turn);
        }
    }

    pub(super) fn settle_observed(&mut self, status: &'static str) {
        let observed: Vec<(String, String)> = self
            .observed
            .iter()
            .map(|(item, owner)| (item.clone(), owner.clone()))
            .collect();
        for (item, owner) in observed {
            let Some(mut turn) = self.take_turn(&owner) else {
                continue;
            };
            if let Some(item) = turn.items.get(&item).cloned() {
                self.publish_item(&mut turn, &item, Some(status));
            }
            self.put_turn(turn);
        }
        self.observed.clear();
        let active = self.active.clone();
        self.turns
            .retain(|native, _| active.as_ref() == Some(native));
        let listed = self.thread.as_ref().is_some_and(|thread| {
            json!(thread)["pendingBackgroundTasks"]
                .as_array()
                .is_some_and(|tasks| !tasks.is_empty())
        });
        if listed {
            self.sync_background(None);
        }
        self.cancel_requests(false);
    }

    /// Ends the stream of events with the error that ended the session.
    pub(super) fn fail_events(&mut self, detail: &str) {
        if let Some(out) = self.out.take() {
            let _ = out.send(Err(AdapterError::Protocol {
                driver: self.driver.clone(),
                detail: detail.to_owned(),
                reason: None,
                payload: None,
                cause: None,
            }));
        }
    }
}

impl Shared {
    /// `failHost`: the running turn fails, and a new `muse serve` is only
    /// started for a session that was idle.
    pub(super) fn fail_host(self: &Arc<Self>, state: &mut State, detail: &str) {
        if state.closed || state.broken {
            return;
        }
        state.epoch += 1;
        let failed = self.connection();
        let turn = state.active.clone();
        state.broken = true;
        state.relaunchable = turn.is_none();
        *state.held_wake() = None;
        match &turn {
            Some(turn) => state.finish_native(
                turn,
                &End {
                    broken: true,
                    ..End::new("failed", Some(detail))
                },
            ),
            None => {
                state.thread_changed(json!({ "status": "error" }));
                state.session_status("error", Some(detail));
            }
        }
        state.settle_observed("failed");
        if turn.is_some() {
            state.fail_events(detail);
        }
        tokio::spawn(async move { failed.close().await });
    }
}

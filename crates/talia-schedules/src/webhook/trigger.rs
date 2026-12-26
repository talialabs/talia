//! A request on a task's URL, from the check of its token to the run it starts
//! (`ScheduledTaskService.triggerWebhook`).
//!
//! SECURITY: nothing is read, written or counted for a request whose token is
//! not the task's, and it is told what an unknown hook is told.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use talia_contracts_rpc::{ScheduledTask, ScheduledTaskSchedule};
use talia_kernel::HookRequest;
use talia_prims::{DateTimeUtc, js, meter};
use talia_store::rusqlite::Connection;
use talia_store::{FromRow, Query as _};

use super::dedupe::{self, Window};
use super::limits::{MAX_QUEUED, Slot};
use super::log::{self, Entry, PROMPT_TOO_LONG, Received};
use super::template::{self, Request};
use super::{filter, verify};
use crate::error::{Failure, TaskError};
use crate::rows;
use crate::run::{Delivery, Trigger};
use crate::service::Schedules;

/// A provider takes no longer a prompt.
pub(crate) const PROMPT_LIMIT: usize = 120_000;

pub(crate) enum Outcome {
    Accepted {
        delivery_id: String,
        outcome: &'static str,
    },
    NotFound,
    RejectedSignature,
    Disabled,
    RateLimited(&'static str),
    /// It waited at the account service for longer than the task allows.
    Expired,
}

/// Why an admission was rolled back.
enum Stop {
    /// The minute is full; `tell` for its first refusal.
    Rate {
        tell: bool,
    },
    Full,
    /// The same delivery came to something meanwhile.
    Known,
    Failed(Failure),
}

impl From<talia_store::Error> for Stop {
    fn from(error: talia_store::Error) -> Self {
        Self::Failed(error.into())
    }
}

impl From<TaskError> for Stop {
    fn from(error: TaskError) -> Self {
        Self::Failed(error.into())
    }
}

impl From<Failure> for Stop {
    fn from(error: Failure) -> Self {
        Self::Failed(error)
    }
}

/// One request being taken in, and what every log row of it shares.
struct Arrival {
    received: Received,
    task_id: String,
    delivery_id: String,
    stamp: String,
}

#[derive(Default)]
struct Row<'a> {
    outcome: &'a str,
    verified: bool,
    missing: &'a [String],
    prompt: Option<&'a str>,
    error: Option<&'a str>,
}

impl Arrival {
    fn record(&self, conn: &Connection, row: &Row<'_>) -> Result<(), Failure> {
        log::record(
            conn,
            &self.received,
            &Entry {
                id: &self.delivery_id,
                task_id: &self.task_id,
                received_at: &self.stamp,
                outcome: row.outcome,
                verified: row.verified,
                missing: row.missing,
                prompt: row.prompt,
                error: row.error,
            },
        )
    }

    fn accepted(&self, outcome: &'static str) -> Outcome {
        Outcome::Accepted {
            delivery_id: self.delivery_id.clone(),
            outcome,
        }
    }
}

struct Count(i64);

impl FromRow for Count {
    fn from_row(row: &talia_store::rusqlite::Row<'_>) -> talia_store::rusqlite::Result<Self> {
        row.get(0).map(Self)
    }
}

impl Schedules {
    /// The task whose hook this token opens. A wrong token reads as an unknown
    /// hook, so the URL does not say which hooks exist.
    pub(crate) async fn opened(
        &self,
        hook_id: &str,
        token: &str,
    ) -> Result<Option<rows::TaskRow>, TaskError> {
        let id = hook_id.to_owned();
        let row = self
            .ports()
            .store
            .get()
            .read(move |conn| Ok::<_, Failure>(rows::get(conn, &id)?))
            .await
            .map_err(|error| error.told(Some(hook_id), "Could not load schedule task."))?;
        Ok(row.filter(|row| {
            let held = row.webhook_credentials().0;
            held.is_some_and(|held| verify::matches(token, held))
        }))
    }

    pub(crate) async fn trigger(&self, hook: HookRequest) -> Result<Outcome, TaskError> {
        let HookRequest {
            hook_id,
            token,
            method,
            query,
            headers,
            body,
            relayed,
        } = hook;
        let Some(row) = self.opened(&hook_id, &token).await? else {
            return Ok(Outcome::NotFound);
        };
        let task = row.task()?;
        let ScheduledTaskSchedule::Webhook(schedule) = &task.schedule else {
            return Ok(Outcome::NotFound);
        };
        let now = self.now();
        let millis = now.millis();
        let task_id = task.id.to_string();
        let path = format!(
            "/api/hooks/{}",
            js::encode_uri_component(&hook_id).map_err(|_| TaskError::not_found(&task_id))?
        );
        let request = Request {
            method,
            path,
            query,
            headers,
            body_text: String::new(),
        };
        let delivery_id = match &relayed {
            Some(relayed) => dedupe::relayed_id(&relayed.id),
            None => format!("delivery:{}", self.ports().env.get().uuids.v4()),
        };
        // Never later than now, which would keep it past the age limit.
        let held = relayed.is_some();
        let received_at = relayed
            .and_then(|relayed| DateTimeUtc::parse(&relayed.received_at))
            .map_or(now, |at| at.min(now));
        let waited = Duration::from_millis(millis.abs_diff(received_at.millis()));
        if held {
            meter::time(&meter::WEBHOOK_HELD_DELAY, &[], waited);
        }
        let arrival = Arc::new(Arrival {
            received: Received::new(request, &body),
            task_id: task_id.clone(),
            delivery_id,
            stamp: received_at.format_iso(),
        });
        if self.is_known(&arrival).await? {
            return Ok(arrival.accepted("duplicate"));
        }

        // Floods are turned away before any signature work or log row; a valid
        // request gives its place back.
        let checked = self.limits().check_slot(&task_id, millis);
        let ticket = match checked {
            Slot::Taken(ticket) => ticket,
            Slot::FirstFull => {
                self.log(&arrival, "rate_limited", false).await?;
                return Ok(Outcome::RateLimited("rate_limited"));
            }
            Slot::Full => return Ok(Outcome::RateLimited("rate_limited")),
        };
        if !task.enabled {
            self.refuse_for_good(&arrival, "disabled", false).await?;
            return Ok(Outcome::Disabled);
        }
        let signature = schedule.signature.as_ref();
        if let Some(signature) = signature {
            let (secret, header) = (
                row.webhook_credentials().1,
                arrival
                    .received
                    .request
                    .header(&signature.header.as_str().to_lowercase()),
            );
            if !secret.is_some_and(|secret| verify::signed(signature, secret, header, &body)) {
                self.refuse_for_good(&arrival, "rejected_signature", false)
                    .await?;
                return Ok(Outcome::RejectedSignature);
            }
        }
        let verified = signature.is_some();
        // One that came here itself is as old as now.
        let longest = schedule.max_delivery_age_minutes.flatten();
        if longest.is_some_and(|minutes| waited > Duration::from_mins(minutes)) {
            self.refuse_for_good(&arrival, "expired", verified).await?;
            return Ok(Outcome::Expired);
        }

        let filters = schedule.filters.as_ref().and_then(Option::as_deref);
        let failed = filter::failed(filters.unwrap_or_default(), &arrival.received.request);
        if let Some(why) = failed {
            if self.limits().filtered_log_slot(&task_id, millis) {
                let held = Arc::clone(&arrival);
                self.save(&task_id, move |tx| {
                    held.record(
                        tx,
                        &Row {
                            outcome: "filtered",
                            verified,
                            error: Some(&why),
                            ..Row::default()
                        },
                    )
                })
                .await?;
            }
            self.limits().give_back_check(&task_id, ticket);
            return Ok(arrival.accepted("filtered"));
        }

        let deduped = dedupe::configured(&task);
        if !deduped && self.limits().runs_full(&task_id, millis) {
            let slot = self.limits().run_slot(&task_id, millis);
            if matches!(slot, Slot::FirstFull) {
                self.log(&arrival, "rate_limited", false).await?;
            }
            return Ok(Outcome::RateLimited("rate_limited"));
        }
        if deduped && let Some(outcome) = self.hold(&task, &arrival, verified, ticket).await? {
            return Ok(outcome);
        }

        let mut bytes = [0_u8; 6];
        self.ports().random.fill(&mut bytes);
        let frame: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
        let rendered = template::render(
            task.prompt.as_str(),
            &arrival.received.request,
            &frame,
            false,
        );
        // Providers trim before they check, so space around the prompt is free.
        if js::utf16_len(js::trim(&rendered.prompt)) > PROMPT_LIMIT {
            let held = Arc::clone(&arrival);
            self.save(&task_id, move |tx| {
                held.record(
                    tx,
                    &Row {
                        outcome: "dispatch_failed",
                        verified,
                        missing: &rendered.missing,
                        prompt: Some(&rendered.prompt),
                        error: Some(PROMPT_TOO_LONG),
                    },
                )
            })
            .await?;
            return Ok(arrival.accepted("prompt_too_long"));
        }
        self.limits().give_back_check(&task_id, ticket);

        // The place in the task's queue, until the run is over.
        let place = (task_id.clone(), task.created_at.clone());
        let queued = Arc::new(AtomicBool::new(false));
        let admitted = {
            let (this, held, task, place, queued, prompt) = (
                self.clone(),
                Arc::clone(&arrival),
                task.clone(),
                place.clone(),
                Arc::clone(&queued),
                rendered.prompt.clone(),
            );
            let missing = rendered.missing.clone();
            self.ports()
                .store
                .get()
                .write(move |tx| {
                    if dedupe::is_known(tx, &held.delivery_id)? {
                        return Err(Stop::Known);
                    }
                    let request = &held.received.request;
                    let fresh =
                        dedupe::at_once(tx, &task, request, &held.delivery_id, millis, || {
                            this.make_room(tx, &place, millis)?;
                            this.limits().queue(place.clone());
                            queued.store(true, Ordering::Relaxed);
                            Ok::<_, Stop>(())
                        })?;
                    if fresh {
                        dedupe::remember(tx, &held.task_id, &held.delivery_id, now)?;
                        held.record(
                            tx,
                            &Row {
                                outcome: "accepted",
                                verified,
                                missing: &missing,
                                prompt: Some(&prompt),
                                error: None,
                            },
                        )?;
                    } else if this.limits().dedupe_log_slot(&held.task_id, millis) {
                        held.record(
                            tx,
                            &Row {
                                outcome: "duplicate",
                                verified,
                                ..Row::default()
                            },
                        )?;
                    }
                    Ok::<_, Stop>(fresh)
                })
                .await
        };
        let release = || {
            if queued.load(Ordering::Relaxed) {
                self.limits().unqueue(&place);
            }
        };
        match admitted {
            Ok(true) => {}
            Ok(false) => {
                release();
                return Ok(arrival.accepted("duplicate"));
            }
            Err(stop) => {
                release();
                return self.refused(&arrival, stop).await;
            }
        }

        let delivery = Delivery::new(arrival.delivery_id.clone(), rendered.prompt);
        let permit = self.limits().permit(&task_id);
        let this = self.clone();
        drop(self.spawn(async move {
            let _turn = permit.lock().await;
            this.run_delivery(task, delivery).await;
            this.limits().unqueue(&place);
        }));
        Ok(arrival.accepted("accepted"))
    }

    /// Takes a place for a delivery that will run: in the task's queue and in
    /// this minute.
    fn make_room(&self, conn: &Connection, place: &(String, String), now: i64) -> Result<(), Stop> {
        let held: Option<Count> = conn.first(
            "SELECT COUNT(*) FROM scheduled_task_webhook_pending
             WHERE task_id = ? AND state IN ('pending', 'dispatching', 'running')",
            [&place.0],
        )?;
        let held = held.map_or(0, |count| usize::try_from(count.0).unwrap_or(0));
        let mut limits = self.limits();
        if held + limits.queued(place) >= MAX_QUEUED {
            return Err(Stop::Full);
        }
        match limits.run_slot(&place.0, now) {
            Slot::Taken(_) => Ok(()),
            Slot::FirstFull => Err(Stop::Rate { tell: true }),
            Slot::Full => Err(Stop::Rate { tell: false }),
        }
    }

    async fn refused(&self, arrival: &Arc<Arrival>, stop: Stop) -> Result<Outcome, TaskError> {
        match stop {
            Stop::Rate { tell } => {
                if tell {
                    self.log(arrival, "rate_limited", false).await?;
                }
                Ok(Outcome::RateLimited("rate_limited"))
            }
            Stop::Full => Ok(Outcome::RateLimited("queue_full")),
            Stop::Known => Ok(arrival.accepted("duplicate")),
            Stop::Failed(error) => Err(error.told(
                Some(&arrival.task_id),
                "Could not persist webhook dedupe state.",
            )),
        }
    }

    /// A request of a task with a dedupe setting. `None` when it runs at once.
    async fn hold(
        &self,
        task: &ScheduledTask,
        arrival: &Arc<Arrival>,
        verified: bool,
        ticket: u64,
    ) -> Result<Option<Outcome>, TaskError> {
        let (this, held, task) = (self.clone(), Arc::clone(arrival), task.clone());
        let now = self.now();
        let millis = now.millis();
        let window = self
            .ports()
            .store
            .get()
            .write(move |tx| {
                if dedupe::is_known(tx, &held.delivery_id)? {
                    return Err(Stop::Known);
                }
                let place = (held.task_id.clone(), task.created_at.clone());
                let request = &held.received.request;
                let window = dedupe::hold(tx, &task, request, &held.delivery_id, millis, || {
                    this.make_room(tx, &place, millis)
                })?;
                let outcome = match &window {
                    Window::Run => return Ok(window),
                    Window::Opened => "accepted",
                    Window::Duplicate => "duplicate",
                    Window::Joined(owner) => {
                        log::replace_request(tx, owner, &held.received)?;
                        "coalesced"
                    }
                };
                if !matches!(window, Window::Duplicate) {
                    dedupe::remember(tx, &held.task_id, &held.delivery_id, now)?;
                }
                let told = matches!(window, Window::Opened)
                    || this.limits().dedupe_log_slot(&held.task_id, millis);
                if told {
                    held.record(
                        tx,
                        &Row {
                            outcome,
                            verified,
                            ..Row::default()
                        },
                    )?;
                }
                Ok::<_, Stop>(window)
            })
            .await;
        let outcome = match window {
            Ok(Window::Run) => return Ok(None),
            Ok(Window::Opened) => "accepted",
            Ok(Window::Duplicate) => "duplicate",
            // A request that joins keeps its place, which bounds the writes.
            Ok(Window::Joined(_)) => return Ok(Some(arrival.accepted("coalesced"))),
            Err(stop) => {
                if !matches!(stop, Stop::Failed(_)) {
                    self.limits().give_back_check(&arrival.task_id, ticket);
                }
                return self.refused(arrival, stop).await.map(Some);
            }
        };
        self.limits().give_back_check(&arrival.task_id, ticket);
        Ok(Some(arrival.accepted(outcome)))
    }

    /// Whether the account service sent this delivery before, and it came to
    /// something then. One that was put off, or that nothing came of, did not.
    async fn is_known(&self, arrival: &Arc<Arrival>) -> Result<bool, TaskError> {
        let held = Arc::clone(arrival);
        self.ports()
            .store
            .get()
            .read(move |conn| Ok::<_, Failure>(dedupe::is_known(conn, &held.delivery_id)?))
            .await
            .map_err(|error| {
                error.told(Some(&arrival.task_id), "Could not record webhook delivery.")
            })
    }

    /// Logs a refusal that another try would not change.
    async fn refuse_for_good(
        &self,
        arrival: &Arc<Arrival>,
        outcome: &'static str,
        verified: bool,
    ) -> Result<(), TaskError> {
        let (held, now) = (Arc::clone(arrival), self.now());
        self.save(&arrival.task_id, move |tx| {
            dedupe::remember(tx, &held.task_id, &held.delivery_id, now)?;
            held.record(
                tx,
                &Row {
                    outcome,
                    verified,
                    ..Row::default()
                },
            )
        })
        .await
    }

    async fn log(
        &self,
        arrival: &Arc<Arrival>,
        outcome: &'static str,
        verified: bool,
    ) -> Result<(), TaskError> {
        let held = Arc::clone(arrival);
        self.save(&arrival.task_id, move |tx| {
            held.record(
                tx,
                &Row {
                    outcome,
                    verified,
                    ..Row::default()
                },
            )
        })
        .await
    }

    async fn save(
        &self,
        task_id: &str,
        work: impl FnOnce(&Connection) -> Result<(), Failure> + Send + 'static,
    ) -> Result<(), TaskError> {
        self.ports()
            .store
            .get()
            .write(move |tx| work(tx))
            .await
            .map_err(|error| error.told(Some(task_id), "Could not record webhook delivery."))
    }

    /// Runs a delivery and records how that went. `false` when its run started
    /// and could not be recorded, so a held delivery is kept for another try at
    /// the record.
    pub(crate) async fn run_delivery(&self, task: ScheduledTask, delivery: Delivery) -> bool {
        let ran = self
            .run_task(task.clone(), Trigger::Webhook, None, Some(&delivery))
            .await;
        // A run that was skipped or failed to start has been counted, or was
        // none; only one that broke off before its record is counted here.
        let mut uncounted = false;
        let (failure, started, outcome) = match ran {
            Ok(ran) => match ran.skipped {
                Some(why) => (Some(why), false, "skipped"),
                None if ran.dispatch_failed => {
                    let why = "The run failed to start.".to_owned();
                    (Some(why), false, "failed")
                }
                None => (None, true, "started"),
            },
            Err(error) => {
                uncounted = true;
                tracing::warn!(task_id = %task.id.as_str(), %error, "a webhook dispatch failed");
                let started = delivery.dispatched.load(Ordering::Relaxed);
                let why = if started {
                    "The run started, but completion could not be recorded."
                } else {
                    "The run failed to start."
                };
                let outcome = if started { "started" } else { "failed" };
                (Some(why.to_owned()), started, outcome)
            }
        };
        meter::count(&meter::WEBHOOK_RUNS, &[("outcome", outcome)]);
        let Some(why) = failure else {
            return true;
        };
        let (id, created, delivery_id) = (
            task.id.to_string(),
            task.created_at.clone(),
            delivery.id.clone(),
        );
        let recorded = self
            .save(task.id.as_str(), move |tx| {
                log::mark_failed(tx, &delivery_id, &why)?;
                if !started {
                    // A held delivery that never started counts as a run.
                    let counted = tx.run(
                        "UPDATE scheduled_task_webhook_pending SET state = 'failed'
                         WHERE delivery_id = ? AND state = 'running'",
                        [&delivery_id],
                    )?;
                    if uncounted && counted > 0 {
                        tx.run(
                            "UPDATE scheduled_tasks SET run_count = run_count + 1
                             WHERE task_id = ?1 AND created_at = ?2",
                            [&id, &created],
                        )?;
                    }
                    // The replay key goes back, so that a retry runs.
                    dedupe::release(tx, &delivery_id)?;
                }
                Ok(())
            })
            .await;
        if let Err(error) = recorded {
            tracing::warn!(%error, "could not record a failed webhook delivery");
        }
        !started
    }
}

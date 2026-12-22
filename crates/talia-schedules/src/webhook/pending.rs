//! The deliveries held for their window, sent when it ends
//! (`dispatchPendingWebhooks`). A restart finds them in the table.

use talia_contracts_rpc::ScheduledTask;
use talia_model::ThreadId;
use talia_store::rusqlite::{self, Connection, Row, named_params, params};
use talia_store::{FromRow, Query as _};
use tokio::task::JoinHandle;

use super::dedupe::{self, Held, Text};
use super::log::{self, PROMPT_TOO_LONG};
use super::template;
use super::trigger::PROMPT_LIMIT;
use crate::error::{Failure, TaskError};
use crate::run::Delivery;
use crate::service::Schedules;
use crate::sql;

struct Entry {
    delivery_id: String,
    task_json: String,
    request_json: String,
    state: String,
}

impl FromRow for Entry {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            delivery_id: row.get(0)?,
            task_json: row.get(1)?,
            request_json: row.get(2)?,
            state: row.get(3)?,
        })
    }
}

/// Ends a held delivery that will not run.
fn give_up(conn: &Connection, delivery_id: &str, why: &str) -> talia_store::Result<()> {
    log::mark_failed(conn, delivery_id, why)?;
    dedupe::release(conn, delivery_id)
}

fn remove(conn: &Connection, delivery_id: &str) -> talia_store::Result<()> {
    conn.run(
        "DELETE FROM scheduled_task_webhook_pending WHERE delivery_id = ?",
        [delivery_id],
    )?;
    Ok(())
}

/// Frees the task for the next sender, however the work ends.
struct Sending(Schedules, String);

impl Drop for Sending {
    fn drop(&mut self) {
        self.0.limits().stop_sending(&self.1);
    }
}

impl Schedules {
    /// Sends the deliveries whose window has ended, one task's in order and
    /// tasks beside each other.
    pub async fn send_held(&self) -> Result<Vec<JoinHandle<Option<()>>>, TaskError> {
        let now = self.now().millis();
        let unsent = "Could not persist webhook dedupe state.";
        let store = self.ports().store.get();
        // Most looks find nothing, and need no write.
        let idle = store
            .read(move |conn| {
                let due: Option<Text> = conn.first(
                    "SELECT delivery_id FROM scheduled_task_webhook_pending
                     WHERE state != 'pending' OR due_at <= ? LIMIT 1",
                    [now],
                )?;
                Ok::<_, Failure>(due.is_none())
            })
            .await
            .map_err(|error| error.told(None, unsent))?;
        if idle {
            return Ok(Vec::new());
        }
        let tasks = store
            .write(move |tx| {
                tx.run(
                    "UPDATE scheduled_task_webhook_pending SET state = 'dispatching'
                     WHERE state = 'pending' AND due_at <= ?",
                    [now],
                )?;
                let tasks: Vec<Text> = tx.all(
                    "SELECT DISTINCT task_id FROM scheduled_task_webhook_pending
                     WHERE state IN ('dispatching', 'running', 'completed', 'failed')",
                    [],
                )?;
                Ok::<_, Failure>(tasks)
            })
            .await
            .map_err(|error| error.told(None, unsent))?;
        let mut sending = Vec::new();
        for Text(task_id) in tasks {
            if !self.limits().start_sending(&task_id) {
                continue;
            }
            let held = Sending(self.clone(), task_id.clone());
            let this = self.clone();
            sending.push(self.spawn(async move {
                let _held = held;
                let permit = this.limits().permit(&task_id);
                let _turn = permit.lock().await;
                if let Err(error) = this.drain(&task_id).await {
                    tracing::warn!(%task_id, %error, "could not send a held webhook delivery");
                }
            }));
        }
        Ok(sending)
    }

    async fn drain(&self, task_id: &str) -> Result<(), TaskError> {
        let failed = |error: Failure| error.told(Some(task_id), "Could not run webhook delivery.");
        let store = self.ports().store.get();
        loop {
            let id = task_id.to_owned();
            let entry: Option<Entry> = store
                .read(move |conn| {
                    Ok::<_, Failure>(conn.first(
                        "SELECT delivery_id, task_json, request_json, state
                         FROM scheduled_task_webhook_pending
                         WHERE task_id = ?
                           AND state IN ('dispatching', 'running', 'completed', 'failed')
                         ORDER BY due_at, rowid LIMIT 1",
                        [id],
                    )?)
                })
                .await
                .map_err(failed)?;
            let Some(entry) = entry else {
                return Ok(());
            };
            let delivery_id = entry.delivery_id.clone();
            if entry.state == "completed" || entry.state == "failed" {
                let gave_up = entry.state == "failed";
                store
                    .write(move |tx| {
                        if gave_up {
                            give_up(tx, &delivery_id, "The run failed to start.")?;
                        }
                        Ok::<_, Failure>(remove(tx, &delivery_id)?)
                    })
                    .await
                    .map_err(failed)?;
                continue;
            }
            // A command that was accepted belongs to its thread, whatever the
            // task says by now: only its record is left to write.
            if entry.state == "running" && self.record_sent(task_id, &delivery_id).await? {
                continue;
            }
            let Some((task, delivery)) = self.prepare(task_id, entry).await? else {
                continue;
            };
            if !self.run_delivery(task, delivery).await {
                return Ok(());
            }
            store
                .write(move |tx| Ok::<_, Failure>(remove(tx, &delivery_id)?))
                .await
                .map_err(failed)?;
        }
    }

    /// The task and prompt of a held delivery, or `None` when it was given up.
    async fn prepare(
        &self,
        task_id: &str,
        entry: Entry,
    ) -> Result<Option<(ScheduledTask, Delivery)>, TaskError> {
        let failed = |error: Failure| error.told(Some(task_id), "Could not run webhook delivery.");
        // A row that is running was sent already, and keeps what it was sent.
        let found = match entry.state.as_str() {
            "dispatching" => self.find(task_id).await,
            _ => Ok(None),
        };
        // A task that cannot be read is given up, as a payload that cannot.
        let snapshot: Option<ScheduledTask> = talia_json::from_str(&entry.task_json)
            .ok()
            .filter(|_| found.is_ok());
        let current = found.ok().flatten();
        let request = talia_json::from_str::<Held>(&entry.request_json).ok();
        let mut bytes = [0_u8; 6];
        self.ports().random.fill(&mut bytes);
        let frame: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
        let mut changed = None;
        let prepared = snapshot.zip(request).map(|(mut task, request)| {
            // The snapshot keeps which task this was; the prompt is the one
            // saved now.
            if let Some(current) = current
                && current.created_at == task.created_at
                && current.prompt != task.prompt
            {
                task.prompt = current.prompt;
                changed = talia_json::to_string(&task).ok();
            }
            let rendered =
                template::render(task.prompt.as_str(), &request.request(), &frame, false);
            (task, rendered)
        });
        let why = match &prepared {
            None => Some("The pending webhook payload could not be prepared."),
            Some((_, rendered))
                if talia_prims::js::utf16_len(talia_prims::js::trim(&rendered.prompt))
                    > PROMPT_LIMIT =>
            {
                Some(PROMPT_TOO_LONG)
            }
            Some(_) => None,
        };
        let id = entry.delivery_id.clone();
        let store = self.ports().store.get();
        if let Some(why) = why {
            store
                .write(move |tx| {
                    give_up(tx, &id, why)?;
                    Ok::<_, Failure>(remove(tx, &id)?)
                })
                .await
                .map_err(failed)?;
            return Ok(None);
        }
        let Some((task, rendered)) = prepared else {
            return Ok(None);
        };
        let prompt = rendered.prompt.clone();
        store
            .write(move |tx| {
                if let Some(changed) = changed {
                    tx.run(
                        "UPDATE scheduled_task_webhook_pending SET task_json = ?1
                         WHERE delivery_id = ?2",
                        params![changed, id],
                    )?;
                }
                let missing = talia_json::to_string(&rendered.missing).unwrap_or_default();
                Ok::<_, Failure>(log::sent(tx, &id, &rendered.prompt, &missing)?)
            })
            .await
            .map_err(failed)?;
        Ok(Some((task, Delivery::new(entry.delivery_id, prompt))))
    }

    /// Writes the record of a held delivery whose command was accepted before
    /// the record was. `false` when it was not accepted.
    async fn record_sent(&self, task_id: &str, delivery_id: &str) -> Result<bool, TaskError> {
        let failed = |error: Failure| error.told(Some(task_id), "Could not run webhook delivery.");
        let fire_key = format!("{task_id}:webhook:{delivery_id}");
        let command = format!("scheduled-task:{fire_key}");
        let message = format!("scheduled-task-message:{fire_key}");
        let (task, delivery, sent_as) =
            (task_id.to_owned(), delivery_id.to_owned(), message.clone());
        let recorded = self
            .ports()
            .store
            .get()
            .write(move |tx| {
                let Some(thread) = sql::accepted_thread(tx, &command)? else {
                    return Ok::<_, Failure>(None);
                };
                // Each running window is counted once, even when a newer run
                // owns the outcome.
                let counted = tx.run(
                    "UPDATE scheduled_tasks SET run_count = run_count + 1
                     WHERE task_id = ?1 AND EXISTS (
                       SELECT 1 FROM scheduled_task_webhook_pending
                       WHERE delivery_id = ?2 AND state = 'running'
                     )",
                    [&task, &delivery],
                )?;
                if counted == 0 {
                    return Ok(Some((thread, None)));
                }
                tx.run(
                    "UPDATE scheduled_task_webhook_deliveries
                     SET outcome = 'accepted', error = NULL WHERE delivery_id = ?",
                    [&delivery],
                )?;
                let latest: Option<Text> = tx.first(
                    concat!(
                        "UPDATE scheduled_tasks SET last_run_status = 'succeeded',
                           last_run_error = NULL, thread_id = ",
                        sql::recovered_thread!(),
                        ", pending_outcome_thread_id = :thread,
                           pending_outcome_message_id = :message
                         WHERE task_id = :task AND last_run_webhook_delivery_id = :delivery
                         RETURNING last_run_at"
                    ),
                    named_params! {
                        ":thread": thread,
                        ":message": sent_as,
                        ":task": task,
                        ":delivery": delivery,
                        ":scheduled_command": "",
                        ":manual_command": "",
                    },
                )?;
                remove(tx, &delivery)?;
                Ok(Some((thread, latest.map(|text| text.0))))
            })
            .await
            .map_err(failed)?;
        let Some((thread, started)) = recorded else {
            return Ok(false);
        };
        self.notify();
        // A row that was not counted was recorded before: it only goes.
        let Some(started) = started else {
            let gone = delivery_id.to_owned();
            self.ports()
                .store
                .get()
                .write(move |tx| Ok::<_, Failure>(remove(tx, &gone)?))
                .await
                .map_err(failed)?;
            return Ok(true);
        };
        if let Ok(thread) = ThreadId::new(thread) {
            self.watch_outcome(task_id, &started, &thread, &message);
        }
        Ok(true)
    }
}

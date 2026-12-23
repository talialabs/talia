//! What the code of a `step` or an `onEnd` asks of the server: signals, other
//! runs and the store. Upstream: `workflows/stepServices.ts`.
//!
//! A step that is tried again asks again: a signal is told apart by its id, a
//! start by its key, and a transaction's writes come all at once, at its end.

use std::sync::Arc;

use serde_json::{Map, Value, json};
use talia_prims::DateTimeUtc;
use talia_store::WriteTx;

use crate::engine::{Engine, RunError, Start};
use crate::host::Answer;
use crate::references;
use crate::runs::{announce, tell};
use crate::signals::{self, Address, Delivery, Sender, Signal, Touched};
use crate::{store, view};

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

fn told(error: impl std::fmt::Display) -> String {
    error.to_string()
}

/// A value from outside is checked against its wait inside the write, so one
/// larger than a webhook may send is turned down before it.
fn no_larger_than_a_body(value: &Value) -> Result<(), RunError> {
    if talia_json::stringify(value).len() > crate::hooks::MAX_BODY_BYTES {
        return Err(RunError::Input(
            "The value is larger than 1 MiB.".to_owned(),
        ));
    }
    Ok(())
}

impl Engine {
    /// One transaction of signals: the runs it woke are told once it is in.
    pub(crate) async fn signalled<T: Send + 'static>(
        &self,
        work: impl FnOnce(&WriteTx<'_>, DateTimeUtc, &mut Touched) -> talia_store::Result<T>
        + Send
        + 'static,
    ) -> talia_store::Result<T> {
        let now = self.now();
        let changes = self.changes.clone();
        let hub = self.hub.clone();
        self.store
            .write(move |tx| -> talia_store::Result<T> {
                let mut touched = Touched::default();
                let done = work(tx, now, &mut touched)?;
                tell(tx, changes, touched.0);
                announce(tx, hub, touched.1)?;
                Ok(done)
            })
            .await
    }

    /// Answers one call of a step's code; `None` when `op` is no such call.
    pub(crate) async fn step_call(
        self: &Arc<Self>,
        run_id: &str,
        op: &str,
        fields: &mut Map<String, Value>,
    ) -> Option<Answer> {
        Some(match op {
            "signal" => self.signal(fields).await,
            "signalAll" => self.signal_all(fields).await,
            "withdraw" => self.withdraw(run_id, fields).await,
            "start" => self.start_from(fields).await,
            "cancel" => self.cancel_from(fields).await,
            "runs" => self.listed(fields).await,
            "store.get" => self.store_get(fields).await,
            "store.list" => self.store_list(fields).await,
            "store.write" => self.store_write(fields).await,
            "forge" => self.forge_call(run_id, fields).await,
            _ => return None,
        })
    }

    async fn signal(&self, fields: &mut Map<String, Value>) -> Answer {
        let mut take = |name: &str| fields.remove(name).unwrap_or(Value::Null);
        let address = Address::of(&take("address")).ok_or("A signal needs an address.")?;
        let signal = Signal {
            address,
            value: take("value"),
            id: text(&take("id")),
            ttl_ms: take("ttlMs").as_f64().map(|millis| {
                #[allow(clippy::cast_possible_truncation)]
                let millis = millis as i64;
                millis
            }),
            forever: take("keep") == true,
            sender: Sender::default(),
            question: None,
            grant: false,
        };
        let sent = self
            .signalled(move |tx, now, touched| signals::send(tx, now, &signal, touched))
            .await
            .map_err(told)??;
        Ok(match sent {
            // Upstream's step is not told a retry from the first.
            Delivery::Delivered | Delivery::AlreadyDelivered => "delivered",
            Delivery::Buffered => "buffered",
        }
        .into())
    }

    async fn signal_all(&self, fields: &mut Map<String, Value>) -> Answer {
        let mut take = |name: &str| fields.remove(name).unwrap_or(Value::Null);
        let channel = text(&take("channel"));
        let workflow = take("workflow").as_str().map(str::to_owned);
        let value = take("value");
        let woken = self
            .signalled(move |tx, now, touched| {
                signals::send_all(tx, now, &channel, workflow.as_deref(), &value, touched)
            })
            .await
            .map_err(told)?;
        Ok(woken.into())
    }

    async fn withdraw(&self, run_id: &str, fields: &mut Map<String, Value>) -> Answer {
        let mut take = |name: &str| fields.remove(name).unwrap_or(Value::Null);
        let target = text(&take("target"));
        let name = text(&take("name"));
        let reason = take("reason").as_str().map(str::to_owned);
        let by = format!("run {run_id}");
        self.require(&target).await.map_err(told)?;
        let taken = self
            .signalled(move |tx, now, touched| {
                signals::withdraw(tx, now, &target, &name, &by, reason.as_deref(), touched)
            })
            .await
            .map_err(told)?;
        Ok(if taken { "withdrawn" } else { "not_open" }.into())
    }

    async fn start_from(self: &Arc<Self>, fields: &mut Map<String, Value>) -> Answer {
        let mut take = |name: &str| fields.remove(name).unwrap_or(Value::Null);
        let parent = take("parent");
        let parent = parent["runId"]
            .as_str()
            .zip(parent["wait"].as_str())
            .map(|(run_id, wait)| (run_id.to_owned(), wait.to_owned()));
        let start = Start {
            workflow: text(&take("workflow")),
            version: take("version").as_f64(),
            input: take("input"),
            encoded: true,
            key: text(&take("key")),
            parent,
            subject: match take("subject") {
                Value::Null => None,
                about => Some(references::subject("start's subject", &about)?),
            },
        };
        let run_id = self.start_run(start).await.map_err(told)?;
        Ok(json!({ "runId": run_id }))
    }

    async fn cancel_from(self: &Arc<Self>, fields: &mut Map<String, Value>) -> Answer {
        let mut take = |name: &str| fields.remove(name).unwrap_or(Value::Null);
        let target = text(&take("target"));
        let reason = take("reason").as_str().map(str::to_owned);
        self.cancel(&target, reason).await.map_err(told)?;
        Ok(Value::Null)
    }

    async fn listed(&self, fields: &mut Map<String, Value>) -> Answer {
        let filter = fields.remove("filter").unwrap_or(Value::Null);
        let given = |name: &str| filter[name].as_str().map(str::to_owned);
        let filter = store::StepFilter {
            workflow: given("workflow"),
            status: given("status"),
            key_prefix: given("keyPrefix"),
            kind: given("kind"),
            tag: given("tag"),
            subject: given("subject"),
            named: match &filter["subject"] {
                Value::Object(_) => {
                    let about = references::subject("runs' subject", &filter["subject"])?;
                    Some(talia_json::stringify(&json!([about.kind, about.key])))
                }
                _ => None,
            },
            before: given("before"),
            limit: filter["limit"].as_u64().unwrap_or(500),
        };
        if let Some(before) = &filter.before
            && self.row(before).await.map_err(told)?.is_none()
        {
            return Err(format!("runs' `before` names no run: {before}."));
        }
        let rows = self
            .store
            .read(move |conn| store::matching(conn, &filter))
            .await
            .map_err(told)?;
        let runs = rows
            .into_iter()
            .map(|(row, key)| {
                let subject = row
                    .subject_json
                    .as_deref()
                    .and_then(view::subject)
                    .unwrap_or(Value::Null);
                json!({
                    "id": row.run_id,
                    "workflow": row.workflow,
                    "key": key,
                    "title": row.title,
                    "status": row.status,
                    "detail": row.detail,
                    "tags": talia_json::parse(&row.tags_json).unwrap_or_else(|_| json!([])),
                    "subject": subject,
                    "startedAt": row.started_at,
                    "endedAt": row.ended_at,
                })
            })
            .collect::<Vec<_>>();
        Ok(runs.into())
    }

    async fn store_get(&self, fields: &mut Map<String, Value>) -> Answer {
        let key = text(&fields.remove("key").unwrap_or(Value::Null));
        let held = self
            .store
            .read(move |conn| store::kept(conn, &key))
            .await
            .map_err(told)?;
        Ok(json!({ "value": held }))
    }

    async fn store_list(&self, fields: &mut Map<String, Value>) -> Answer {
        let prefix = text(&fields.remove("prefix").unwrap_or(Value::Null));
        let rows = self
            .store
            .read(move |conn| store::stored(conn, &prefix))
            .await
            .map_err(told)?;
        Ok(rows
            .into_iter()
            .map(|(key, value)| json!([key, value]))
            .collect::<Vec<_>>()
            .into())
    }

    async fn store_write(&self, fields: &mut Map<String, Value>) -> Answer {
        let writes: Vec<(String, Option<String>)> = fields
            .remove("writes")
            .as_ref()
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(|write| (text(&write[0]), write[1].as_str().map(str::to_owned)))
            .collect();
        let at = self.now().format_iso();
        self.store
            .write(move |tx| -> talia_store::Result<()> {
                for (key, value) in &writes {
                    store::keep(tx, key, value.as_deref(), &at)?;
                }
                Ok(())
            })
            .await
            .map_err(told)?;
        Ok(Value::Null)
    }

    /// A signal from outside a run, as `t3_workflow` sends it: under the name of
    /// the client, with no session, no question's token and no grant, so it ends
    /// no wait that a body's `signal` could not.
    pub(crate) async fn signal_from(
        &self,
        address: Address,
        value: Value,
        id: String,
        answered_by: Option<String>,
    ) -> Result<Delivery, RunError> {
        let signal = Signal {
            address,
            value,
            id,
            ttl_ms: None,
            forever: false,
            sender: Sender {
                label: answered_by,
                session: None,
            },
            question: None,
            grant: false,
        };
        no_larger_than_a_body(&signal.value)?;
        self.signalled(move |tx, now, touched| signals::send(tx, now, &signal, touched))
            .await?
            .map_err(RunError::Input)
    }

    /// Closes an open question of a run without an answer; `false` when none is
    /// open.
    pub(crate) async fn withdraw_question(
        &self,
        run_id: &str,
        name: &str,
        by: &str,
        reason: Option<String>,
    ) -> Result<bool, RunError> {
        self.require(run_id).await?;
        let (run_id, name, by) = (run_id.to_owned(), name.to_owned(), by.to_owned());
        Ok(self
            .signalled(move |tx, now, touched| {
                signals::withdraw(tx, now, &run_id, &name, &by, reason.as_deref(), touched)
            })
            .await?)
    }

    /// A person's answer to the question `name` of a run. One that is answered
    /// or was never asked is left alone.
    pub(crate) async fn answer_question(
        &self,
        run_id: &str,
        name: &str,
        value: Value,
        sender: Sender,
    ) -> Result<(), RunError> {
        let (id, wait_name) = (run_id.to_owned(), name.to_owned());
        let Some(wait) = self
            .store
            .read(move |conn| store::wait(conn, &id, &wait_name))
            .await?
        else {
            return Ok(());
        };
        if wait.request_json.is_none() || wait.woke_json.is_some() {
            return Ok(());
        }
        no_larger_than_a_body(&value)?;
        // Named by this asking of the question, so every answer to it is one
        // signal.
        let signal = Signal {
            address: Address::Run {
                run_id: run_id.to_owned(),
                wait: name.to_owned(),
            },
            value,
            id: format!("answer:{}", wait.token),
            ttl_ms: None,
            forever: false,
            sender,
            question: Some(wait.token),
            grant: false,
        };
        self.signalled(move |tx, now, touched| signals::send(tx, now, &signal, touched))
            .await?
            .map_err(RunError::Input)?;
        Ok(())
    }
}

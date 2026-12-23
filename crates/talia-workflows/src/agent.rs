//! What `t3_workflow` asks of the workflows (`WorkflowEngine.ts`, the service
//! `Workflows`, as `toolkits/workflow` uses it).

use std::collections::HashSet;
use std::sync::Arc;

use async_trait::async_trait;
use serde::Serialize;
use serde_json::{Value, json};
use talia_kernel::{SignalDelivery, WorkflowFilter, WorkflowRefusal, WorkflowRuns};

use crate::definitions::Registered;
use crate::engine::RunError;
use crate::error::Error;
use crate::service::{Live, Service};
use crate::signals::{Address, Delivery};
use crate::{hooks, store, view};

pub(crate) struct AgentRuns(pub(crate) Arc<Service>);

fn refusal(error: impl Into<Error>) -> WorkflowRefusal {
    match error.into() {
        Error::Store(error) | Error::Run(RunError::Store(error)) => {
            WorkflowRefusal::Failed(error.to_string())
        }
        refused => WorkflowRefusal::Refused(refused.to_string()),
    }
}

fn wire<T: Serialize>(value: T) -> Result<Value, WorkflowRefusal> {
    serde_json::to_value(value).map_err(|error| WorkflowRefusal::Failed(error.to_string()))
}

impl AgentRuns {
    /// The workflows there are, refused while the switch is off. None while no
    /// file defines anything and no run is kept.
    async fn here(&self) -> Result<Option<(Arc<Live>, Registered)>, WorkflowRefusal> {
        let live = self.0.on().await.map_err(refusal)?;
        let registered = Service::registered(&live);
        Ok((!registered.disabled).then_some((live, registered)))
    }

    /// The same for what needs a workflow to be there.
    async fn able(&self) -> Result<(Arc<Live>, Registered), WorkflowRefusal> {
        self.here()
            .await?
            .ok_or_else(|| refusal(Error::NoWorkflows))
    }

    async fn read<T: Send + 'static>(
        &self,
        read: impl FnOnce(&talia_store::rusqlite::Connection) -> Result<T, Error> + Send + 'static,
    ) -> Result<T, WorkflowRefusal> {
        self.0.ports.store.get().read(read).await.map_err(refusal)
    }
}

#[async_trait]
impl WorkflowRuns for AgentRuns {
    async fn runs(&self, filter: WorkflowFilter) -> Result<Vec<Value>, WorkflowRefusal> {
        let Some((_, registered)) = self.here().await? else {
            return Ok(Vec::new());
        };
        let runs = self
            .read(move |conn| {
                if let Some(before) = &filter.before
                    && store::run(conn, before)?.is_none()
                {
                    let problem = format!("No run {before} to list after.");
                    return Ok(Err(problem));
                }
                let paged = filter.before.is_some() || filter.limit.is_some();
                let named = filter.tag.is_some() || filter.subject.is_some();
                let rows = if paged {
                    let top = filter.status.is_none().then_some(false);
                    store::listed(conn, &filter, top)?
                } else if filter.status.is_some() {
                    store::listed(conn, &filter, None)?
                } else if named {
                    let mut rows = store::listed(conn, &filter, Some(false))?;
                    rows.extend(store::listed(conn, &filter, Some(true))?);
                    let mut seen = HashSet::new();
                    rows.retain(|row| seen.insert(row.run_id.clone()));
                    rows.sort_by(|a, b| b.started_at.cmp(&a.started_at));
                    rows
                } else {
                    store::newest_whole(conn)?
                };
                Ok(Ok(rows))
            })
            .await?
            .map_err(WorkflowRefusal::Refused)?;
        runs.iter()
            .map(|row| wire(view::run(row, &registered)))
            .collect()
    }

    async fn run(&self, run_id: &str) -> Result<Value, WorkflowRefusal> {
        wire(self.0.get(run_id).await.map_err(refusal)?)
    }

    async fn questions(&self) -> Result<Vec<Value>, WorkflowRefusal> {
        if self.here().await?.is_none() {
            return Ok(Vec::new());
        }
        let questions = self
            .read(|conn| Ok(view::questions(conn, &store::questions(conn)?)?))
            .await?;
        questions.into_iter().map(wire).collect()
    }

    async fn hooks(&self) -> Result<Vec<Value>, WorkflowRefusal> {
        let Some((_, registered)) = self.here().await? else {
            return Ok(Vec::new());
        };
        let tokens = self.read(|conn| Ok(store::hook_tokens(conn)?)).await?;
        let hooks = hooks::hooks(&registered).into_iter();
        Ok(hooks
            .filter_map(|hook| {
                let token = tokens.get(&hook.id)?;
                let id = talia_prims::js::encode_uri_component(&hook.id).ok()?;
                Some(json!({
                    "workflow": hook.definition.name,
                    "name": hook.name,
                    "path": format!("/api/hooks/{id}/{token}"),
                }))
            })
            .collect())
    }

    async fn start(&self, name: &str, input: Value, key: &str) -> Result<String, WorkflowRefusal> {
        let (live, _) = self.able().await?;
        live.engine.start(name, input, key).await.map_err(refusal)
    }

    async fn resume(&self, run_id: &str) -> Result<(), WorkflowRefusal> {
        self.0.resume(run_id).await.map_err(refusal)
    }

    async fn cancel(&self, run_id: &str, reason: Option<String>) -> Result<(), WorkflowRefusal> {
        self.0.cancel(run_id, reason).await.map_err(refusal)
    }

    async fn signal(
        &self,
        address: Value,
        value: Value,
        id: &str,
        answered_by: Option<String>,
    ) -> Result<SignalDelivery, WorkflowRefusal> {
        let (live, _) = self.able().await?;
        let address = Address::of(&address)
            .ok_or_else(|| WorkflowRefusal::Refused("A signal needs an address.".to_owned()))?;
        let sent = live
            .engine
            .signal_from(address, value, id.to_owned(), answered_by)
            .await
            .map_err(refusal)?;
        Ok(match sent {
            Delivery::Delivered => SignalDelivery::Delivered,
            Delivery::Buffered => SignalDelivery::Buffered,
            Delivery::AlreadyDelivered => SignalDelivery::AlreadyDelivered,
        })
    }

    async fn withdraw(
        &self,
        run_id: &str,
        wait: &str,
        by: &str,
        reason: Option<String>,
    ) -> Result<bool, WorkflowRefusal> {
        let (live, _) = self.able().await?;
        live.engine
            .withdraw_question(run_id, wait, by, reason)
            .await
            .map_err(refusal)
    }

    async fn stored(&self, prefix: &str) -> Result<Vec<Value>, WorkflowRefusal> {
        if self.here().await?.is_none() {
            return Ok(Vec::new());
        }
        let prefix = prefix.to_owned();
        let kept = self
            .read(move |conn| Ok(store::stored(conn, &prefix)?))
            .await?;
        Ok(kept
            .into_iter()
            .map(|(key, value)| {
                let value = talia_json::parse(&value).unwrap_or(Value::Null);
                json!({ "key": key, "value": value })
            })
            .collect())
    }

    async fn store(&self, key: &str, value: Option<Value>) -> Result<(), WorkflowRefusal> {
        let (live, _) = self.able().await?;
        let key = key.to_owned();
        let value = value.map(|value| talia_json::stringify(&value));
        let at = talia_prims::DateTimeUtc::now(live.engine.env.clock.as_ref()).format_iso();
        self.0
            .ports
            .store
            .get()
            .write(move |tx| store::keep(tx, &key, value.as_deref(), &at))
            .await
            .map_err(refusal)
    }
}

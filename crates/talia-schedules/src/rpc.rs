//! The `scheduledTasks.*` methods (`ws.ts`). The server decodes each payload
//! with upstream's schema before it arrives here.

use async_trait::async_trait;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use talia_app::{Registry, RpcError, RpcRequest, RpcSink, Streaming};
use talia_contracts_rpc::{
    ScheduledTaskDeleteInput, ScheduledTaskGetWebhookDeliveryInput,
    ScheduledTaskListWebhookDeliveriesInput, ScheduledTaskRotateWebhookTokenInput,
    ScheduledTaskRunNowInput, ScheduledTaskSetEnabledInput, ScheduledTaskUpsertInput,
};
use tokio::sync::watch;

use crate::error::TaskError;
use crate::service::Schedules;

/// Only who may operate tasks may read the URL that runs one.
const OPERATE: &str = "orchestration:operate";

pub(crate) fn register(app: &mut Registry, schedules: &Schedules) {
    app.stream("scheduledTasks.subscribe", Subscribe(schedules.clone()));
    let tasks = schedules.clone();
    app.unary("scheduledTasks.upsert", move |request| {
        let tasks = tasks.clone();
        async move {
            let input: ScheduledTaskUpsertInput = read(request)?;
            answer(
                tasks
                    .upsert(input)
                    .await
                    .map(|task| json!({ "task": task })),
            )
        }
    });
    let tasks = schedules.clone();
    app.unary("scheduledTasks.setEnabled", move |request| {
        let tasks = tasks.clone();
        async move {
            let input: ScheduledTaskSetEnabledInput = read(request)?;
            let task = tasks.set_enabled(&input.id, input.enabled).await;
            answer(task.map(|task| json!({ "task": task })))
        }
    });
    let tasks = schedules.clone();
    app.unary("scheduledTasks.runNow", move |request| {
        let tasks = tasks.clone();
        async move {
            let input: ScheduledTaskRunNowInput = read(request)?;
            let ran = tasks.run_now(&input.id).await;
            answer(ran.map(|ran| json!({ "task": ran.task })))
        }
    });
    let tasks = schedules.clone();
    app.unary("scheduledTasks.delete", move |request| {
        let tasks = tasks.clone();
        async move {
            let input: ScheduledTaskDeleteInput = read(request)?;
            let deleted = tasks.delete(&input.id).await;
            answer(deleted.map(|()| json!({ "id": input.id })))
        }
    });
    let tasks = schedules.clone();
    app.unary("scheduledTasks.rotateWebhookToken", move |request| {
        let tasks = tasks.clone();
        async move {
            let input: ScheduledTaskRotateWebhookTokenInput = read(request)?;
            let task = tasks.rotate_webhook_token(&input.id).await;
            answer(task.map(|task| json!({ "task": task })))
        }
    });
    let tasks = schedules.clone();
    app.unary("scheduledTasks.listWebhookDeliveries", move |request| {
        let tasks = tasks.clone();
        async move {
            let input: ScheduledTaskListWebhookDeliveriesInput = read(request)?;
            let any = input.accept_any_outcome.flatten() == Some(true);
            let found = tasks.webhook_deliveries(&input.id, any).await;
            answer(found.map(|deliveries| json!({ "deliveries": deliveries })))
        }
    });
    let tasks = schedules.clone();
    app.unary("scheduledTasks.getWebhookDelivery", move |request| {
        let tasks = tasks.clone();
        async move {
            let input: ScheduledTaskGetWebhookDeliveryInput = read(request)?;
            let any = input.accept_any_outcome.flatten() == Some(true);
            let found = tasks
                .webhook_delivery(&input.id, input.delivery_id.as_str(), any)
                .await;
            answer(found.map(|delivery| json!({ "delivery": delivery })))
        }
    });
}

fn read<T: DeserializeOwned>(request: RpcRequest) -> Result<T, RpcError> {
    serde_json::from_value(request.payload)
        .map_err(|error| RpcError::Die(format!("Invalid scheduled task request: {error}")))
}

fn answer(result: Result<Value, TaskError>) -> Result<Value, RpcError> {
    result.map_err(|error| RpcError::Fail(error.wire()))
}

/// The list, then the list again after each change.
struct Subscribe(Schedules);

/// Waits until the machine is linked or unlinked, which changes the addresses.
async fn linked(link: Option<&mut watch::Receiver<()>>) {
    let changed = match link {
        Some(link) => link.changed().await.is_ok(),
        None => false,
    };
    if !changed {
        std::future::pending::<()>().await;
    }
}

#[async_trait]
impl Streaming for Subscribe {
    async fn run(&self, request: RpcRequest, sink: &mut dyn RpcSink) -> Result<(), RpcError> {
        let sees_urls = request.session.has_scope(OPERATE);
        // Before the first read, so that no change is missed.
        let mut changes = self.0.changes();
        let relay = self.0.ports().relay.get();
        let mut link = relay.and_then(|relay| relay.changes());
        loop {
            let list = self
                .0
                .list()
                .await
                .map_err(|error| RpcError::Fail(error.wire()))?;
            let mut tasks = list.tasks;
            if !sees_urls {
                tasks.iter_mut().for_each(|task| task.webhook = None);
            }
            sink.send(vec![json!({ "tasks": tasks, "timeZone": list.time_zone })])
                .await?;
            tokio::select! {
                () = request.cancelled.cancelled() => return Ok(()),
                changed = changes.changed() => if changed.is_err() {
                    return Ok(());
                },
                // Upstream tells a new address at the next change of a task.
                () = linked(link.as_mut()) => {}
            }
        }
    }
}

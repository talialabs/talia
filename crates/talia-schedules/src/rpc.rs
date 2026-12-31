//! The `scheduledTasks.*` methods (`ws.ts`). The server decodes each payload
//! with upstream's schema before it arrives here.

use std::sync::Arc;

use async_trait::async_trait;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use talia_app::{ClientSession, Registry, RpcError, RpcRequest, RpcSink, Streaming};
use talia_contracts_rpc::{
    ScheduledTask, ScheduledTaskDeleteInput, ScheduledTaskGetWebhookDeliveryInput,
    ScheduledTaskListWebhookDeliveriesInput, ScheduledTaskRotateWebhookTokenInput,
    ScheduledTaskRunNowInput, ScheduledTaskSetEnabledInput, ScheduledTaskUpsertInput,
};
use tokio::sync::watch;

use crate::error::TaskError;
use crate::service::Schedules;

/// Only who may operate tasks may read the URL that runs one.
const OPERATE: &str = "orchestration:operate";

/// `task` as `session` is told it. Over the port at home everybody on that network would read the URL,
/// which is good for whoever knows it.
fn told(mut task: ScheduledTask, session: &ClientSession) -> ScheduledTask {
    if !session.has_scope(OPERATE) || session.is_via_home() {
        task.webhook = None;
    }
    task
}

fn one(task: ScheduledTask, session: &ClientSession) -> Value {
    json!({ "task": told(task, session) })
}

pub(crate) fn register(app: &mut Registry, schedules: &Schedules) {
    app.stream("scheduledTasks.subscribe", Subscribe(schedules.clone()));
    let tasks = schedules.clone();
    app.unary("scheduledTasks.upsert", move |request: RpcRequest| {
        let tasks = tasks.clone();
        async move {
            let session = Arc::clone(&request.session);
            let input: ScheduledTaskUpsertInput = read(request)?;
            answer(tasks.upsert(input).await.map(|task| one(task, &session)))
        }
    });
    let tasks = schedules.clone();
    app.unary("scheduledTasks.setEnabled", move |request: RpcRequest| {
        let tasks = tasks.clone();
        async move {
            let session = Arc::clone(&request.session);
            let input: ScheduledTaskSetEnabledInput = read(request)?;
            let task = tasks.set_enabled(&input.id, input.enabled).await;
            answer(task.map(|task| one(task, &session)))
        }
    });
    let tasks = schedules.clone();
    app.unary("scheduledTasks.runNow", move |request: RpcRequest| {
        let tasks = tasks.clone();
        async move {
            let session = Arc::clone(&request.session);
            let input: ScheduledTaskRunNowInput = read(request)?;
            let ran = tasks.run_now(&input.id).await;
            answer(ran.map(|ran| one(ran.task, &session)))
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
    app.unary(
        "scheduledTasks.rotateWebhookToken",
        move |request: RpcRequest| {
            let tasks = tasks.clone();
            async move {
                let session = Arc::clone(&request.session);
                let input: ScheduledTaskRotateWebhookTokenInput = read(request)?;
                let task = tasks.rotate_webhook_token(&input.id).await;
                answer(task.map(|task| one(task, &session)))
            }
        },
    );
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
            let tasks = { list.tasks.into_iter() }.map(|task| told(task, &request.session));
            let tasks: Vec<_> = tasks.collect();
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_address_of_a_webhook_is_told_only_where_nobody_else_reads_it() {
        let task = json!({
            "id": "deploy", "title": "Deploy", "prompt": "Deploy it", "enabled": true,
            "schedule": {"type": "interval", "everyMs": 3_600_000}, "projectId": "one",
            "threadId": null, "sendMode": "queue",
            "workspaceStrategy": {"type": "root", "branch": "main"},
            "modelSelection": {"instanceId": "codex", "model": "gpt-5"},
            "runtimeMode": "full-access", "interactionMode": "default",
            "createdBy": "user", "creationSource": "web",
            "createdAt": "2026-01-02T03:04:05.006Z", "updatedAt": "2026-01-02T03:04:05.006Z",
            "nextRunAt": null, "lastRunAt": null, "lastRunStatus": "never", "lastRunError": null,
            "runCount": 0,
            "webhook": {"path": "/api/hooks/deploy/made-up", "url": null, "hasSecret": false},
        });
        let task: ScheduledTask = serde_json::from_value(task).unwrap();
        for (scope, is_home, is_told) in [
            (OPERATE, false, true),
            (OPERATE, true, false),
            ("orchestration:read", false, false),
        ] {
            let mut session = ClientSession::default();
            session.scopes.insert(scope.to_owned());
            session.set_via_home(is_home);
            let answer = one(task.clone(), &session);
            assert_eq!(answer["task"]["id"], "deploy");
            let path = answer["task"]["webhook"]["path"].as_str();
            assert_eq!(path.is_some(), is_told, "{scope} {is_home}: {answer}");
        }
    }
}

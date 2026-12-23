//! `request_secret` (`OrchestratorMcpService.requestSecret`): a card asks the
//! user, and the agent gets a one-use ref or a file, never the value.
//!
//! No value goes into a result, an error or a log line, also not the `value`
//! an agent pastes. (The agent's own call, with its arguments, is in the
//! thread's timeline as upstream has it.)

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use talia_app::Want;
use talia_contracts::{
    OrchestrationV2SecretRequestDelivery as Delivery, OrchestrationV2SecretRequestField as Field,
    OrchestrationV2SecretRequestStatus as SecretStatus, TrimmedNonEmptyString,
};
use talia_kernel::RecordFilter;
use talia_model::{CommandId, RecordField, RunId, RunStatus, ThreadId, TurnItemId};
use talia_prims::meter;
use talia_prims::{clock, ids, js};
use talia_provider::{McpCapability, Secret};

use super::access::{Services, unavailable};
use super::output;
use crate::secrets::{Asked, Files, Secrets, card_of, is_over};
use crate::tool::{Tool, ToolCall, ToolError, ToolOutput};

const NAME: &str = "request_secret";
const POLL: Duration = Duration::from_millis(500);
/// What a steer gets to reach the provider before the call ends as cancelled.
const STEER_WAIT: Duration = Duration::from_millis(500);
const DEFAULT_TIMEOUT_MS: u64 = 10 * 60 * 1_000;
const MAX_TIMEOUT_MS: u64 = 60 * 60 * 1_000;

pub(super) struct RequestSecret {
    pub services: Arc<Services>,
    pub secrets: Want<Secrets>,
}

#[derive(Clone, Copy, PartialEq, Deserialize)]
enum Wanted {
    #[serde(rename = "secretRef")]
    Ref,
    #[serde(rename = "file")]
    File,
}

/// The arguments, with their text trimmed as upstream decodes it. No `Debug`:
/// `value` is a secret.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Input {
    label: TrimmedNonEmptyString,
    reason: TrimmedNonEmptyString,
    url: Option<TrimmedNonEmptyString>,
    placeholder: Option<TrimmedNonEmptyString>,
    delivery: Option<Wanted>,
    fields: Option<Vec<Field>>,
    /// Not trimmed: it is kept as the user pasted it.
    value: Option<String>,
    timeout_ms: Option<f64>,
    client_request_id: Option<TrimmedNonEmptyString>,
}

/// The fields with the text the card's type does not trim by itself.
fn trimmed(fields: Vec<Field>) -> Vec<Field> {
    let trim = |mut field: Field| {
        if let Some(Some(text)) = &mut field.placeholder {
            *text = js::trim(text).to_owned();
        }
        field
    };
    fields.into_iter().map(trim).collect()
}

fn failure(code: &str, message: impl Into<String>) -> ToolError {
    ToolError::orchestrator(code, message)
}

fn not_active() -> ToolError {
    failure(
        "parent_not_active",
        "Asking for a secret requires an active run owned by this MCP provider session.",
    )
}

/// The note upstream gives with a card that ended without a secret
/// (`SECRET_REQUEST_UNSAVED_NOTE`).
fn unsaved(status: &str) -> ToolOutput {
    let note = match status {
        "declined" => {
            "The user declined. Don't ask for it in chat or another way; say what's blocked and go on without it."
        }
        "cancelled" => {
            "The card closed with the run. Ask again with a new clientRequestId only if the secret is still needed."
        }
        _ => {
            "No answer in time. Don't ask in chat; ask again with a new clientRequestId only if it is still needed."
        }
    };
    output(NAME, &json!({ "status": status, "note": note }))
}

/// How the wait for a card ended.
enum Ended {
    Saved,
    Declined,
    Cancelled,
    /// The run goes on: the card was closed by a steer.
    CancelledInRun,
}

/// One card of one call.
#[derive(Clone)]
struct Card {
    secrets: Arc<Secrets>,
    asked: Asked,
    namespace: String,
    key: String,
}

impl Card {
    async fn record(&self, status: SecretStatus) -> Result<(), ToolError> {
        let word = match status {
            SecretStatus::Pending => "secret-pending",
            _ => "secret-cancelled",
        };
        let parts = [self.namespace.as_str(), word, self.key.as_str()];
        let id = CommandId::new(ids::join("command:mcp", &parts)).map_err(unavailable)?;
        let sent = self.secrets.dispatch(self.asked.record(id, status)).await;
        sent.map_err(|error| {
            failure(
                "orchestration_error",
                format!("Could not record the secret request: {error}"),
            )
        })
    }

    /// Only this call can hand the agent its ref, so the card must not
    /// outlive it.
    async fn close(&self) {
        if let Err(error) = self.record(SecretStatus::Cancelled).await {
            tracing::warn!(%error, "Could not close a secret request card");
        }
    }

    async fn wait(&self) -> Result<Ended, ToolError> {
        let asked = &self.asked;
        loop {
            let records = self.secrets.cards(&asked.thread_id, true).await;
            let records = records.map_err(|error| {
                failure(
                    "orchestration_error",
                    format!("Unable to read the secret request: {error}"),
                )
            })?;
            let card = card_of(&records, &asked.turn_item_id);
            let run = records.runs.iter().find(|run| run.id == asked.run_id);
            // A steering restart replaces the run's root: the card asked
            // before it can no longer be answered into the new attempt.
            let going = run.is_some_and(|run| {
                !is_over(run.status) && run.root_node_id.as_ref() == Some(&asked.node_id)
            });
            match card.map(|card| card.secret_status) {
                Some(SecretStatus::Saved) => return Ok(Ended::Saved),
                Some(SecretStatus::Declined) => return Ok(Ended::Declined),
                Some(SecretStatus::Cancelled) if going => return Ok(Ended::CancelledInRun),
                Some(SecretStatus::Cancelled) => return Ok(Ended::Cancelled),
                Some(SecretStatus::Pending) | None => {}
            }
            if !going {
                self.record(SecretStatus::Cancelled).await?;
                return Ok(Ended::Cancelled);
            }
            self.secrets.env.get().clock.sleep(POLL).await;
        }
    }
}

/// Closes the card of a call that is dropped while it waits.
struct Open(Option<Card>);

impl Drop for Open {
    fn drop(&mut self) {
        if let Some(card) = self.0.take()
            && let Ok(runtime) = tokio::runtime::Handle::try_current()
        {
            runtime.spawn(async move { card.close().await });
        }
    }
}

impl RequestSecret {
    async fn active_run(
        &self,
        secrets: &Secrets,
        thread: &ThreadId,
        instance: &str,
    ) -> Result<(RunId, talia_model::NodeId), ToolError> {
        let filter = RecordFilter {
            run_statuses: Some(vec![
                RunStatus::Preparing,
                RunStatus::Starting,
                RunStatus::Running,
                RunStatus::Waiting,
            ]),
            ..RecordFilter::default()
        };
        let reads = secrets.reads.get();
        let records = reads
            .thread_records(thread, &[RecordField::Runs], filter)
            .await;
        let records = records.map_err(|error| {
            failure(
                "orchestration_error",
                format!("Unable to read thread {thread}: {error}"),
            )
        })?;
        let run = records
            .runs
            .into_iter()
            .filter(talia_rules::is_active_run)
            .max_by_key(|run| run.ordinal)
            .filter(|run| run.provider_instance_id.as_str() == instance)
            .ok_or_else(not_active)?;
        let root = run.root_node_id.ok_or_else(not_active)?;
        Ok((run.id, root))
    }

    async fn request(
        &self,
        call: ToolCall,
        input: Input,
        secrets: Arc<Secrets>,
    ) -> Result<ToolOutput, ToolError> {
        let grant = call.caller.agent()?;
        let thread = grant.thread_id.clone();
        let instance = grant.instance_id.as_str();
        let (run_id, node_id) = self.active_run(&secrets, &thread, instance).await?;
        if input.fields.is_some() && (input.value.is_some() || input.delivery == Some(Wanted::Ref))
        {
            return Err(failure(
                "invalid_request",
                "`fields` values are saved as files. Leave out `value` and `delivery: \"secretRef\"`.",
            ));
        }
        let to_file = input.fields.is_some() || input.delivery == Some(Wanted::File);
        let request_id = || {
            let sent = input.client_request_id.as_deref().map(str::to_owned);
            sent.unwrap_or_else(|| secrets.env.get().uuids.v4())
        };

        // A secret the user already pasted needs no card.
        if let Some(value) = input.value {
            if input.delivery == Some(Wanted::Ref) {
                return Err(failure(
                    "invalid_request",
                    "A pasted `value` is saved as a file. Leave out `delivery: \"secretRef\"`.",
                ));
            }
            let namespace = &grant.credential_id;
            let value = Secret::new(value);
            let thread = thread.to_string();
            let key = request_id();
            let file = secrets.save_pasted(&thread, namespace, &key, value);
            let file = file
                .await
                .map_err(|error| failure("orchestration_error", error.to_string()))?;
            meter::count(&meter::SECRET_REQUESTS, &[("status", "saved_pasted")]);
            let saved = json!({ "status": "saved", "file": file.to_string_lossy() });
            return Ok(output(NAME, &saved));
        }

        let key = format!("{run_id}:{}", request_id());
        let item = ids::join("turn-item:secret-request", &[thread.as_str(), &key]);
        let turn_item_id = TurnItemId::new(item).map_err(unavailable)?;
        let card = Card {
            secrets: Arc::clone(&secrets),
            namespace: grant.credential_id.clone(),
            key,
            asked: Asked {
                thread_id: thread.clone(),
                run_id,
                node_id,
                turn_item_id: turn_item_id.clone(),
                label: input.label,
                reason: input.reason.to_string(),
                url: input.url.map(|url| url.to_string()),
                placeholder: input.placeholder.map(|text| text.to_string()),
                delivery: to_file.then(Delivery::default),
                fields: input.fields.map(trimmed),
            },
        };

        let timeout = input.timeout_ms.map_or(DEFAULT_TIMEOUT_MS, |ms| ms as u64);
        let timeout = Duration::from_millis(timeout.min(MAX_TIMEOUT_MS));
        let mut open = Open(Some(card.clone()));
        if let Err(error) = card.record(SecretStatus::Pending).await {
            open.0 = None;
            return Err(error);
        }
        let clock = Arc::clone(&secrets.env.get().clock);
        let ended = clock::timeout(clock.as_ref(), timeout, card.wait()).await;
        if !matches!(ended, Some(Ok(_))) {
            card.close().await;
        }
        open.0 = None;

        let status = match ended.transpose()? {
            Some(Ended::Saved) => "saved",
            Some(Ended::Declined) => "declined",
            Some(Ended::Cancelled) => "cancelled",
            Some(Ended::CancelledInRun) => {
                clock.sleep(STEER_WAIT).await;
                "cancelled"
            }
            // Timed out, unless the answer came in just now.
            None => {
                let records = secrets.cards(&thread, false).await.ok();
                let found = records
                    .as_ref()
                    .and_then(|records| card_of(records, &turn_item_id));
                match found.map(|card| card.secret_status) {
                    Some(SecretStatus::Saved) => "saved",
                    Some(SecretStatus::Declined) => "declined",
                    _ => "timed_out",
                }
            }
        };
        meter::count(&meter::SECRET_REQUESTS, &[("status", status)]);
        if status != "saved" {
            return Ok(unsaved(status));
        }
        if to_file {
            let files = secrets.save_to_file(&thread, &turn_item_id).await;
            let files = files.map_err(|error| failure("orchestration_error", error.to_string()))?;
            let saved = match files {
                Files::One(file) => json!({ "status": status, "file": file.to_string_lossy() }),
                Files::Fields(files) => {
                    let files: Map<String, Value> = files
                        .into_iter()
                        .map(|(name, file)| (name, file.to_string_lossy().into()))
                        .collect();
                    json!({ "status": status, "files": files })
                }
            };
            return Ok(output(NAME, &saved));
        }
        let Some(reference) = secrets.saved_ref(&thread, &turn_item_id).await else {
            return Err(failure(
                "orchestration_error",
                "The user saved the secret, but it could not be read. Ask again with a new clientRequestId.",
            ));
        };
        Ok(output(
            NAME,
            &json!({ "status": status, "secretRef": reference }),
        ))
    }
}

#[async_trait]
impl Tool for RequestSecret {
    fn is_available(&self) -> bool {
        let secrets = self.secrets.get();
        secrets.is_some_and(|secrets| secrets.dispatcher.get().is_some())
    }

    async fn call(&self, mut call: ToolCall) -> Result<ToolOutput, ToolError> {
        let secrets = self
            .secrets
            .get()
            .ok_or_else(|| unavailable("no secrets"))?;
        let arguments = Value::Object(std::mem::take(&mut call.arguments));
        // A decoder's error may quote what it read, so it is not passed on.
        let input: Input = serde_json::from_value(arguments)
            .map_err(|_| unavailable("request_secret arguments do not decode"))?;
        self.services.acting_caller(&call.caller).await?;
        if !call.caller.may(McpCapability::Orchestration) {
            return Err(failure(
                "capability_denied",
                "This MCP credential does not grant orchestration capabilities.",
            ));
        }
        let secrets = Arc::clone(secrets);
        self.request(call, input, secrets).await
    }
}

//! The values of `request_secret` (`secrets/SecretRequests.ts`): what the user
//! answers on a card, kept under a one-use ref or in a file only its owner can
//! read. The thread and the database learn only how a card ended.
//!
//! No value goes into an error, a log line, an event or an answer here. A value
//! is read from its payload, held as a [`Secret`] and written to disk.

mod card;
#[cfg(test)]
mod tests;
mod vault;

use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use serde_json::Value;
use talia_app::{Need, RpcError, RpcRequest, ServerOptions, Want};
use talia_contracts::{
    OrchestrationV2SecretRequestDelivery as Delivery, OrchestrationV2SecretRequestField as Field,
    OrchestrationV2SecretRequestStatus as SecretStatus,
    OrchestrationV2TurnItemSecretRequest as SecretCard, SecretReference, TrimmedNonEmptyString,
};
use talia_contracts_rpc::{
    SecretRequestAnswerInput, SecretRequestAnswerInputAnswer as Given, SecretRequestError,
    SecretRequestFailureReason as Reason, SecretStorePastedInput,
};
use talia_kernel::{
    Dispatcher, Env, ReadError, Reads, RecordFilter, SecretReader, SecretRefs, read_secret,
};
use talia_model::{
    Command, CommandId, InternalCommand, NodeId, ProjectId, RecordField, RunId, RunStatus,
    ThreadId, ThreadRecords, TurnItem, TurnItemId,
};
use talia_prims::meter;
use talia_prims::{Random, js};
use talia_provider::Secret;
use tokio_util::sync::CancellationToken;

use self::vault::Vault;

pub(crate) use card::{COMMAND, Card};

/// A pasted value may be no longer (`SecretStorePastedInput`).
const PASTED_LIMIT: usize = 4096;
/// How often expired values and files are deleted.
const SWEEP_EVERY: Duration = Duration::from_secs(60 * 60);

/// What went wrong with a secret, in upstream's words.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
#[error("{}", message(*.reason, .provider.as_deref()))]
pub struct SecretError {
    pub reason: Reason,
    /// The secret provider a `reference_unreadable` answer named.
    pub provider: Option<String>,
}

impl From<Reason> for SecretError {
    fn from(reason: Reason) -> Self {
        Self {
            reason,
            provider: None,
        }
    }
}

impl SecretError {
    /// As the RPC sends it (`SecretRequestError`), without its cause.
    fn encoded(self) -> RpcError {
        let error = SecretRequestError {
            tag: Default::default(),
            reason: self.reason,
            provider: self.provider,
            cause: None,
        };
        match serde_json::to_value(error) {
            Ok(value) => RpcError::Fail(value),
            Err(error) => RpcError::Die(error.to_string()),
        }
    }
}

fn message(reason: Reason, provider: Option<&str>) -> String {
    if let (Reason::ReferenceUnreadable, Some(provider)) = (reason, provider) {
        return format!(
            "Could not read the secret from the secret provider \"{provider}\". Unlock it and try again, or enter the value."
        );
    }
    match reason {
        Reason::LoadFailed => "Could not load the secret request.",
        Reason::NotFound => "This secret request no longer exists.",
        Reason::AlreadyAnswered => "This secret request was already answered.",
        Reason::FieldsMismatch => {
            "This request asks for different values. Update the app and try again."
        }
        Reason::AgentStopped => "The agent that asked has stopped, so this secret can't be used.",
        Reason::StoreFailed => "Could not store the secret.",
        Reason::ReferenceUnreadable => "Could not read the secret from the secret provider.",
        Reason::RecordFailed => "Saved the secret, but could not update the request.",
        Reason::InvalidRef => "That secretRef is not valid.",
        Reason::ReadFailed => "Could not read the secret.",
        Reason::RefUnavailable => {
            "That secretRef was already used or does not exist. Ask the user again with request_secret."
        }
        Reason::RefExpired => "That secretRef expired. Ask the user again with request_secret.",
        Reason::ConsumeFailed => "Could not use that secretRef. Try again.",
        Reason::NotAFileRequest => {
            "The user did not save this secret for shell use. Ask again with request_secret and delivery: \"file\"."
        }
    }
    .to_owned()
}

/// What a card asks: everything of `secret_request.record` but its status.
#[derive(Clone, Debug)]
pub(crate) struct Asked {
    pub thread_id: ThreadId,
    pub run_id: RunId,
    pub node_id: NodeId,
    pub turn_item_id: TurnItemId,
    pub label: TrimmedNonEmptyString,
    pub reason: String,
    pub url: Option<String>,
    pub placeholder: Option<String>,
    pub delivery: Option<Delivery>,
    pub fields: Option<Vec<Field>>,
}

impl Asked {
    pub fn record(&self, command_id: CommandId, secret_status: SecretStatus) -> Command {
        InternalCommand::SecretRequestRecord {
            command_id,
            thread_id: self.thread_id.clone(),
            run_id: self.run_id.clone(),
            node_id: self.node_id.clone(),
            turn_item_id: self.turn_item_id.clone(),
            label: self.label.clone(),
            reason: self.reason.clone(),
            url: self.url.clone(),
            placeholder: self.placeholder.clone(),
            delivery: self.delivery,
            fields: self.fields.clone(),
            secret_status,
        }
        .into()
    }
}

/// What a saved `file` request wrote.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Files {
    One(PathBuf),
    /// By field name, in the card's order.
    Fields(Vec<(String, PathBuf)>),
}

/// The card with this id, if it is a secret request.
pub(crate) fn card_of<'a>(records: &'a ThreadRecords, id: &TurnItemId) -> Option<&'a SecretCard> {
    records.turn_items.iter().find_map(|item| match item {
        TurnItem::SecretRequest(card) if &card.id == id => Some(card.as_ref()),
        _ => None,
    })
}

fn fields_of(card: &SecretCard) -> Option<&[Field]> {
    card.fields.as_ref().and_then(|fields| fields.as_deref())
}

/// The names a card's values are stored under: its fields', or the one value.
fn names_of(card: &SecretCard) -> Vec<Option<String>> {
    match fields_of(card) {
        None => vec![None],
        Some(fields) => fields
            .iter()
            .map(|field| Some(field.name.to_string()))
            .collect(),
    }
}

/// The values of an answer, one per field, or `None` when they are not what
/// the card asks for.
fn answered(card: &SecretCard, given: &Given) -> Option<Vec<(Option<String>, Secret)>> {
    let secret = |text: &TrimmedNonEmptyString| Secret::new(text.to_string());
    let Some(fields) = fields_of(card) else {
        return match given {
            Given::Save(save) => Some(vec![(None, secret(&save.secret))]),
            _ => None,
        };
    };
    let Given::Save2(save) = given else {
        return None;
    };
    let mut entries = Vec::new();
    for field in fields {
        let name = field.name.to_string();
        match save.values.get(&name) {
            Some(value) => entries.push((Some(name), secret(value))),
            None if field.optional == Some(Some(true)) => {}
            None => return None,
        }
    }
    let exact = !entries.is_empty() && entries.len() == save.values.len();
    exact.then_some(entries)
}

pub(crate) fn is_over(status: RunStatus) -> bool {
    matches!(
        status,
        RunStatus::Completed
            | RunStatus::Failed
            | RunStatus::Cancelled
            | RunStatus::Interrupted
            | RunStatus::RolledBack
    )
}

/// What a pasted value's file is named after, beside the thread.
fn pasted_item(namespace: &str, key: &str) -> String {
    format!("pasted\0{namespace}\0{key}")
}

/// The secrets users give agents. Another part of the server takes a
/// `secretRef` with [`Secrets::consume`].
pub struct Secrets {
    pub(crate) env: Need<Env>,
    pub(crate) options: Need<ServerOptions>,
    pub(crate) reads: Need<dyn Reads>,
    pub(crate) dispatcher: Want<dyn Dispatcher>,
    pub(crate) reader: Want<dyn SecretReader>,
    pub(crate) random: Arc<dyn Random>,
    vault: OnceLock<Arc<Vault>>,
    /// One answer at a time: fields are stored one by one, so two racing
    /// answers could otherwise each keep some of their values on one card.
    answering: tokio::sync::Mutex<()>,
}

/// A scheduled task saved with a `secretRef` takes the value here.
#[async_trait::async_trait]
impl SecretRefs for Secrets {
    async fn consume_secret(&self, reference: &str, project: &ProjectId) -> Result<Secret, String> {
        self.consume(reference, project)
            .await
            .map_err(|error| error.to_string())
    }
}

impl Secrets {
    pub(crate) fn new(
        env: Need<Env>,
        options: Need<ServerOptions>,
        reads: Need<dyn Reads>,
        dispatcher: Want<dyn Dispatcher>,
        reader: Want<dyn SecretReader>,
        random: Arc<dyn Random>,
    ) -> Self {
        Self {
            env,
            options,
            reads,
            dispatcher,
            reader,
            random,
            vault: OnceLock::new(),
            answering: tokio::sync::Mutex::new(()),
        }
    }

    /// Runs file work off the async threads. It finishes even if the caller
    /// stops waiting.
    async fn blocking<T: Send + 'static>(
        &self,
        work: impl FnOnce(&Vault) -> Result<T, Reason> + Send + 'static,
    ) -> Result<T, Reason> {
        let vault = self.vault.get_or_init(|| {
            let state_dir = &self.options.get().state_dir;
            Arc::new(Vault::new(state_dir, Arc::clone(&self.random)))
        });
        let vault = Arc::clone(vault);
        let done = tokio::task::spawn_blocking(move || work(&vault)).await;
        done.unwrap_or(Err(Reason::StoreFailed))
    }

    pub(crate) fn now(&self) -> i64 {
        self.env.get().clock.now_millis()
    }

    /// The thread's secret cards, and its runs if `runs`.
    pub(crate) async fn cards(
        &self,
        thread: &ThreadId,
        runs: bool,
    ) -> Result<ThreadRecords, ReadError> {
        let fields: &[RecordField] = match runs {
            true => &[RecordField::Runs, RecordField::TurnItems],
            false => &[RecordField::TurnItems],
        };
        let filter = RecordFilter {
            turn_item_types: Some(vec!["secret_request"]),
            ..RecordFilter::default()
        };
        self.reads
            .get()
            .thread_records(thread, fields, filter)
            .await
    }

    /// Deletes every value stored for a card.
    async fn forget(&self, thread: &ThreadId, card: &SecretCard) -> Result<(), Reason> {
        let (thread, item) = (thread.to_string(), card.id.to_string());
        let names = names_of(card);
        self.blocking(move |vault| {
            let mut removed = true;
            for name in names {
                let reference = vault.reference(&thread, &item, name.as_deref())?;
                removed &= vault.remove(&reference);
            }
            removed.then_some(()).ok_or(Reason::StoreFailed)
        })
        .await
    }

    /// What the user did with a card (`secrets.answerRequest`).
    pub(crate) async fn answer(&self, input: SecretRequestAnswerInput) -> Result<(), SecretError> {
        let _one_at_a_time = self.answering.lock().await;
        let SecretRequestAnswerInput {
            thread_id,
            turn_item_id,
            answer,
        } = input;
        let records = self.cards(&thread_id, true).await.map_err(|error| {
            tracing::warn!(%error, "Could not load a secret request");
            Reason::LoadFailed
        })?;
        let card = card_of(&records, &turn_item_id).ok_or(Reason::NotFound)?;
        let (Some(run_id), Some(node_id)) = (card.run_id.clone(), card.node_id.clone()) else {
            return Err(Reason::NotFound.into());
        };
        if card.secret_status != SecretStatus::Pending {
            return Err(Reason::AlreadyAnswered.into());
        }
        let run = records.runs.iter().find(|run| run.id == run_id);
        if run.is_none_or(|run| is_over(run.status)) {
            return Err(Reason::AgentStopped.into());
        }

        let values = match &answer {
            Given::Decline(_) => None,
            Given::Reference(given) if fields_of(card).is_none() => {
                Some(vec![(None, self.read_reference(&given.reference).await?)])
            }
            given => Some(answered(card, given).ok_or(Reason::FieldsMismatch)?),
        };
        let saved = values.is_some();
        match values {
            None => self.forget(&thread_id, card).await?,
            Some(values) => {
                let (thread, item) = (thread_id.to_string(), turn_item_id.to_string());
                let project = records.thread.project_id.to_string();
                let now = self.now();
                let omitted: Vec<Option<String>> = names_of(card)
                    .into_iter()
                    .filter(|name| values.iter().all(|(given, _)| given != name))
                    .collect();
                let stored = self
                    .blocking(move |vault| {
                        // Stale values of an earlier failed try are replaced.
                        for (name, value) in &values {
                            let reference = vault.reference(&thread, &item, name.as_deref())?;
                            vault.put(&reference, &project, value, now)?;
                        }
                        for name in &omitted {
                            let reference = vault.reference(&thread, &item, name.as_deref())?;
                            if !vault.remove(&reference) {
                                return Err(Reason::StoreFailed);
                            }
                        }
                        Ok(())
                    })
                    .await;
                if let Err(reason) = stored {
                    let _ = self.forget(&thread_id, card).await;
                    return Err(reason.into());
                }
            }
        }

        let status = match saved {
            true => SecretStatus::Saved,
            false => SecretStatus::Declined,
        };
        let word = if saved { "saved" } else { "declined" };
        let command_id = CommandId::new(format!("secret-request:{turn_item_id}:{word}"));
        let asked = Asked {
            thread_id: thread_id.clone(),
            run_id,
            node_id,
            turn_item_id: turn_item_id.clone(),
            label: card.label.clone(),
            reason: card.reason.clone(),
            url: card.url.clone().flatten(),
            placeholder: card.placeholder.clone().flatten(),
            delivery: card.delivery.flatten(),
            fields: fields_of(card).map(<[Field]>::to_vec),
        };
        let recorded = match command_id {
            Ok(command_id) => self.dispatch(asked.record(command_id, status)).await,
            Err(error) => Err(error.to_string()),
        };
        if let Err(error) = recorded {
            tracing::warn!(%error, "Could not record the answer to a secret request");
            if saved {
                let _ = self.forget(&thread_id, card).await;
            }
            return Err(Reason::RecordFailed.into());
        }
        if !saved {
            return Ok(());
        }
        // The wait may have closed the card. Nobody gets the ref of a value
        // that was not recorded, so it goes.
        let after = self.cards(&thread_id, false).await;
        let after = after.map_err(|_| Reason::RecordFailed)?;
        let closed = card_of(&after, &turn_item_id)
            .is_some_and(|card| card.secret_status != SecretStatus::Saved);
        if closed {
            let _ = self.forget(&thread_id, card).await;
            return Err(Reason::AgentStopped.into());
        }
        Ok(())
    }

    /// `readReference`: the value a reference the user named holds. A failed
    /// read is held for the server's life, so this asks again: the user may
    /// have unlocked since.
    pub(crate) async fn read_reference(
        &self,
        reference: &SecretReference,
    ) -> Result<Secret, SecretError> {
        let reader = self.reader.get().map(|reader| &**reader);
        if let Some(reader) = reader {
            reader
                .invalidate(Some(std::slice::from_ref(reference)))
                .await;
        }
        let read = read_secret(reader, reference).await;
        read.map_err(|unread| SecretError {
            reason: Reason::ReferenceUnreadable,
            provider: Some(unread.provider),
        })
    }

    /// Runs a command of this server's own. The error is its message.
    pub(crate) async fn dispatch(&self, command: Command) -> Result<(), String> {
        let Some(dispatcher) = self.dispatcher.get() else {
            return Err("No orchestrator is running.".to_owned());
        };
        let sent = dispatcher.dispatch(command, Default::default()).await;
        sent.map(drop).map_err(|error| error.to_string())
    }

    /// The ref of a card's value, if it is still there.
    pub(crate) async fn saved_ref(&self, thread: &ThreadId, item: &TurnItemId) -> Option<String> {
        let (thread, item) = (thread.to_string(), item.to_string());
        let found = self.blocking(move |vault| {
            let reference = vault.reference(&thread, &item, None)?;
            Ok(vault.holds(&reference).then_some(reference))
        });
        found.await.ok().flatten()
    }

    /// Moves a saved `file` request's values to owner-only files, one per
    /// field.
    pub(crate) async fn save_to_file(
        &self,
        thread: &ThreadId,
        item: &TurnItemId,
    ) -> Result<Files, SecretError> {
        let records = self.cards(thread, false).await;
        let records = records.map_err(|_| Reason::LoadFailed)?;
        // Only a card that told the user the agent's commands can read the
        // value may write it out.
        let card = card_of(&records, item).filter(|card| {
            card.secret_status == SecretStatus::Saved && matches!(card.delivery, Some(Some(_)))
        });
        let card = card.ok_or(Reason::NotAFileRequest)?;
        let fields: Option<Vec<(String, bool)>> = fields_of(card).map(|fields| {
            let one = |field: &Field| (field.name.to_string(), field.optional == Some(Some(true)));
            fields.iter().map(one).collect()
        });
        let project: ProjectId = records.thread.project_id.clone();
        let (thread, item) = (thread.to_string(), item.to_string());
        let now = self.now();
        let written = self.blocking(move |vault| {
            let deliver = |name: Option<&str>| {
                let reference = vault.reference(&thread, &item, name)?;
                vault.deliver(&reference, project.as_ref(), now)
            };
            let Some(fields) = fields else {
                return deliver(None).map(Files::One);
            };
            let mut files = Vec::new();
            for (name, optional) in fields {
                match deliver(Some(&name)) {
                    Ok(file) => files.push((name, file)),
                    // An optional field the user left empty was never stored.
                    Err(Reason::RefUnavailable) if optional => {}
                    Err(reason) => return Err(reason),
                }
            }
            Ok(Files::Fields(files))
        });
        Ok(written.await?)
    }

    /// Writes a value the user pasted to an owner-only file. `namespace` is the
    /// provider session's, so two sessions' keys never share a file.
    pub(crate) async fn save_pasted(
        &self,
        thread: &str,
        namespace: &str,
        key: &str,
        value: Secret,
    ) -> Result<PathBuf, SecretError> {
        let thread = thread.to_owned();
        let item = pasted_item(namespace, key);
        let written = self.blocking(move |vault| {
            let reference = vault.reference(&thread, &item, None)?;
            vault.paste(&reference, &value)
        });
        Ok(written.await?)
    }

    /// The value of a `secretRef`, once, for a thread's project.
    pub async fn consume(
        &self,
        reference: &str,
        project: &ProjectId,
    ) -> Result<Secret, SecretError> {
        let (reference, project) = (reference.to_owned(), project.to_string());
        let now = self.now();
        let value = self.blocking(move |vault| vault.consume(&reference, &project, now));
        let value = value.await;
        let result = if value.is_ok() { "used" } else { "rejected" };
        meter::count(&meter::SECRET_REFS, &[("result", result)]);
        Ok(value?)
    }

    /// Deletes expired values and files, now and then every hour.
    pub(crate) async fn sweep_until(&self, stop: CancellationToken) {
        loop {
            let now = self.now();
            let swept = self.blocking(move |vault| {
                vault.sweep(now);
                Ok(())
            });
            if swept.await.is_err() {
                tracing::warn!("Could not sweep expired secrets");
            }
            let wait = self.env.get().clock.sleep(SWEEP_EVERY);
            tokio::select! {
                () = wait => {}
                () = stop.cancelled() => return,
            }
        }
    }
}

/// `secrets.answerRequest`. A payload that does not decode is never quoted: it
/// may hold the value.
pub(crate) async fn answer_rpc(
    secrets: Arc<Secrets>,
    request: RpcRequest,
) -> Result<Value, RpcError> {
    let input = serde_json::from_value::<SecretRequestAnswerInput>(request.payload);
    let input = input.map_err(|_| RpcError::Die("Invalid secret request answer.".to_owned()))?;
    // Runs to its end if the client leaves, so no value is left unrecorded.
    let done = tokio::spawn(async move { secrets.answer(input).await }).await;
    match done {
        Ok(Ok(())) => Ok(Value::Null),
        Ok(Err(error)) => Err(error.encoded()),
        Err(_) => Err(RpcError::Die(
            "The secret request answer failed.".to_owned(),
        )),
    }
}

/// `secrets.storePasted`.
pub(crate) async fn pasted_rpc(
    secrets: Arc<Secrets>,
    request: RpcRequest,
) -> Result<Value, RpcError> {
    let invalid = || RpcError::Die("Invalid pasted secret.".to_owned());
    let input = serde_json::from_value::<SecretStorePastedInput>(request.payload);
    let (thread, value) = match input.map_err(|_| invalid())? {
        SecretStorePastedInput::Variant0(input) => {
            if js::utf16_len(input.value.as_str()) > PASTED_LIMIT {
                return Err(invalid());
            }
            (input.thread_id, Secret::new(input.value.to_string()))
        }
        // Read before anything is written: a locked provider can wait on an
        // unlock prompt.
        SecretStorePastedInput::Variant1(input) => {
            let value = secrets.read_reference(&input.reference).await;
            (input.thread_id, value.map_err(SecretError::encoded)?)
        }
    };
    let key = secrets.env.get().uuids.v4();
    let thread = thread.to_string();
    let file = secrets.save_pasted(&thread, "composer", &key, value).await;
    let file = file.map_err(SecretError::encoded)?;
    Ok(serde_json::json!({ "file": file.to_string_lossy() }))
}

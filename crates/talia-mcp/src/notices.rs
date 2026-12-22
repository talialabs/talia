//! The card that asks a thread's user to sign in to an MCP server
//! (`McpSignInNotices.ts`). The agent's own client never sees a server behind
//! the gateway, so only this server can ask.

use std::sync::Arc;

use async_trait::async_trait;
use talia_app::{Need, Want};
use talia_contracts::{
    OrchestrationV2TurnItemStatus as ItemStatus, OrchestrationV2TurnItemSystemNotice as Card,
    OrchestrationV2TurnItemSystemNoticeMcpSignIn as SignIn,
};
use talia_kernel::{
    CommandHandler, Decide, DispatchError, DispatchOptions, Dispatcher, Reads, RecordFilter,
    SettingsReader, cause,
};
use talia_model::{
    Command, CommandId, EventBody, EventDraft, InternalCommand, RecordField, RunStatus, ThreadId,
    TurnItem, derive,
};

pub(crate) const COMMAND: &str = "mcp_sign_in.notice.record";

fn kind(requested: bool) -> &'static str {
    match requested {
        true => "requested-sign-in",
        false => "sign-in",
    }
}

pub(crate) struct Notices {
    pub(crate) reads: Need<dyn Reads>,
    pub(crate) settings: Want<dyn SettingsReader>,
    pub(crate) dispatcher: Want<dyn Dispatcher>,
}

impl Notices {
    /// Shows the thread a Sign in card for the server, once per run, and never
    /// for a server whose card the user turned off. `requested` marks the
    /// sign-in that finishes a server an agent just added, which always shows.
    pub(crate) async fn announce(&self, thread_id: &ThreadId, server: &str, requested: bool) {
        let dismissed = |settings: &Arc<dyn SettingsReader>| {
            let settings = settings.current();
            (settings.dismissed_mcp_sign_ins.iter()).any(|name| name == server)
        };
        if !requested && self.settings.get().is_some_and(dismissed) {
            return;
        }
        let Some(dispatcher) = self.dispatcher.get() else {
            return;
        };
        let fields = [RecordField::Runs];
        let reads = self.reads.get();
        let records = reads.thread_records(thread_id, &fields, RecordFilter::default());
        let records = match records.await {
            Ok(records) => records,
            Err(error) => {
                tracing::warn!(%thread_id, %error, "could not ask a thread for an MCP sign-in");
                return;
            }
        };
        let run = records.runs.iter().rev().find(|run| {
            matches!(run.status, RunStatus::Running | RunStatus::Waiting)
                && run.provider_thread_id.is_some()
        });
        let Some(run) = run else {
            return;
        };
        let id = format!(
            "command:mcp-gateway:{}:{}:{server}",
            kind(requested),
            run.id
        );
        let Ok(command_id) = CommandId::new(id) else {
            return;
        };
        let command = InternalCommand::McpSignInNoticeRecord {
            command_id,
            thread_id: thread_id.clone(),
            run_id: run.id.clone(),
            server: server.to_owned(),
            requested,
        };
        let command = Command::Internal(Box::new(command));
        let done = dispatcher.dispatch(command, DispatchOptions::default());
        if let Err(error) = done.await {
            tracing::warn!(%thread_id, %error, "could not ask a thread for an MCP sign-in");
        }
    }
}

pub(crate) struct Record;

#[async_trait]
impl CommandHandler for Record {
    async fn decide(&self, cx: &mut Decide<'_>, command: &Command) -> Result<(), DispatchError> {
        let record = match command {
            Command::Internal(internal) => internal.as_ref(),
            _ => return Err(cx.reject(command, "Not a sign-in notice.")),
        };
        let InternalCommand::McpSignInNoticeRecord {
            thread_id,
            run_id,
            server,
            requested,
            ..
        } = record
        else {
            return Err(cx.reject(command, "Not a sign-in notice."));
        };
        let wanted = [RecordField::Runs];
        let records = cx
            .records(thread_id, &wanted, RecordFilter::default())
            .await?;
        let Some(run) = records.runs.iter().find(|run| &run.id == run_id) else {
            return Err(cx.fail(command, cause(format!("Run {run_id} was not found."))));
        };
        let now = cx.now();
        let signal = format!("mcp-gateway-{}:{server}", kind(*requested));
        let (title, message) = match requested {
            true => (
                format!("Sign in to {server}"),
                format!("Sign in to {server} to finish setting it up."),
            ),
            false => (
                format!("MCP server {server} needs a sign-in"),
                format!("Sign in to {server} in T3 Code for the agent to use it."),
            ),
        };
        let card = Card {
            deferred_work: None,
            tool_non_execution_kind: None,
            tool_surface: None,
            tool_icon: None,
            tool_source: None,
            id: derive::run_signal_turn_item(&run.id, &signal),
            thread_id: thread_id.clone(),
            run_id: Some(run.id.clone()),
            node_id: run.root_node_id.clone(),
            provider_thread_id: run.provider_thread_id.clone(),
            provider_turn_id: None,
            native_item_ref: None,
            parent_item_id: None,
            // The log gives it its place, after the items of the run.
            ordinal: 0,
            status: ItemStatus::Completed,
            title: Some(title),
            started_at: Some(now),
            completed_at: Some(now),
            updated_at: now,
            r#type: Default::default(),
            message,
            level: None,
            mcp_sign_in: Some(Some(SignIn {
                server: server.clone(),
                requested: requested.then(Default::default),
            })),
        };
        let body = EventBody::TurnItemUpdated(Box::new(TurnItem::SystemNotice(Box::new(card))));
        let mut draft = EventDraft::new(thread_id.clone(), now, body)
            .run(run.id.clone())
            .instance(run.provider_instance_id.clone());
        if let Some(node) = &run.root_node_id {
            draft = draft.node(node.clone());
        }
        cx.emit(draft);
        Ok(())
    }
}

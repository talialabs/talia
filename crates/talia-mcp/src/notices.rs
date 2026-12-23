//! The card that asks a thread's user to sign in to an MCP server
//! (`McpSignInNotices.ts`). The agent's own client never sees a server behind
//! the gateway, so only this server can ask.

use std::sync::Arc;

use talia_app::{Need, Want};
use talia_contracts::{
    OrchestrationV2TurnItemStatus as ItemStatus, OrchestrationV2TurnItemSystemNotice as Card,
    OrchestrationV2TurnItemSystemNoticeMcpSignIn as SignIn,
};
use talia_kernel::{Env, EventSink, Reads, RecordFilter, SettingsReader, Write};
use talia_model::{EventBody, EventDraft, RecordField, RunStatus, ThreadId, TurnItem, derive};

pub(crate) struct Notices {
    pub(crate) reads: Need<dyn Reads>,
    pub(crate) settings: Want<dyn SettingsReader>,
    pub(crate) sink: Want<dyn EventSink>,
    pub(crate) env: Need<Env>,
}

impl Notices {
    /// Shows the thread a Sign in card for the server, once per run, and never
    /// for a server whose card the user turned off. `requested` marks the
    /// sign-in that finishes a server an agent just added, which always shows.
    ///
    /// The card is written as upstream writes it, past the commands: a second
    /// call in the same run writes the same item again.
    pub(crate) async fn announce(&self, thread_id: &ThreadId, server: &str, requested: bool) {
        let dismissed = |settings: &Arc<dyn SettingsReader>| {
            let settings = settings.current();
            (settings.dismissed_mcp_sign_ins.iter()).any(|name| name == server)
        };
        if !requested && self.settings.get().is_some_and(dismissed) {
            return;
        }
        let Some(sink) = self.sink.get() else {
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
        let env = self.env.get();
        let now = env.now();
        let kind = if requested {
            "requested-sign-in"
        } else {
            "sign-in"
        };
        let signal = format!("mcp-gateway-{kind}:{server}");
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
                server: server.to_owned(),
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
        let write = Write {
            events: vec![draft.with_id(env.event_id())],
            ..Write::default()
        };
        if let Err(error) = sink.write(write).await {
            tracing::warn!(%thread_id, %error, "could not ask a thread for an MCP sign-in");
        }
    }
}

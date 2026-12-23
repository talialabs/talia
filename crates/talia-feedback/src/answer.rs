//! `agentFeedback.answerRequest` (`FeedbackStore.ts`, `answer`).

use serde_json::json;
use talia_app::{Need, RpcError};
use talia_contracts::{
    AgentFeedbackPreview, AgentFeedbackRequestStatus as Status, AgentFeedbackTrace,
    OrchestrationV2TurnItemFeedbackRequest as Card,
    ServerSettingsFullWireAgentFeedbackMode as Mode,
};
use talia_contracts_rpc::{
    AgentFeedbackAnswerInput, AgentFeedbackAnswerInputAnswer as Answer,
    AgentFeedbackRequestErrorReason as Reason,
};
use talia_kernel::{Dispatcher, Env, Reads, RecordFilter, SettingsReader};
use talia_model::{Command, CommandId, InternalCommand, NodeId, RecordField, RunId, TurnItem};
use talia_store::Store;
use talia_store::rusqlite::{OptionalExtension as _, params};

/// What the id of a report's card starts with; the rest is the report's id.
const CARD_PREFIX: &str = "turn-item:feedback-request:";

/// Why an answer was not taken. The log has the cause; no answer names it.
#[derive(Clone, Copy, Debug, thiserror::Error)]
#[error("agent feedback request: {}", .0.as_str())]
pub(crate) struct Refused(Reason);

impl Refused {
    pub fn rpc(self) -> RpcError {
        RpcError::Fail(json!({ "_tag": "AgentFeedbackRequestError", "reason": self.0 }))
    }

    fn logged(reason: Reason, error: impl std::fmt::Display) -> Self {
        tracing::warn!(%error, reason = reason.as_str(), "Could not answer a feedback report");
        Self(reason)
    }

    fn record(error: impl std::fmt::Display) -> Self {
        Self::logged(Reason::RecordFailed, error)
    }
}

pub(crate) struct Reports {
    pub env: Need<Env>,
    pub store: Need<Store>,
    pub reads: Need<dyn Reads>,
    pub dispatcher: Need<dyn Dispatcher>,
    pub settings: Need<dyn SettingsReader>,
    /// One answer at a time, from the look at the card to its end, so that no
    /// other answer settles it differently in between.
    pub answering: tokio::sync::Mutex<()>,
    pub offered: bool,
}

/// An open card of this thread.
struct Open {
    card: Card,
    report: String,
    run: RunId,
    node: NodeId,
}

/// A report whose card was not settled: a crash or a failed record.
struct Stored {
    sent: bool,
    trace: Option<String>,
}

impl Reports {
    async fn find(&self, input: &AgentFeedbackAnswerInput) -> Result<Open, Refused> {
        let filter = RecordFilter {
            turn_item_types: Some(vec!["feedback_request"]),
            ..RecordFilter::default()
        };
        let wanted = [RecordField::TurnItems];
        let records = self
            .reads
            .get()
            .thread_records(&input.thread_id, &wanted, filter);
        let records = records.await;
        let records = records.map_err(|error| Refused::logged(Reason::LoadFailed, error))?;
        let card = records.turn_items.into_iter().find_map(|item| match item {
            TurnItem::FeedbackRequest(card) if card.id == input.turn_item_id => Some(*card),
            _ => None,
        });
        // A fork lists the cards it inherited; only the thread that asked
        // answers one.
        let card = card.filter(|card| card.thread_id == input.thread_id);
        let open = card.and_then(|card| {
            Some(Open {
                report: card.id.as_str().strip_prefix(CARD_PREFIX)?.to_owned(),
                run: card.run_id.clone()?,
                node: card.node_id.clone()?,
                card,
            })
        });
        let open = open.ok_or(Refused(Reason::NotFound))?;
        match open.card.feedback_status {
            Status::Pending => Ok(open),
            _ => Err(Refused(Reason::AlreadyAnswered)),
        }
    }

    /// Ends the card with the trace that was sent. It keeps nothing else of the
    /// conversation.
    async fn settle(
        &self,
        open: &Open,
        status: Status,
        trace: Option<AgentFeedbackTrace>,
    ) -> Result<(), Refused> {
        let id = format!("feedback-request:{}:{}", open.report, status.as_str());
        let command = InternalCommand::FeedbackRequestRecord {
            command_id: CommandId::new(id).map_err(Refused::record)?,
            thread_id: open.card.thread_id.clone(),
            run_id: open.run.clone(),
            node_id: open.node.clone(),
            turn_item_id: open.card.id.clone(),
            preview: AgentFeedbackPreview {
                trace,
                ..open.card.preview.clone()
            },
            conversation_trace: None,
            feedback_status: status,
        };
        let dispatcher = self.dispatcher.get();
        let done = dispatcher.dispatch(Command::from(command), Default::default());
        done.await.map(drop).map_err(Refused::record)
    }

    /// The report as an earlier answer left it, for a card that still waits.
    async fn stored(&self, open: &Open) -> Result<Option<Stored>, Refused> {
        let (item, report) = (open.card.id.to_string(), open.report.clone());
        let found = self.store.get().read(move |conn| {
            let waiting = "SELECT 1 FROM orchestration_v2_projection_turn_items
                           WHERE turn_item_id = ?1 AND status = 'waiting'";
            if !conn.prepare_cached(waiting)?.exists([item])? {
                return Ok(None);
            }
            let stored = "SELECT sent, trace FROM agent_feedback WHERE id = ?1";
            let stored = conn.query_row(stored, [report], |row| {
                Ok(Stored {
                    sent: row.get::<_, i64>(0)? == 1,
                    trace: row.get(1)?,
                })
            });
            Ok::<_, talia_store::Error>(Some(stored.optional()?))
        });
        let found = found.await.map_err(Refused::record)?;
        found.ok_or(Refused(Reason::AlreadyAnswered))
    }

    /// Keeps an approved report. Nobody gets it, so it is not marked as sent;
    /// upstream marks it so until telemetry refuses it.
    async fn keep(&self, open: &Open, trace: Option<&AgentFeedbackTrace>) -> Result<(), Refused> {
        let trace = trace.map(talia_json::to_string).transpose();
        let trace = trace.map_err(Refused::record)?;
        let AgentFeedbackPreview {
            kind,
            subject,
            expected,
            actual,
            workaround,
            trace: _,
        } = open.card.preview.clone();
        let (report, thread) = (open.report.clone(), open.card.thread_id.to_string());
        let (run, now) = (open.run.to_string(), self.env.get().now().to_string());
        let written = self.store.get().write(move |tx| {
            tx.execute(
                "INSERT INTO agent_feedback (id, thread_id, run_id, created_at, kind, subject,
                   expected, actual, workaround, user_requested, trace, source, error_code, sent)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 1, ?10, 'mcp', NULL, 0)",
                params![
                    report,
                    thread,
                    run,
                    now,
                    kind.as_str(),
                    subject,
                    expected,
                    actual,
                    workaround,
                    trace
                ],
            )?;
            Ok::<_, talia_store::Error>(())
        });
        written.await.map_err(Refused::record)
    }

    pub async fn answer(&self, input: AgentFeedbackAnswerInput) -> Result<(), Refused> {
        let mut open = self.find(&input).await?;
        let outline = open.card.preview.trace.clone();
        let _one_at_a_time = self.answering.lock().await;
        if let Some(stored) = self.stored(&open).await? {
            if !stored.sent {
                return self.settle(&open, Status::Cancelled, outline).await;
            }
            // A report not known to be refused reads as sent.
            let trace = stored.trace.as_deref().map(serde_json::from_str);
            let trace = trace.transpose().map_err(Refused::record)?;
            return self.settle(&open, Status::Sent, trace).await;
        }
        if input.answer == Answer::Decline {
            return self.settle(&open, Status::Declined, outline).await;
        }
        // The mode can change while a card waits. While feedback is not offered
        // nobody can change it either, and what a card shows is kept.
        if self.offered && self.settings.get().current().agent_feedback.mode == Mode::Off {
            self.settle(&open, Status::Cancelled, outline).await?;
            return Err(Refused(Reason::FeedbackOff));
        }
        let conversation = match input.include_conversation {
            Some(true) => open.card.conversation_trace.take(),
            _ => None,
        };
        let trace = conversation.or_else(|| outline.clone());
        self.keep(&open, trace.as_ref()).await?;
        self.settle(&open, Status::Cancelled, outline).await
    }
}

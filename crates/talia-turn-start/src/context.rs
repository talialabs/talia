//! The text of a turn: the user's words and the server's notes ahead of them
//! (`ProviderTurnStartService.ts:1868-2025`).

use std::sync::Arc;

use talia_contracts::{
    OrchestrationV2Actor as Actor, OrchestrationV2RunAttemptReason as Reason,
    OrchestrationV2TurnItemAssistantMessagePhase as Phase, OrchestrationV2TurnItemStatus,
    OrchestrationV2TurnItemUserMessage as UserMessageItem,
    OrchestrationV2UserMessageInputIntent as Intent,
};
use talia_kernel::RecordFilter;
use talia_model::*;
use talia_provider::SessionRuntime;
use talia_rules::{PromptMessage, Sender, message_reference, with_message_sender_note};

use crate::starter::{Halt, Start};
use crate::{notes, prompt, records};

/// What the user and others say in a turn.
pub(crate) struct Words {
    pub text: String,
    pub attachments: Vec<ChatAttachment>,
    pub carried_steers: Vec<MessageId>,
}

impl Start {
    /// The words of the turn. A message of another thread can be one line that
    /// says where to read it, and after a restart for a steer the messages that
    /// the turn before did not read go ahead (`restartSteerPrompt`).
    pub async fn words(
        &self,
        message: &Message,
        follow_up: &Run,
        session: &Arc<dyn SessionRuntime>,
        manual: bool,
    ) -> Result<Words, Halt> {
        let features = session.features();
        let mut attempts = self.records().attempts.iter();
        let opens_thread = follow_up.ordinal == 1
            && !attempts.any(|attempt| {
                attempt.run_id == follow_up.id && attempt.reason == Reason::SteeringRestart
            });
        let refers = features.prefers_message_references;
        let reference = PromptMessage::Message(message);
        let reference = { refers.then(|| message_reference(reference, opens_thread)) }.flatten();
        let is_command = |message: &Message| {
            prompt::is_slash_command(message) || prompt::is_provider_command(message)
        };
        let carries = features.restart_steer_receipts
            && !manual
            && (reference.is_some() || !is_command(message));
        let steers = match carries {
            true => self.unread_steers(message).await?,
            false => Vec::new(),
        };

        let text = reference.as_ref().unwrap_or(&message.text);
        let text = prompt::with_records(text, message.context.as_ref());
        let text = with_message_sender_note(Sender::of_message(message), &text);
        let steered = steers.iter().map(|steer| {
            let reference = PromptMessage::Item(steer);
            let reference = { refers.then(|| message_reference(reference, false)) }.flatten();
            let text = reference.as_ref().unwrap_or(&steer.text);
            let text = prompt::with_records(text, steer.context.as_ref());
            let text = with_message_sender_note(Sender::of_item(steer), &text).into_owned();
            (steer.created_by, text)
        });
        let parts = steered.chain([(message.created_by, text.into_owned())]);
        let (mut texts, mut before) = (Vec::new(), None);
        for (by, text) in parts {
            texts.push(match (before, by) {
                (Some(Actor::Agent), Actor::User) => format!("User message:\n{text}"),
                _ => text,
            });
            before = Some(by);
        }
        let files = { steers.iter() }.flat_map(|steer| &steer.attachments);
        if let Some(reference) = reference {
            let _ = self.reference.set((message.id.clone(), reference));
        }
        Ok(Words {
            text: self.with_schema(texts.join("\n\n"), message, session),
            attachments: files.chain(&message.attachments).cloned().collect(),
            carried_steers: steers.iter().map(|it| it.message_id.clone()).collect(),
        })
    }

    /// Read after the interrupted turn has settled, so that what it said late of
    /// a message counts.
    async fn unread_steers(&self, message: &Message) -> Result<Vec<UserMessageItem>, Halt> {
        let attempt = &self.starting.attempt;
        let mut attempts = self.records().attempts.iter();
        if attempt.reason != Reason::SteeringRestart
            || !attempts.any(|previous| {
                previous.run_id == attempt.run_id
                    && previous.attempt_ordinal + 1 == attempt.attempt_ordinal
                    && previous.provider_instance_id == attempt.provider_instance_id
                    && previous.provider_thread_id == attempt.provider_thread_id
            })
        {
            return Ok(Vec::new());
        }
        let filter = RecordFilter {
            turn_item_types: Some(vec!["user_message"]),
            turn_item_statuses: Some(vec!["pending"]),
            turn_item_run_ids: Some(vec![Some(attempt.run_id.clone())]),
            ..RecordFilter::default()
        };
        let items = self.read(&[RecordField::TurnItems], filter).await?;
        let steers = items.turn_items.into_iter().filter_map(|item| match item {
            TurnItem::UserMessage(item) => Some(*item),
            _ => None,
        });
        let mut steers: Vec<UserMessageItem> = steers
            .filter(|item| {
                item.provider_thread_id.as_ref() == Some(&attempt.provider_thread_id)
                    && item.message_id != message.id
                    && item.text_omitted.is_none()
                    && !prompt::is_slash_command_text(&item.text)
                    && matches!(
                        item.input_intent,
                        Intent::Steer | Intent::PromotedQueuedToSteer
                    )
            })
            .collect();
        steers.sort_by_key(|item| item.ordinal);
        Ok(steers)
    }

    /// `text` with what a program expects back.
    fn with_schema(
        &self,
        text: String,
        message: &Message,
        session: &Arc<dyn SessionRuntime>,
    ) -> String {
        let turns = &session.provider_session().capabilities.turns;
        let goals = matches!(session.driver().as_str(), "codex" | "claudeAgent")
            || turns.supports_native_goals.flatten() == Some(true);
        let schema = self.run().output_schema.as_ref().and_then(Option::as_ref);
        match schema {
            Some(schema)
                if !(goals && prompt::is_goal_command(message))
                    && !prompt::is_provider_command(message) =>
            {
                format!("{text}\n\n{}", prompt::output_instructions(schema))
            }
            _ => text,
        }
    }

    /// The notes that go ahead of the user's words (1912-2025).
    pub async fn context_for_agent(
        &self,
        message: &Message,
        unsent: Option<&Run>,
        resume: bool,
        restarted: bool,
    ) -> Result<String, Halt> {
        let (records, run) = (self.records(), self.run());
        let thread = &self.provider_thread.id;
        let scheduled = if resume || restarted {
            String::new()
        } else {
            self.scheduled_answer(message, unsent.unwrap_or(run))
                .await?
        };
        let mut parts = Vec::new();
        if !self.commands.contains(&run.user_message_id) {
            if notes::cut_by_server(records, run) {
                parts.push(notes::SERVER_FAILURE_INTERRUPT.to_owned());
            }
            let cancelled = notes::pending_cancelled_work(records, run, thread, &self.commands);
            if !cancelled.is_empty() {
                parts.push(notes::restart_cancelled(&cancelled));
            }
            parts.extend(self.stopped_tasks().await?);
            let watches = notes::pending_stopped_watches(records, thread, &self.commands);
            if !watches.is_empty() {
                parts.push(notes::stopped_watches(&watches));
            }
        }
        parts.push(scheduled);
        parts.retain(|part| !part.is_empty());
        Ok(parts.join("\n\n"))
    }

    /// Delegated tasks that a Stop ended. A read that fails fails the start: a
    /// turn without the note would count as having told the agent.
    async fn stopped_tasks(&self) -> Result<Option<String>, Halt> {
        let thread = &self.provider_thread.id;
        let stopped = notes::stopped_runs(&self.records().runs, thread);
        if stopped.is_empty() {
            return Ok(None);
        }
        let filter = RecordFilter {
            subagent_run_ids: Some(stopped),
            subagent_statuses: Some(vec!["interrupted"]),
            ..RecordFilter::default()
        };
        let tasks = self
            .read(&[RecordField::Subagents], filter)
            .await?
            .subagents;
        let mut pending =
            notes::pending_stopped_tasks(self.records(), thread, &tasks, &self.commands);
        // An omitted run may have told the agent already.
        if !pending.is_empty() && self.context.omitted_completed_runs {
            let fields = [
                RecordField::Runs,
                RecordField::Attempts,
                RecordField::ProviderTurns,
            ];
            let all = self.read(&fields, RecordFilter::default()).await?;
            pending = notes::pending_stopped_tasks(&all, thread, &tasks, &self.commands);
        }
        Ok((!pending.is_empty()).then(|| notes::stopped_tasks(&pending)))
    }

    /// The answer of a scheduled side session that the user may be replying to
    /// (1912-1976). The agent's own conversation does not have it.
    async fn scheduled_answer(&self, message: &Message, follow_up: &Run) -> Result<String, Halt> {
        let (records, run) = (self.records(), self.run());
        let fresh = |run: &Run| run.fresh_context.flatten() == Some(true);
        let delivered = records::delivered_attempts(&records.provider_turns);
        let reached = |run: &Run| {
            let mut attempts = records.attempts.iter();
            attempts.any(|attempt| attempt.run_id == run.id && delivered.contains(&attempt.id))
        };
        let own = &self.provider_thread.id;
        // Messages that never reached the agent do not separate the two.
        let mut first = follow_up;
        let mut earlier = records.runs.iter().rev();
        let mut earlier = earlier
            .by_ref()
            .filter(|run| run.ordinal < follow_up.ordinal);
        let mut previous = earlier.next();
        while let Some(run) = previous.filter(|run| {
            run.ordinal + 1 == first.ordinal
                && run.status == RunStatus::Failed
                && !fresh(run)
                && run.provider_thread_id.as_ref() == Some(own)
                && !reached(run)
        }) {
            first = run;
            previous = earlier.next();
        }
        let Some(previous) = previous.filter(|previous| {
            fresh(previous)
                && previous.ordinal + 1 == first.ordinal
                && previous.status == RunStatus::Completed
                && previous.provider_thread_id.as_ref() != Some(own)
                && previous
                    .completed_at
                    .is_some_and(|at| at <= first.requested_at)
        }) else {
            return Ok(String::new());
        };
        if fresh(run) || fresh(follow_up) || !may_reply(message) {
            return Ok(String::new());
        }
        let filter = RecordFilter {
            turn_item_run_ids: Some(vec![Some(previous.id.clone())]),
            turn_item_types: Some(vec!["user_message", "assistant_message"]),
            ..RecordFilter::default()
        };
        let items = self
            .read(&[RecordField::TurnItems], filter)
            .await?
            .turn_items;
        let original = if first.id == follow_up.id {
            Some(message.clone())
        } else {
            let filter = RecordFilter {
                message_ids: Some(vec![first.user_message_id.clone()]),
                ..RecordFilter::default()
            };
            let stored = self.read(&[RecordField::Messages], filter).await?.messages;
            let mut stored = stored.into_iter();
            stored.find(|message| message.id == first.user_message_id)
        };
        if !original.is_some_and(|original| may_reply(&original))
            || !records::is_scheduled_fresh_run(previous, &items)
        {
            return Ok(String::new());
        }
        let answer = items.iter().rev().find_map(|item| match item {
            TurnItem::AssistantMessage(item)
                if item.provider_thread_id == previous.provider_thread_id
                    && item.run_id.as_ref() == Some(&previous.id) =>
            {
                Some(item)
            }
            _ => None,
        });
        let answer = answer.filter(|answer| {
            let phase = answer.phase.as_ref().and_then(Option::as_ref);
            answer.status == OrchestrationV2TurnItemStatus::Completed
                && !answer.streaming
                && !matches!(phase, Some(Phase::Commentary | Phase::PartialAnswer))
        });
        Ok(answer.map_or_else(String::new, |answer| {
            prompt::scheduled_response(&answer.text)
        }))
    }
}

/// Whether the message can be an answer to what a schedule said.
fn may_reply(message: &Message) -> bool {
    let context = message.context.as_ref().and_then(Option::as_ref);
    // A quoted answer already says what the message is about.
    let quotes = context.is_some_and(|context| {
        let json = serde_json::to_value(context).unwrap_or_default();
        let records = json["records"].as_array();
        records.is_some_and(|records| records.iter().any(|record| record["kind"] == "response"))
    });
    message.created_by == talia_contracts::OrchestrationV2Actor::User
        && message.scheduled_task_id.clone().flatten().is_none()
        && message.notification.clone().flatten().is_none()
        && !quotes
        && !prompt::is_slash_command(message)
}

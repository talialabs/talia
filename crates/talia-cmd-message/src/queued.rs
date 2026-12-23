//! What a person does with a message that waits in the queue
//! (`Orchestrator.ts:14078-14775`, `19078-19211`).

use std::sync::Arc;

use async_trait::async_trait;
use talia_kernel::{CommandHandler, Decide, DispatchError, OrchestrationRegistry};
use talia_model::{ClientCommand, Command, Message, Run, RunId, RunStatus, ThreadRecords};

use crate::Services;
use crate::refuse::{failed, unbuilt, value};

mod cancel;
mod edit;
mod promote;
mod reorder;
mod resume;

/// The handler of the commands on a queued message.
pub struct QueuedMessages {
    services: Services,
}

impl QueuedMessages {
    pub const COMMANDS: &[&'static str] = &[
        "queued-message.promote-to-steer",
        "queued-run.cancel",
        "queued-run.edit",
        "queued-run.reorder",
        "queued-run.start",
        "queue.resume",
    ];

    pub fn new(services: Services) -> Self {
        Self { services }
    }

    pub(crate) fn register(services: Services, app: &mut talia_app::Registry) {
        let handler = Arc::new(Self::new(services));
        for kind in Self::COMMANDS {
            app.command(kind, handler.clone());
        }
    }
}

#[async_trait]
impl CommandHandler for QueuedMessages {
    async fn decide(&self, cx: &mut Decide<'_>, command: &Command) -> Result<(), DispatchError> {
        let services = &self.services;
        if let Command::Client(client) = command {
            match client.as_ref() {
                ClientCommand::QueuedMessagePromoteToSteer(promote) => {
                    return promote::run(services, cx, command, promote).await;
                }
                ClientCommand::QueuedRunCancel(cancel) => {
                    return cancel::run(services, cx, command, cancel).await;
                }
                ClientCommand::QueuedRunEdit(edit) => {
                    return edit::run(services, cx, command, edit).await;
                }
                ClientCommand::QueuedRunReorder(reorder) => {
                    return reorder::run(cx, command, reorder).await;
                }
                ClientCommand::QueuedRunStart(start) => {
                    return resume::run(services, cx, command, Some(&start.run_id)).await;
                }
                ClientCommand::QueueResume(_) => {
                    return resume::run(services, cx, command, None).await;
                }
                _ => {}
            }
        }
        Err(unbuilt(cx, command, command.kind()))
    }
}

fn find<'a>(records: &'a ThreadRecords, run_id: &RunId) -> Option<&'a Run> {
    records.runs.iter().find(|run| run.id == *run_id)
}

/// The run, or upstream's sentence that it does not wait any more. `name` is how
/// the sentence calls it.
fn queued<'a>(
    cx: &Decide<'_>,
    command: &Command,
    records: &'a ThreadRecords,
    run_id: &RunId,
    name: &str,
) -> Result<&'a Run, DispatchError> {
    let run = find(records, run_id).filter(|run| run.status == RunStatus::Queued);
    run.ok_or_else(|| failed(cx, command, format!("{name} {run_id} is not queued.")))
}

fn message_of<'a>(records: &'a ThreadRecords, run: &Run) -> Option<&'a Message> {
    let mut messages = records.messages.iter();
    messages.find(|message| message.id == run.user_message_id)
}

/// The server wrote it, about finished work.
fn is_automatic(message: &Message) -> bool {
    value(&message.delegated_completion).is_some() || value(&message.notification).is_some()
}

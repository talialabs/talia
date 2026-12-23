//! Stop and answers: `thread.stop` (`16957-17091`), `run.interrupt` (`Orchestrator.ts:16265-16746`, and the
//! delegation part of its `case`, `19031-19049`), `subagent.stop`
//! (`16146-16263`), what the server sends itself once it has asked an agent to
//! stop (`15949-16145`), and the commands on runtime requests (`13506-14076`).
//!
//! See `docs/design/as-built/talia-cmd-control.md`.

use std::sync::Arc;

use async_trait::async_trait;
use talia_agent_scope::AgentScopes;
use talia_app::{EnvironmentCapabilities, Feature, Registry, Want};
use talia_kernel::{
    CommandHandler, Decide, DelegationHooks, DispatchError, Dispatcher, EffectRequest, Env,
    OrchestrationRegistry, Reads, RecordFilter, Sessions, SettingsReader, ThreadForceStop,
    ThreadShells,
};
use talia_model::{ClientCommand, Command, InternalCommand, RecordField};

mod background;
mod force_stop;
mod hold;
mod interrupt;
mod orphans;
mod respond;
mod settle;
mod stopped;
mod subagent;
mod support;
mod thread_stop;

pub use force_stop::{ForceStop, ForceStopError};
use respond::Answer;
use support::value;

/// What these commands ask other crates for.
#[derive(Clone)]
pub struct Services {
    /// Live agent processes. Without it every run is one whose process is gone.
    pub sessions: Want<dyn Sessions>,
    /// Without it no thread has delegated tasks.
    pub delegation: Want<dyn DelegationHooks>,
    /// Without it no provider is disabled.
    pub settings: Want<dyn SettingsReader>,
}

/// The handler of the control commands.
pub struct Control {
    services: Services,
}

impl Control {
    pub fn new(services: Services) -> Self {
        Self { services }
    }

    async fn interrupt(
        &self,
        cx: &mut Decide<'_>,
        command: &Command,
        interrupt: &talia_contracts::OrchestrationV2CommandRunInterrupt,
        settled_is_fine: bool,
    ) -> Result<(), DispatchError> {
        interrupt::run_interrupt(&self.services, cx, command, interrupt, settled_is_fine).await?;
        if value(&interrupt.hold_queue) == Some(&true) {
            cancel_orphans_or_leave_them(cx, command).await;
            let reason = value(&interrupt.reason).cloned();
            cx.effect(
                command,
                "delegated-tasks.stop",
                EffectRequest::DelegatedTasksStop { reason },
            );
        }
        Ok(())
    }
}

#[async_trait]
impl CommandHandler for Control {
    async fn decide(&self, cx: &mut Decide<'_>, command: &Command) -> Result<(), DispatchError> {
        let services = &self.services;
        match command {
            Command::Client(client) => match client.as_ref() {
                ClientCommand::RunInterrupt(interrupt) => {
                    self.interrupt(cx, command, interrupt, false).await
                }
                ClientCommand::SubagentStop(sent) => subagent::stop(cx, command, sent).await,
                ClientCommand::ThreadStop(sent) => {
                    thread_stop::stop(services, cx, command, sent).await
                }
                ClientCommand::RuntimeRequestRespond(sent) => {
                    let answer = Answer {
                        decision: value(&sent.decision).copied(),
                        feedback: value(&sent.feedback).map(String::as_str),
                        answers: value(&sent.answers),
                        model_selection: value(&sent.model_selection),
                        attachments: value(&sent.attachments_by_question_id),
                        created_by: value(&sent.created_by).copied(),
                        creation_source: value(&sent.creation_source).copied(),
                    };
                    respond::respond(services, cx, command, &sent.request_id, answer).await
                }
                ClientCommand::ThreadUserInputDismiss(sent) => {
                    respond::dismiss(services, cx, command, &sent.request_id).await
                }
                _ => Err(unbuilt(cx, command)),
            },
            Command::InterruptEvenIfSettled(interrupt) => {
                self.interrupt(cx, command, interrupt, true).await
            }
            Command::Internal(internal) => match internal.as_ref() {
                InternalCommand::ThreadBackgroundWorkSettle {
                    provider_thread_id,
                    provider_turn_id,
                    reason,
                    subagent,
                    ..
                } => {
                    stopped::settle(
                        services,
                        cx,
                        command,
                        provider_thread_id,
                        provider_turn_id,
                        reason.as_deref(),
                        subagent.as_ref(),
                    )
                    .await
                }
                InternalCommand::ThreadInterruptUnresponsive {
                    provider_turn_id, ..
                } => stopped::unresponsive(cx, command, provider_turn_id).await,
                InternalCommand::RuntimeRequestDeliveryFail { request_id, .. } => {
                    respond::delivery_failed(cx, command, request_id).await
                }
                _ => Err(unbuilt(cx, command)),
            },
        }
    }
}

/// Stop must still commit when a child cannot be read, so what a failed repair
/// planned is dropped.
async fn cancel_orphans_or_leave_them(cx: &mut Decide<'_>, command: &Command) {
    let planned = cx.plan.events.len();
    let repair = async {
        let filter = RecordFilter {
            turn_item_types: Some(vec!["subagent"]),
            turn_item_statuses: Some(vec!["pending", "running", "waiting"]),
            ..RecordFilter::default()
        };
        let fields = [RecordField::Subagents, RecordField::TurnItems];
        let thread_id = command.thread_id();
        let records = cx.records(thread_id, &fields, filter).await?;
        let (subagents, items) = (&records.subagents, &records.turn_items);
        orphans::cancel_idle_orphans(cx, command, subagents, items).await
    };
    let repaired: Result<(), DispatchError> = repair.await;
    if let Err(error) = repaired {
        cx.plan.events.truncate(planned);
        let thread_id = command.thread_id();
        tracing::warn!(%thread_id, %error, "Stop could not cancel orphaned delegated follow-ups");
    }
}

/// A command this handler was not registered for.
fn unbuilt(cx: &Decide<'_>, command: &Command) -> DispatchError {
    let why = format!("{} is not available on this server yet", command.kind());
    cx.reject(command, why)
}

pub struct CmdControl;

impl Feature for CmdControl {
    fn name(&self) -> &'static str {
        "cmd-control"
    }

    fn register(&self, app: &mut Registry) {
        let services = Services {
            sessions: app.wants::<dyn Sessions>(),
            delegation: app.wants::<dyn DelegationHooks>(),
            settings: app.wants::<dyn SettingsReader>(),
        };
        let control = Arc::new(Control::new(services));
        for kind in [
            "run.interrupt",
            "subagent.stop",
            "thread.stop",
            "thread.background-work.settle",
            "thread.interrupt.unresponsive",
            "runtime-request.respond",
            "thread.user-input.dismiss",
            "runtime-request.delivery.fail",
        ] {
            app.command(kind, control.clone());
        }
        let force_stop = ForceStop {
            env: app.needs::<Env>(),
            reads: app.needs::<dyn Reads>(),
            dispatcher: app.needs::<dyn Dispatcher>(),
            sessions: app.wants::<dyn Sessions>(),
            shells: app.wants::<dyn ThreadShells>(),
            scopes: app.wants::<AgentScopes>(),
        };
        app.provides::<dyn ThreadForceStop>(Arc::new(force_stop.clone()));
        app.unary("orchestration.forceStopThread", move |request| {
            force_stop.clone().answer(request)
        });
        app.slot::<EnvironmentCapabilities>().announce(&[
            "threadStop",
            "threadForceStop",
            "questionAttachments",
        ]);
    }
}

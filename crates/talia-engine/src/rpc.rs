//! `orchestration.dispatchCommand` (`ws.ts:3190-3258`).

use std::sync::Arc;

use serde_json::{Value, json};
use talia_app::{RpcError, RpcRequest, Want};
use talia_contracts::OrchestrationV2Actor as Actor;
use talia_contracts::OrchestrationV2CreationSource as CreationSource;
use talia_kernel::{
    CommandGate, CommandIntake, DispatchError, DispatchOptions, Dispatched, Dispatcher,
};
use talia_model::{ClientCommand, Command};

use crate::dispatch::Engine;
use crate::{policy, text};

pub const DISPATCH_COMMAND: &str = "orchestration.dispatchCommand";

#[derive(Clone)]
pub struct DispatchCommand {
    pub engine: Arc<Engine>,
    pub gate: Arc<dyn CommandGate>,
    pub intake: Want<dyn CommandIntake>,
}

impl DispatchCommand {
    pub async fn call(&self, request: RpcRequest) -> Result<Value, RpcError> {
        let command: ClientCommand = serde_json::from_value(request.payload)
            .map_err(|error| RpcError::Die(error.to_string()))?;
        let command = from_user(command);
        let known = Command::from(command.clone());
        let fail = |error: &(dyn std::error::Error + 'static)| {
            RpcError::Fail(text::wire(known.command_id(), known.kind(), error))
        };
        let _turn = match self.gate.enter().await {
            Ok(turn) => turn,
            Err(closed) => return Err(fail(closed.as_ref())),
        };
        let _place = self.engine.arrive(&known).await;
        let done = match self.intake.get() {
            Some(intake) => intake.dispatch(command, &request.session).await,
            None => {
                let options = DispatchOptions {
                    can_remember_project_approval: request.session.has_scope("settings:write"),
                    ..DispatchOptions::default()
                };
                self.dispatch(command.into(), options).await
            }
        };
        match done {
            Ok(done) => Ok(json!({ "sequence": done.sequence })),
            // Upstream passes this one on as it is.
            Err(error @ DispatchError::ProvidersManageRequired) => Err(RpcError::Fail(json!({
                "_tag": "EnvironmentAuthorizationError",
                "message": error.to_string(),
                "requiredScope": "orchestration:operate",
                "requiredPermission": "providers:manage",
            }))),
            Err(error) => Err(fail(&error)),
        }
    }

    async fn dispatch(
        &self,
        command: Command,
        options: DispatchOptions,
    ) -> Result<Dispatched, DispatchError> {
        if policy::has_pending_upload(&command) {
            let why = "Uploaded files are not available on this server yet";
            return Err(DispatchError::rejected(&command, why));
        }
        self.engine.dispatch(command, options).await
    }
}

/// `withCreationProvenance`: a command from a client is the user's, and the
/// fields only the server fills when it launches a thread are dropped.
fn from_user(mut command: ClientCommand) -> ClientCommand {
    // The fields are required where upstream's fallback `web` would apply, except
    // for an answer.
    match &mut command {
        ClientCommand::ThreadCreate(create) => {
            create.created_by = Actor::User;
            create.link_origin = None;
            create.delegated_from = None;
            create.initial_message = None;
            create.review_pull_request = None;
            create.workflow_run = None;
        }
        ClientCommand::MessageDispatch(message) => message.created_by = Actor::User,
        ClientCommand::RuntimeRequestRespond(answer) => {
            answer.created_by = Some(Some(Actor::User));
            let source = policy::set(&answer.creation_source).copied();
            answer.creation_source = Some(Some(source.unwrap_or(CreationSource::Web)));
        }
        ClientCommand::ThreadFork(fork) => fork.created_by = Actor::User,
        ClientCommand::ThreadMergeBack(merge) => merge.created_by = Actor::User,
        ClientCommand::DelegatedTaskRequest(task) => task.created_by = Actor::User,
        _ => {}
    }
    command
}

//! The methods, as `ws.ts` answers them.

use async_trait::async_trait;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use talia_app::{ClientSession, Registry, RpcError, RpcRequest, RpcSink, Streaming};
use talia_contracts::lit;
use talia_contracts_rpc::{
    VcsRefreshStatusPayload, VcsRefreshStatusResponseVariant1, VcsStatusInput,
    VcsStatusSubscriptionInput, WorktreeSetupCancelInput, WorktreeSetupCancelResult,
    WorktreeSetupSubscribeInput,
};

use crate::error::Result;
use crate::feature::{Services, Shared};
use crate::tasks::Commands;

fn die(error: impl std::fmt::Display) -> RpcError {
    RpcError::Die(error.to_string())
}

fn decode<T: DeserializeOwned>(payload: Value) -> Result<T, RpcError> {
    serde_json::from_value(payload).map_err(die)
}

pub(crate) fn encode(value: impl Serialize) -> Result<Value, RpcError> {
    serde_json::to_value(value).map_err(die)
}

impl Services {
    async fn refresh_status(&self, input: VcsRefreshStatusPayload) -> Result<Value, RpcError> {
        let local_only = input.local_only.flatten() == Some(true);
        let status = self
            .broadcaster
            .refresh_status(&input.cwd, local_only)
            .await?;
        if input.omit_result.flatten() == Some(true) {
            return encode(VcsRefreshStatusResponseVariant1 {
                omitted: lit::True,
                refs_digest: status.refs_digest,
            });
        }
        encode(status)
    }

    async fn refresh_branch(&self, input: VcsStatusInput) -> Result<Value, RpcError> {
        self.broadcaster.refresh_branch_status(&input.cwd).await?;
        Ok(Value::Null)
    }
}

impl Services {
    async fn cancel_setup(&self, input: WorktreeSetupCancelInput) -> Result<Value, RpcError> {
        let cancelled = self.setups.cancel(&input.thread_id).await;
        encode(WorktreeSetupCancelResult { cancelled })
    }
}

/// A method that runs to its end even if the client leaves.
macro_rules! unary {
    ($app:expr, $services:expr, $method:literal, $handler:ident) => {{
        let services = $services.clone();
        $app.unary($method, move |request: RpcRequest| {
            let services = services.clone();
            async move {
                let input = decode(request.payload)?;
                tokio::spawn(async move { services.get().$handler(input).await })
                    .await
                    .map_err(die)?
            }
        });
    }};
}

/// `projectCommandsForScopes`: a project's layout command is its owner's code,
/// so a worktree call has it run only for a session that may run commands here
/// already.
fn commands_for(session: &ClientSession) -> Commands {
    let may = ["orchestration:operate", "terminal:operate"];
    if may.iter().any(|scope| session.has_scope(scope)) {
        Commands::Permitted
    } else {
        Commands::RequestNotPermitted
    }
}

/// [`unary`] for a method that may run a project's commands.
macro_rules! unary_with_commands {
    ($app:expr, $services:expr, $method:literal, $handler:ident) => {{
        let services = $services.clone();
        $app.unary($method, move |request: RpcRequest| {
            let services = services.clone();
            async move {
                let commands = commands_for(&request.session);
                let input = decode(request.payload)?;
                tokio::spawn(async move { services.get().$handler(input, commands).await })
                    .await
                    .map_err(die)?
            }
        });
    }};
}

struct SubscribeStatus(Shared);

#[async_trait]
impl Streaming for SubscribeStatus {
    async fn run(&self, request: RpcRequest, sink: &mut dyn RpcSink) -> Result<(), RpcError> {
        let input: VcsStatusSubscriptionInput = decode(request.payload)?;
        let left = request.cancelled;
        tokio::select! {
            done = self.0.get().broadcaster.stream_status(&input, sink) => done,
            () = left.cancelled() => Ok(()),
        }
    }
}

struct SubscribeBranch(Shared);

#[async_trait]
impl Streaming for SubscribeBranch {
    async fn run(&self, request: RpcRequest, sink: &mut dyn RpcSink) -> Result<(), RpcError> {
        let input: VcsStatusInput = decode(request.payload)?;
        let left = request.cancelled;
        tokio::select! {
            done = self.0.get().broadcaster.stream_branch(&input.cwd, sink) => done,
            () = left.cancelled() => Ok(()),
        }
    }
}

struct SubscribeSetup(Shared);

#[async_trait]
impl Streaming for SubscribeSetup {
    async fn run(&self, request: RpcRequest, sink: &mut dyn RpcSink) -> Result<(), RpcError> {
        let input: WorktreeSetupSubscribeInput = decode(request.payload)?;
        let left = request.cancelled;
        tokio::select! {
            done = self.0.get().setups.stream(&input, sink) => done,
            () = left.cancelled() => Ok(()),
        }
    }
}

pub(crate) fn register(app: &mut Registry, services: &Shared) {
    app.stream("subscribeVcsStatus", SubscribeStatus(services.clone()));
    app.stream("subscribeVcsBranch", SubscribeBranch(services.clone()));
    app.stream("subscribeWorktreeSetup", SubscribeSetup(services.clone()));
    unary!(app, services, "worktreeSetup.cancel", cancel_setup);
    unary!(app, services, "vcs.refreshStatus", refresh_status);
    unary!(app, services, "vcs.refreshBranch", refresh_branch);
    unary!(app, services, "vcs.listRefs", list_refs);
    unary!(app, services, "vcs.pull", pull);
    unary!(app, services, "vcs.createRef", create_ref);
    unary!(app, services, "vcs.switchRef", switch_ref);
    unary!(app, services, "vcs.init", init);
    unary_with_commands!(app, services, "vcs.createWorktree", create_worktree);
    unary_with_commands!(app, services, "vcs.removeWorktree", remove_worktree);
    unary!(app, services, "workspace.listFolders", list_folders);
    unary!(app, services, "workspace.taskFolder", task_folder);
    unary!(
        app,
        services,
        "workspace.addTaskFolderRepository",
        add_task_folder_repository
    );
    unary!(app, services, "workspace.layoutCommands", layout_commands);
    unary!(
        app,
        services,
        "workspace.approveLayoutCommands",
        approve_layout_commands
    );
    unary!(app, services, "workspace.scanFolders", scan_folders);
    unary!(
        app,
        services,
        "orchestration.getWorktreeThreadIds",
        worktree_thread_ids
    );
}

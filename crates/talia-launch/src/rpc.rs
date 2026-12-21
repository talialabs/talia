//! `orchestration.launchThread` (`ws.ts:3770-3934`).

use serde_json::Value;
use talia_app::{RpcError, RpcRequest, Want};
use talia_contracts::OrchestrationV2ThreadLaunchInput;
use talia_kernel::CommandGate;

use crate::launch::Launcher;

pub(crate) async fn launch_thread(
    launcher: Launcher,
    gate: Want<dyn CommandGate>,
    request: RpcRequest,
) -> Result<Value, RpcError> {
    let input: OrchestrationV2ThreadLaunchInput = serde_json::from_value(request.payload)
        .map_err(|error| RpcError::Die(format!("Invalid launch request: {error}")))?;
    let _pass = match gate.get() {
        Some(gate) => Some(
            gate.enter()
                .await
                .map_err(|error| RpcError::Die(error.to_string()))?,
        ),
        None => None,
    };
    let command_id = input.command_id.clone();
    let project_id = input.project_id.clone();
    launcher
        .launch(input)
        .await
        .map_err(|error| RpcError::Fail(error.wire(&command_id, &project_id)))
}

//! `orchestration.getNativeChildWork` (`NativeChildWorkQuery.ts`): what the
//! helpers of a subagent did, where only the provider's own records tell. Those
//! read are Antigravity's, which are not read yet; every other provider runs a
//! subagent as a thread of its own, so the answer is that there are none.

use std::sync::Arc;

use serde_json::{Value, json};
use talia_app::{RpcError, RpcRequest};
use talia_kernel::Reads;
use talia_model::ThreadId;

use crate::SqlReads;

pub(crate) async fn work(reads: Arc<SqlReads>, request: RpcRequest) -> Result<Value, RpcError> {
    let asked = request.payload.get("threadId").and_then(Value::as_str);
    let Some(asked) = asked else {
        return Err(RpcError::Die("threadId is missing".to_owned()));
    };
    let thread_id = ThreadId::new(asked).map_err(|error| RpcError::Die(error.to_string()))?;
    let (name, cause) = match reads.find_thread(&thread_id).await {
        Ok(Some(_)) => return Ok(json!({ "children": [] })),
        Ok(None) => (
            "ProjectionStoreThreadNotFoundError",
            format!("No orchestration projection exists for thread {asked}."),
        ),
        Err(error) => ("ProjectionStoreReadError", error.to_string()),
    };
    Err(RpcError::Fail(json!({
        "_tag": "OrchestrationV2GetNativeChildWorkError",
        "threadId": asked,
        "cause": {
            "name": "OrchestratorProjectionError",
            "message": format!("Failed to load orchestration projection for thread {asked}."),
            "cause": {"name": name, "message": cause},
        },
    })))
}

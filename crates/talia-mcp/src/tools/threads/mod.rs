//! The thread tools (`OrchestratorMcpService`).

mod item;
pub(super) mod links;
mod list;
mod read;
mod rows;

use std::sync::Arc;

use async_trait::async_trait;
use talia_app::Registry;

use super::access::{self, Services};
pub(super) use super::output;
use crate::tool::{Tool, ToolCall, ToolError, ToolOutput, add_tool};

/// `THREAD_RESULT_MAX_BYTES`: what one read or list may answer with.
pub(super) const MAX_RESULT_BYTES: usize = 30_000;

#[derive(Clone, Copy)]
enum Kind {
    List,
    Read,
}

struct ThreadTool {
    services: Arc<Services>,
    kind: Kind,
}

#[async_trait]
impl Tool for ThreadTool {
    fn is_available(&self) -> bool {
        self.services.reads.get().is_some()
    }

    async fn call(&self, call: ToolCall) -> Result<ToolOutput, ToolError> {
        let services = &self.services;
        let arguments = &call.arguments;
        match self.kind {
            Kind::List => services.list_threads(&call.caller, arguments).await,
            Kind::Read => services.read_thread(&call.caller, arguments).await,
        }
    }
}

pub(super) fn register(app: &mut Registry, services: &Arc<Services>) {
    for (name, kind) in [
        ("t3_thread_list", Kind::List),
        ("t3_thread_read", Kind::Read),
    ] {
        let services = Arc::clone(services);
        add_tool(app, name, ThreadTool { services, kind });
    }
}

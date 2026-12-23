//! The thread tools (`OrchestratorMcpService`).

mod attachments;
mod configure;
mod create;
mod force_stop;
mod group;
mod grouping;
mod interrupt;
mod item;
mod launch;
pub(super) mod links;
mod list;
mod notice;
mod organize;
mod queue;
mod read;
mod rows;
mod search;
mod send;
mod submit;
mod transfer;
mod update;
mod wait;
mod workflow_stop;

pub(super) use configure::{current, refuse_agent_mode};
pub(super) use grouping::SpawnGroups;
pub(super) use launch::{started_modes, step_down};
pub(super) use notice::Launched;
pub(super) use queue::cut;
pub(super) use wait::wait_timeout;

use std::sync::Arc;

use async_trait::async_trait;
use talia_app::{Registry, Want};
use talia_kernel::DelegatedTasks;

use super::access::{self, Services};
pub(super) use super::output;
use super::routed::{Check, add_launch, add_routed};
use crate::tool::{Tool, ToolCall, ToolError, ToolOutput, add_tool};

/// `THREAD_RESULT_MAX_BYTES`: what one read or list may answer with.
pub(super) const MAX_RESULT_BYTES: usize = 30_000;

#[derive(Clone, Copy)]
enum Kind {
    List,
    Read,
    Send,
    Wait,
    Organize,
    Attach,
}

struct ThreadTool {
    services: Arc<Services>,
    kind: Kind,
    /// What a wait for delegated work asks.
    delegated: Want<dyn DelegatedTasks>,
}

#[async_trait]
impl Tool for ThreadTool {
    fn is_available(&self) -> bool {
        let services = &self.services;
        let writes = matches!(self.kind, Kind::Send | Kind::Organize | Kind::Attach);
        services.reads.get().is_some() && (!writes || services.dispatcher.get().is_some())
    }

    async fn call(&self, call: ToolCall) -> Result<ToolOutput, ToolError> {
        let services = &self.services;
        let arguments = &call.arguments;
        match self.kind {
            Kind::List => services.list_threads(&call.caller, arguments).await,
            Kind::Read => services.read_thread(&call.caller, arguments).await,
            Kind::Send => services.send_to_thread(&call.caller, arguments).await,
            Kind::Wait => {
                let delegated = self.delegated.get();
                let caller = &call.caller;
                services.wait_for_thread(caller, arguments, delegated).await
            }
            Kind::Organize => services.organize_thread(&call.caller, arguments).await,
            Kind::Attach => services.send_attachments(&call.caller, arguments).await,
        }
    }
}

pub(super) fn register(app: &mut Registry, services: &Arc<Services>) {
    for (name, kind, check) in [
        ("t3_thread_list", Kind::List, Check::Reads),
        ("t3_thread_read", Kind::Read, Check::Reads),
        ("t3_thread_send", Kind::Send, Check::Writes),
        ("t3_thread_wait", Kind::Wait, Check::Reads),
        ("t3_thread_organize", Kind::Organize, Check::Writes),
        ("t3_thread_send_attachments", Kind::Attach, Check::Writes),
    ] {
        let delegated = app.wants();
        let tool = ThreadTool {
            services: Arc::clone(services),
            kind,
            delegated,
        };
        add_routed(app, services, name, check, tool);
    }
    let groups = grouping::SpawnGroups::new(Arc::clone(services));
    let launch = launch::Launch {
        services: Arc::clone(services),
        groups: Arc::clone(&groups),
        launches: app.wants(),
        delegated: app.wants(),
        modes: app.wants(),
        scratch: app.wants(),
        accounts: app.wants(),
    };
    add_launch(app, services, Arc::clone(&groups), launch);
    let create = create::CreateThreads {
        services: Arc::clone(services),
        delegated: app.wants(),
        groups,
    };
    add_tool(app, "create_threads", create);
    let group = group::Group {
        services: Arc::clone(services),
    };
    add_routed(app, services, "t3_thread_group", Check::Writes, group);
    let configure = configure::Configure {
        services: Arc::clone(services),
        providers: app.wants(),
    };
    add_routed(
        app,
        services,
        "t3_thread_configure",
        Check::WritesIf(|it| it.contains_key("modelSelection")),
        configure,
    );
    let search = search::Search {
        services: Arc::clone(services),
        search: app.wants(),
    };
    add_routed(app, services, "t3_thread_search", Check::Reads, search);
    let update = update::Update {
        services: Arc::clone(services),
    };
    add_routed(app, services, "t3_thread_update", Check::Writes, update);
    let submit = submit::Submit {
        services: Arc::clone(services),
    };
    add_tool(app, "t3_submit_output", submit);
    let interrupt = interrupt::Interrupt {
        services: Arc::clone(services),
        delegated: app.wants(),
    };
    add_routed(
        app,
        services,
        "t3_thread_interrupt",
        Check::Writes,
        interrupt,
    );
    let force = force_stop::ForceStop {
        services: Arc::clone(services),
        stops: app.wants(),
    };
    add_routed(app, services, "t3_thread_force_stop", Check::Writes, force);
    let stop = workflow_stop::WorkflowStop {
        services: Arc::clone(services),
        workflows: app.wants(),
    };
    add_routed(app, services, "t3_workflow_stop", Check::Writes, stop);
    let queue = queue::Queue {
        services: Arc::clone(services),
    };
    add_routed(
        app,
        services,
        "t3_queue",
        Check::WritesIf(queue::writes),
        queue,
    );
    let transfer = transfer::Transfer {
        services: Arc::clone(services),
    };
    add_routed(
        app,
        services,
        "t3_thread_transfer",
        Check::WritesIf(transfer::writes),
        transfer,
    );
}

//! The tools of a move to a linked environment: what an agent asks of its own
//! thread (`toolkits/thread`), and the receiving half that only arrives over a
//! link (`toolkits/project`, `toolkits/attachment`). The move itself is
//! `talia-handoff`'s.

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::{Registry, Want};
use talia_contracts::ModelSelection;
use talia_kernel::{InstanceModes, ProviderSnapshots, ServerLaunches, ThreadImport, ThreadMoves};
use talia_model::RuntimeMode;

use super::access::{Services, unavailable};
use super::output;
use super::routed::refused;
use super::threads::{current, refuse_agent_mode, started_modes, step_down};
use crate::tool::{Tool, ToolCall, ToolError, ToolOutput, add_open_tool};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Which {
    Handoff,
    Import,
    Prepare,
    Discard,
}

struct Handoff {
    services: Arc<Services>,
    moves: Want<dyn ThreadMoves>,
    modes: Want<dyn InstanceModes>,
    providers: Want<dyn ProviderSnapshots>,
    launches: Want<dyn ServerLaunches>,
    which: Which,
}

pub(super) fn register(app: &mut Registry, services: &Arc<Services>) {
    for (name, which) in [
        ("t3_thread_handoff", Which::Handoff),
        ("t3_thread_import", Which::Import),
        ("t3_attachment_prepare_upload", Which::Prepare),
        ("t3_attachment_discard", Which::Discard),
    ] {
        let tool = Handoff {
            services: Arc::clone(services),
            moves: app.wants(),
            modes: app.wants(),
            providers: app.wants(),
            launches: app.wants(),
            which,
        };
        add_open_tool(app, name, tool);
    }
}

impl Handoff {
    fn moves(&self) -> Result<&Arc<dyn ThreadMoves>, ToolError> {
        let moves = self.moves.get();
        moves.ok_or_else(|| unavailable("no thread moves"))
    }

    async fn propose(&self, call: &ToolCall) -> Result<ToolOutput, ToolError> {
        // Whether the caller may act comes first, then whether it has a thread.
        self.services.acting_caller(&call.caller).await?;
        let Ok(grant) = call.caller.agent() else {
            return Err(ToolError::orchestrator(
                "invalid_request",
                "Only an agent running in a T3 thread can ask to move it.",
            ));
        };
        let proposed = self
            .moves()?
            .propose(&grant.thread_id, &grant.instance_id, &call.arguments)
            .await
            .map_err(refused)?;
        Ok(output("t3_thread_handoff", &proposed))
    }

    async fn import(&self, call: &ToolCall) -> Result<ToolOutput, ToolError> {
        // The receiving half of a move, which only arrives over a link.
        if call.caller.link().is_none() {
            return Err(ToolError::orchestrator(
                "capability_denied",
                "Only a linked environment moving a thread here can import one.",
            ));
        }
        let calling = self.services.acting_caller(&call.caller).await?;
        let (runtime, interaction) = started_modes(&calling, &call.arguments)?;
        // The agent's own mode is held to what the new thread is shown in.
        let asked: RuntimeMode = serde_json::from_value(json!(runtime)).map_err(unavailable)?;
        let mut arguments = call.arguments.clone();
        let selection = arguments.get("modelSelection").cloned();
        let selection: ModelSelection = serde_json::from_value(selection.unwrap_or_default())
            .map_err(|error| {
                let why = format!("Invalid modelSelection: {error}");
                ToolError::orchestrator("invalid_request", why)
            })?;
        self.project_worktree(&mut arguments).await?;
        let cwd = self.started_in(&arguments).await?;
        let cwd = cwd.as_deref();
        let mut providers = current(&self.providers);
        let picks = selection
            .options
            .as_ref()
            .is_some_and(|it| !it.0.is_empty());
        // What the folder itself offers, if nothing has looked yet.
        if asked != RuntimeMode::FullAccess
            && picks
            && let Some(cwd) = cwd
            && !providers.iter().any(|provider| {
                let mut folders = provider.workspace_snapshots.iter().flatten();
                provider.instance_id == selection.instance_id
                    && folders.any(|folder| folder.cwd.as_str() == cwd)
            })
            && let Some(service) = self.providers.get()
        {
            providers = service.refresh_folder(&selection.instance_id, cwd).await;
        }
        refuse_agent_mode(&providers, cwd, asked, None, &selection)?;
        // A mode this provider does not offer steps down, so the thread shows
        // what it runs in.
        let supported = match self.modes.get() {
            Some(modes) => modes.supported_runtime_modes(&selection.instance_id).await,
            None => Vec::new(),
        };
        let runtime = step_down(runtime, &supported)?;
        let interaction = serde_json::from_value(json!(interaction)).map_err(unavailable)?;
        let imported = self
            .moves()?
            .import(ThreadImport {
                arguments,
                runtime_mode: runtime,
                interaction_mode: interaction,
                link_origin: calling.link_origin().unwrap_or(Value::Null),
                upload_owner: call.caller.namespace().to_owned(),
                thread_groups: call.caller.thread_groups,
            })
            .await
            .map_err(refused)?;
        Ok(output("t3_thread_import", &imported))
    }

    /// The folder the imported thread will run in, as far as it is known yet.
    async fn started_in(
        &self,
        arguments: &serde_json::Map<String, Value>,
    ) -> Result<Option<String>, ToolError> {
        if let Some(path) = arguments.get("worktreePath").and_then(Value::as_str) {
            return Ok(Some(path.to_owned()));
        }
        let project = arguments.get("projectId").and_then(Value::as_str);
        let listed = match self.services.projects.get() {
            Some(projects) => projects.list().await.map_err(unavailable)?,
            None => Vec::new(),
        };
        let mut listed = listed.into_iter();
        let found = listed.find(|it| Some(it.id.as_str()) == project);
        Ok(found.map(|it| it.workspace_root.to_string()))
    }

    /// A named worktree has to be one of the project's (`projectWorktreePath`).
    async fn project_worktree(
        &self,
        arguments: &mut serde_json::Map<String, Value>,
    ) -> Result<(), ToolError> {
        if arguments.contains_key("bundle") {
            return Ok(());
        }
        let Some(path) = arguments.get("worktreePath").and_then(Value::as_str) else {
            return Ok(());
        };
        let project = arguments.get("projectId").and_then(Value::as_str);
        let listed = match self.services.projects.get() {
            Some(projects) => projects.list().await.map_err(unavailable)?,
            None => Vec::new(),
        };
        let found = listed
            .into_iter()
            .find(|it| Some(it.id.as_str()) == project);
        // Without a project the import is refused for that.
        let Some(found) = found else {
            return Ok(());
        };
        let launches = self.launches.get();
        let launches = launches.ok_or_else(|| unavailable("no launches"))?;
        let registered = launches
            .registered_worktree(found.workspace_root.as_str(), path)
            .await;
        let registered = registered.ok_or_else(|| {
            ToolError::orchestrator(
                "invalid_request",
                "worktreePath must be one of the project's git worktrees. t3_worktree_list shows them.",
            )
        })?;
        arguments.insert("worktreePath".into(), json!(registered));
        Ok(())
    }

    /// Uploads of an agent are its thread's; those of a link, the link's.
    fn owner(call: &ToolCall) -> String {
        let thread = call.caller.thread_id().map(ToString::to_string);
        thread.unwrap_or_else(|| call.caller.namespace().to_owned())
    }

    async fn prepare(&self, call: &ToolCall) -> Result<ToolOutput, ToolError> {
        self.services.acting_caller(&call.caller).await?;
        let upload = call.arguments.get("upload").cloned().unwrap_or_default();
        let mut prepared = self
            .moves()?
            .prepare_upload(&Self::owner(call), &upload)
            .await
            .map_err(refused)?;
        if let Some(origin) = &call.caller.origin
            && let Some(relative) = prepared["relativeUrl"].as_str()
        {
            prepared["uploadUrl"] = json!(format!("{origin}{relative}"));
        }
        Ok(output("t3_attachment_prepare_upload", &prepared))
    }

    async fn discard(&self, call: &ToolCall) -> Result<ToolOutput, ToolError> {
        self.services.acting_caller(&call.caller).await?;
        let attachment = call.arguments.get("attachmentId").and_then(Value::as_str);
        self.moves()?
            .discard_upload(&Self::owner(call), attachment.unwrap_or_default())
            .await
            .map_err(refused)?;
        Ok(output("t3_attachment_discard", &json!({})))
    }
}

#[async_trait]
impl Tool for Handoff {
    fn is_available(&self) -> bool {
        self.moves.get().is_some() && self.services.reads.get().is_some()
    }

    async fn call(&self, call: ToolCall) -> Result<ToolOutput, ToolError> {
        match self.which {
            Which::Handoff => self.propose(&call).await,
            Which::Import => self.import(&call).await,
            Which::Prepare => self.prepare(&call).await,
            Which::Discard => self.discard(&call).await,
        }
    }
}

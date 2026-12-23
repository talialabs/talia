//! `t3_thread_launch` (`mcp/toolkits/project/handlers.ts`), over the launch of
//! `talia-launch`.

use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Map, Value, json};
use sha2::{Digest as _, Sha256};
use talia_app::Want;
use talia_contracts::{OrchestrationProjectShell, OrchestrationV2ThreadLaunchInput, ThreadEnvMode};
use talia_git::project_starts_in_worktree;
use talia_kernel::{
    AgentLaunch, AgentLaunchError, DelegatedTasks, InstanceModes, LinkedLaunch, ProviderSnapshots,
    ScratchFolders, ServerLaunches, WorktreeRefusal,
};
use talia_model::{ModelSelection, ProviderInstanceId, RunId, RuntimeMode, ThreadId};
use talia_prims::js;
use talia_provider::McpCapability;

use super::grouping::SpawnGroups;
use super::links::thread_link_for;
use super::notice::Launched;
use super::{Services, output};
use crate::caller::Caller;
use crate::tool::{Tool, ToolCall, ToolError, ToolOutput};
use crate::tools::access::{Calling, id_argument, unavailable};
use crate::tools::pull_requests;

/// Narrowest first.
const RUNTIME_MODES: [&str; 4] = [
    "approval-required",
    "auto-accept-edits",
    "auto",
    "full-access",
];

pub(super) struct Launch {
    pub services: Arc<Services>,
    pub groups: Arc<SpawnGroups>,
    pub launches: Want<dyn ServerLaunches>,
    /// Checks a selection the caller names.
    pub delegated: Want<dyn DelegatedTasks>,
    pub modes: Want<dyn InstanceModes>,
    /// Where `scratch` threads work.
    pub scratch: Want<dyn ScratchFolders>,
    /// What is left of each account's allowance.
    pub accounts: Want<dyn ProviderSnapshots>,
}

#[async_trait]
impl Tool for Launch {
    fn is_available(&self) -> bool {
        self.launches.get().is_some() && self.services.reads.get().is_some()
    }

    async fn call(&self, call: ToolCall) -> Result<ToolOutput, ToolError> {
        self.launch(&call.caller, &call.arguments).await
    }
}

fn refused(code: &str, message: impl Into<String>) -> ToolError {
    ToolError::orchestrator(code, message.into())
}

fn invalid(message: impl Into<String>) -> ToolError {
    refused("invalid_request", message)
}

/// Refuses an argument and says how to go on without it.
fn unbuilt(what: &str) -> ToolError {
    let instead = match what {
        "notifyOnCompletion" => {
            "Wait for the new thread with t3_thread_wait, or read it later with t3_thread_read."
        }
        _ => {
            "The thread then starts in your project, or the projectId you name; pass a worktree workspaceStrategy if it must not touch the checkout."
        }
    };
    invalid(format!(
        "{what} is not built on this server yet. No thread was created. Call again without {what}. {instead}"
    ))
}

/// The pull request `reviewPullRequest` names. Its thread only holds a link to
/// it: nothing is checked out that the workspace does not ask for.
fn review_target(
    caller: &Caller,
    arguments: &Map<String, Value>,
) -> Result<Option<Value>, ToolError> {
    if !arguments.contains_key("reviewPullRequest") {
        return Ok(None);
    }
    if !caller.may(McpCapability::PullRequests) {
        return Err(refused(
            "capability_denied",
            "A review thread requires pull request access.",
        ));
    }
    let given = arguments.get("reviewPullRequest").and_then(Value::as_str);
    let given = given.unwrap_or_default();
    let named = Map::from_iter([("url".to_owned(), json!(given))]);
    let target = pull_requests::resolve(&named, None)
        .map_err(|_| invalid("Pass a recognized pull request URL in reviewPullRequest."))?;
    // Upstream keeps the address as it was written, spaces and all.
    let url = match target.url == js::trim(given) {
        true => given,
        false => &target.url,
    };
    Ok(Some(json!({
        "host": target.key.host,
        "repository": target.key.repository,
        "number": target.key.number,
        "url": url,
    })))
}

fn rank(mode: &str) -> usize {
    RUNTIME_MODES
        .iter()
        .position(|known| *known == mode)
        .unwrap_or(RUNTIME_MODES.len())
}

/// `resolveRuntimeMode`: the mode asked for, never broader than the parent's.
/// An inherited mode the provider does not offer steps down.
fn runtime_mode<'a>(
    parent: &'a str,
    asked: Option<&'a str>,
    instance: &str,
    supported: &[&'a str],
) -> Result<&'a str, ToolError> {
    let resolved = asked.unwrap_or(parent);
    if rank(resolved) > rank(parent) {
        return Err(refused(
            "runtime_mode_escalation_denied",
            format!("Child runtime mode {resolved} is broader than parent mode {parent}."),
        ));
    }
    if supported.is_empty() || supported.contains(&resolved) {
        return Ok(resolved);
    }
    if asked.is_some() {
        let offered = supported.join(", ");
        return Err(invalid(format!(
            "Provider {instance} does not offer runtime mode {resolved}, so it would run as approval-required. Use one of: {offered}."
        )));
    }
    let lower = supported.iter().filter(|mode| rank(mode) <= rank(resolved));
    Ok(lower
        .max_by_key(|mode| rank(mode))
        .copied()
        .unwrap_or(RUNTIME_MODES[0]))
}

/// The mode a new thread gets from a provider that may not offer `mode`
/// (`resolveRuntimeMode` with nothing asked for).
pub(in crate::tools) fn step_down(
    mode: &str,
    supported: &[RuntimeMode],
) -> Result<RuntimeMode, ToolError> {
    let supported: Vec<&str> = supported.iter().map(|mode| mode.as_str()).collect();
    let resolved = runtime_mode(mode, None, "", &supported)?;
    serde_json::from_value(json!(resolved)).map_err(|error| invalid(error.to_string()))
}

fn interaction_mode<'a>(parent: &'a str, asked: Option<&'a str>) -> Result<&'a str, ToolError> {
    let resolved = asked.unwrap_or(parent);
    if parent == "plan" && resolved != "plan" {
        return Err(refused(
            "interaction_mode_escalation_denied",
            format!("Child interaction mode {resolved} is broader than parent mode {parent}."),
        ));
    }
    Ok(resolved)
}

/// The modes a launch asks for, or the caller's own. They are never broader
/// than the caller's (`startsThreads`).
pub(in crate::tools) fn started_modes<'a>(
    calling: &'a Calling,
    arguments: &'a Map<String, Value>,
) -> Result<(&'a str, &'a str), ToolError> {
    let text = |key: &str| arguments.get(key).and_then(Value::as_str);
    let runtime = runtime_mode(calling.runtime_mode.as_str(), text("runtimeMode"), "", &[])?;
    let parent = calling.interaction_mode.as_str();
    let interaction = interaction_mode(parent, text("interactionMode"))?;
    Ok((runtime, interaction))
}

#[derive(Default)]
struct Defaults {
    selection: Option<ModelSelection>,
    runtime_mode: Option<RuntimeMode>,
    in_worktree: bool,
}

/// `firstLineTitle`
pub(super) fn first_line(title: &str) -> Option<&str> {
    title
        .split(['\r', '\n', '\u{2028}', '\u{2029}'])
        .map(js::trim)
        .find(|line| !line.is_empty())
}

/// The id a launch and its retries share (`launchCommandId`).
fn command_id(namespace: &str, key: &str) -> String {
    let pair = talia_json::stringify(&json!([namespace, key]));
    let digest = Sha256::digest(pair.as_bytes());
    let hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    format!("mcp:launch:{hex}")
}

/// `worktreeCheckHint`
fn hint(refusal: &WorktreeRefusal, strategy: &Value) -> String {
    let hint = match refusal.name {
        "TaskFolderError" => "Pass `repositories` paths from the project's tracked Git folders.",
        "ThreadLaunchRepositoryUnusableError" => {
            "Fix the repository's Git configuration, or use workspaceStrategy: {type: \"root\"}."
        }
        "ThreadLaunchNotRepositoryError" => {
            "Use workspaceStrategy: {type: \"root\"}, or pass the projectId of a Git repository."
        }
        "ThreadLaunchBranchExistsError" => {
            "Pass a branch name that does not exist yet, or omit branch to get a generated name."
        }
        "ThreadLaunchBranchConflictError" => {
            let branch = strategy["branch"].as_str().unwrap_or_default();
            let sibling = branch.replace('/', "-");
            let such = match sibling == branch {
                true => String::new(),
                false => format!(", such as \"{sibling}\""),
            };
            return format!(
                "Use a name that does not nest under or contain an existing branch{such}."
            );
        }
        _ if strategy["startFromOrigin"] == json!(true) => {
            "Pass a branch, tag, or commit that exists there; no remote of the project has it either."
        }
        _ => {
            "Pass a branch, tag, or commit that exists there, or set startFromOrigin:true if it exists only on a remote."
        }
    };
    hint.to_owned()
}

impl Launch {
    async fn project(&self, id: &str) -> Result<OrchestrationProjectShell, ToolError> {
        let listed = match self.services.projects.get() {
            Some(projects) => projects.list().await.map_err(unavailable)?,
            None => Vec::new(),
        };
        let found = listed.into_iter().find(|project| project.id.as_str() == id);
        found.ok_or_else(|| invalid("The project was not found."))
    }

    /// The workspace the launch asks for, with what it leaves open.
    async fn workspace(
        &self,
        asked: Option<&Value>,
        project: Option<&OrchestrationProjectShell>,
        replaying: bool,
    ) -> Result<Value, ToolError> {
        let Some(asked) = asked else {
            return Ok(json!({ "type": "root" }));
        };
        let mut strategy = asked.clone();
        let launches = self
            .launches
            .get()
            .ok_or_else(|| unavailable("no launches"))?;
        let root = project.map(|project| project.workspace_root.as_str());
        match asked["type"].as_str() {
            Some("existing_worktree") => {
                if let Some(root) = root {
                    let path = asked["worktreePath"].as_str().unwrap_or_default();
                    let found = launches.registered_worktree(root, path).await;
                    strategy["worktreePath"] = json!(found.ok_or_else(|| invalid(
                        "worktreePath must be one of the project's git worktrees. t3_worktree_list shows them.",
                    ))?);
                }
            }
            Some("worktree") => {
                if asked["baseRef"].is_null() {
                    let base = match root {
                        _ if replaying => Some("HEAD".to_owned()),
                        Some(root) => launches.default_worktree_base(root).await,
                        None => None,
                    };
                    strategy["baseRef"] = json!(base.ok_or_else(|| refused(
                        "orchestration_error",
                        "Could not read the project's current branch for the new worktree. No thread was created. Retry, or pass workspaceStrategy.",
                    ))?);
                }
                // A stale local branch does not silently become the base.
                if !replaying && asked["startFromOrigin"].is_null() {
                    let settings = self.services.settings.get();
                    let settings = settings.map(|settings| settings.current());
                    strategy["startFromOrigin"] = json!(settings.is_none_or(|settings| {
                        let own = project.and_then(|project| {
                            settings.project_settings_overrides.get(project.id.as_str())
                        });
                        own.and_then(|own| own.new_worktrees_start_from_origin)
                            .unwrap_or(settings.new_worktrees_start_from_origin)
                    }));
                }
            }
            _ => {}
        }
        Ok(strategy)
    }

    /// The default itself, or the fallback model while its account is used up.
    fn with_room(&self, project: &str, default: ModelSelection) -> ModelSelection {
        let settings = self.services.settings.get();
        let (Some(settings), Some(accounts)) = (settings, self.accounts.get()) else {
            return default;
        };
        let now = self.services.env.get().clock.now_millis();
        talia_rules::model_with_room(
            &settings.current(),
            project,
            &accounts.current(),
            now,
            default,
        )
    }

    /// What a caller without a thread starts with: the project's defaults over
    /// the server's (`projectSettings`).
    async fn defaults(&self, project: Option<&OrchestrationProjectShell>) -> Defaults {
        let settings = self.services.settings.get();
        let Some(settings) = settings.map(|settings| settings.current()) else {
            return Defaults::default();
        };
        let own = project
            .and_then(|project| settings.project_settings_overrides.get(project.id.as_str()));
        // What the project's row holds applies until it is folded into the settings.
        let row = project.filter(|_| !settings.project_settings_folded);
        let selection = own.and_then(|own| own.default_model_selection.clone());
        let selection = selection
            .or_else(|| row?.default_model_selection.clone().map(Some))
            .filter(|selection| {
                let chosen = selection.as_ref().zip(project);
                chosen.is_none_or(|(chosen, project)| {
                    talia_rules::project_model_offered(&settings, project.id.as_str(), chosen)
                })
            });
        let runtime = own.and_then(|own| own.default_runtime_mode);
        let place = own.and_then(|own| own.default_thread_env_mode);
        let place = place.or_else(|| row?.default_thread_env_mode.flatten());
        // Where neither the project nor a setting says, its `t3.json` does.
        let in_worktree = match (place.or(settings.default_thread_env_mode), project) {
            (Some(mode), _) => mode == ThreadEnvMode::Worktree,
            (None, Some(project)) => {
                let file = Path::new(project.workspace_root.as_str()).join("t3.json");
                let contents = tokio::fs::read_to_string(file).await;
                contents.is_ok_and(|contents| project_starts_in_worktree(&contents))
            }
            (None, None) => false,
        };
        Defaults {
            selection: selection.unwrap_or_else(|| settings.default_model_selection.clone()),
            runtime_mode: runtime.or(Some(settings.default_runtime_mode)),
            in_worktree,
        }
    }

    async fn launch(
        &self,
        caller: &Arc<Caller>,
        arguments: &Map<String, Value>,
    ) -> Result<ToolOutput, ToolError> {
        let services = &self.services;
        let calling = services.acting_caller(caller).await?;
        let own = caller.thread_id();
        let text = |key: &str| arguments.get(key).and_then(Value::as_str);
        let flag = |key: &str| arguments.get(key).and_then(Value::as_bool) == Some(true);
        let asked_runtime = text("runtimeMode");
        let (started, interaction) = started_modes(&calling, arguments)?;
        let (calling, thread) = match own {
            Some(_) => {
                let (calling, thread) = services.thread(caller, None).await?;
                (calling, Some(thread))
            }
            None => (services.caller(caller).await?, None),
        };

        let review = review_target(caller, arguments)?;
        let key = text("clientRequestId");
        let id = match key {
            Some(key) => command_id(caller.namespace(), key),
            None => services.new_command_id(),
        };
        let message = text("message").unwrap_or_default();
        let attachments = arguments.get("attachments").and_then(Value::as_array);
        let attachments = attachments.map(Vec::as_slice).unwrap_or_default();
        let blank = js::trim(message).is_empty() && attachments.is_empty();
        if flag("generateTitle") && blank {
            return Err(invalid(
                "Title generation requires a message or attachments. No thread was created.",
            ));
        }
        let output_schema = arguments.get("outputSchema");
        if let Some(schema) = output_schema {
            let problem =
                talia_run_output::request_problem(schema, message, !attachments.is_empty());
            if problem.is_some() || js::trim(message).is_empty() {
                let without = "outputSchema needs a message that asks for the result.";
                return Err(invalid(problem.unwrap_or(without)));
            }
        }
        if !attachments.iter().all(talia_web::claims::is_pending) {
            return Err(invalid(
                "A new thread accepts only pending attachment uploads.",
            ));
        }
        let project_named = id_argument(arguments, "projectId");
        if flag("scratch")
            && (project_named.is_some() || arguments.contains_key("workspaceStrategy"))
        {
            return Err(invalid(
                "scratch:true picks its own project and folder; omit projectId and workspaceStrategy.",
            ));
        }
        // The notice waits for the delegated work too.
        let notify = flag("notifyOnCompletion")
            .then(|| self.delegated.get().cloned())
            .map(|delegated| delegated.ok_or_else(|| unbuilt("notifyOnCompletion")))
            .transpose()?;
        let scratch;
        let project_id = if flag("scratch") {
            let folders = self.scratch.get().ok_or_else(|| unbuilt("scratch"))?;
            scratch = folders.ensure_scratch().await;
            let scratch = scratch.as_ref();
            scratch
                .map_err(|error| refused("orchestration_error", error.to_string()))?
                .as_str()
        } else {
            calling.project(project_named)?
        };

        // A retry replays the accepted launch: it keeps the model it started
        // with and skips what only a new launch needs.
        let launched = match key {
            Some(_) => services.shell(&id).await.map_err(unavailable)?,
            None => None,
        };
        let launched = launched.filter(|shell| shell["deletedAt"].is_null());
        let replaying = launched.is_some();
        if launched
            .as_ref()
            .is_some_and(|shell| shell["projectId"].as_str() != Some(project_id))
        {
            return Err(invalid("A launch retry must use the original project."));
        }
        let asked = arguments.get("workspaceStrategy");
        let existing = asked.is_some_and(|asked| asked["type"] == "existing_worktree");
        let project = match replaying && !existing {
            true => None,
            false => Some(self.project(project_id).await?),
        };
        // An outside caller that names no workspace follows the default for new
        // threads, as the composer does.
        let defaults = match own.is_none() && !replaying {
            true => self.defaults(project.as_ref()).await,
            false => Defaults::default(),
        };
        let in_worktree = json!({ "type": "worktree" });
        let asked = asked.or_else(|| defaults.in_worktree.then_some(&in_worktree));
        let strategy = self.workspace(asked, project.as_ref(), replaying).await?;

        let selection = match (&launched, arguments.get("modelSelection")) {
            (Some(shell), _) => shell["modelSelection"].clone(),
            (None, Some(asked)) => {
                let asked: ModelSelection = serde_json::from_value(asked.clone())
                    .map_err(|error| invalid(format!("Invalid modelSelection: {error}")))?;
                let delegated = self.delegated.get();
                let delegated = delegated.ok_or_else(|| unavailable("no provider checks"))?;
                // Where the thread will work (`handlers.ts:494-497`).
                let folder = match strategy["type"].as_str() {
                    Some("existing_worktree") => strategy["worktreePath"].as_str(),
                    _ => project
                        .as_ref()
                        .map(|project| project.workspace_root.as_str()),
                };
                let checked = delegated
                    .launch_selection(thread.as_ref(), calling.runtime_mode, asked, folder)
                    .await;
                let checked = checked.map_err(|it| refused(it.code, it.message))?;
                json!(checked)
            }
            (None, None) => {
                let inherited = thread.as_ref().map(|thread| thread.model_selection.clone());
                let own_default = defaults.selection.map(|it| self.with_room(project_id, it));
                let selection = inherited.or(own_default);
                json!(selection.ok_or_else(|| invalid(
                    "Pass modelSelection: the project has no default model. orchestrator_capabilities lists providers and models.",
                ))?)
            }
        };
        let default_runtime = defaults.runtime_mode.map(|mode| mode.as_str());
        let started = match (asked_runtime, default_runtime) {
            (None, Some(mode)) => runtime_mode(started, Some(mode), "", &[]).unwrap_or(started),
            _ => started,
        };
        let mut runtime = started;
        let supported;
        if !replaying {
            let instance = selection["instanceId"].as_str().unwrap_or_default();
            let instance_id = ProviderInstanceId::new(instance).map_err(unavailable)?;
            supported = match self.modes.get() {
                Some(modes) => modes.supported_runtime_modes(&instance_id).await,
                None => Vec::new(),
            };
            let names: Vec<&str> = supported.iter().map(|mode| mode.as_str()).collect();
            runtime = runtime_mode(started, asked_runtime, instance, &names)?;
        }

        let title = text("title").unwrap_or_default();
        let mut input = json!({
            "commandId": id,
            "threadId": id,
            "projectId": project_id,
            "title": first_line(title).unwrap_or(title),
            "modelSelection": selection,
            "runtimeMode": runtime,
            "interactionMode": interaction,
            "workspaceStrategy": strategy,
            "creationSource": "mcp",
        });
        if let Some(generate) = arguments.get("generateTitle") {
            input["generateTitle"] = generate.clone();
        }
        if !blank {
            input["initialMessage"] = json!({
                "messageId": id,
                "text": message,
                "attachments": attachments,
            });
        }
        let input: OrchestrationV2ThreadLaunchInput =
            serde_json::from_value(input).map_err(unavailable)?;
        let launches = self
            .launches
            .get()
            .ok_or_else(|| unavailable("no launches"))?;
        let result = launches
            .launch_for_agent(AgentLaunch {
                input,
                sender_thread_id: own.cloned(),
                tool_overrides: { calling.shell.as_ref() }
                    .and_then(|shell| shell.get("toolOverrides").cloned()),
                link: LinkedLaunch {
                    // A link's word for it, like `delegatedFrom`: nothing else
                    // may name a run.
                    workflow_run: calling
                        .link_origin()
                        .and_then(|_| arguments.get("workflowRun").cloned()),
                    origin: calling.link_origin(),
                    delegated_from: arguments.get("delegatedFrom").cloned(),
                    sender: caller.link().and_then(|link| link.sender.clone()),
                },
                output_schema: output_schema.cloned(),
                review_pull_request: review,
            })
            .await
            .map_err(|error| match error {
                AgentLaunchError::Attachment(message) => refused("orchestration_error", message),
                AgentLaunchError::Refused(message) => invalid(message),
                AgentLaunchError::Worktree(refusal) => invalid(format!(
                    "{} No thread was created. {}",
                    refusal.message,
                    hint(&refusal, &strategy)
                )),
                AgentLaunchError::Unavailable => unavailable("the launch failed"),
            })?;

        let thread = &result["projection"]["thread"];
        let runs = result["projection"]["runs"].as_array();
        let run = runs
            .into_iter()
            .flatten()
            .find(|run| run["userMessageId"] == json!(id));
        // A retry leaves the thread's group to the user. One that raced the
        // first call only shows as resumed.
        if !replaying
            && result["resumed"] != Value::Bool(true)
            && let Some(parent) = own
            && let Some(child) = thread["id"].as_str()
        {
            let child = ThreadId::new(child).map_err(unavailable)?;
            self.groups.join(caller, parent, child).await;
        }
        let environment = services.environment_id().await?;
        let id = thread["id"].as_str().unwrap_or_default();
        let title = thread["title"].as_str().unwrap_or_default();
        let link = thread_link_for(caller, environment, id, title);
        if let Some(delegated) = notify
            && let Some(own) = own
            && let Some(run) = run.and_then(|run| run["id"].as_str())
        {
            let launched = Launched {
                caller: own.clone(),
                thread: ThreadId::new(id).map_err(unavailable)?,
                run: RunId::new(run).map_err(unavailable)?,
                link: link.clone(),
            };
            services.notify_when_ended(delegated, launched);
        }
        Ok(output(
            "t3_thread_launch",
            &json!({
                "threadId": id,
                "link": link,
                "projectId": thread["projectId"],
                "modelSelection": thread["modelSelection"],
                "runId": run.map(|run| &run["id"]),
                "status": run.map(|run| &run["status"]),
            }),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_launch_never_takes_more_than_its_caller_has() {
        let told = |result: Result<&str, ToolError>| format!("{:?}", result.unwrap_err());
        let asked = runtime_mode("auto", Some("full-access"), "claude", &[]);
        let said = told(asked);
        assert!(said.contains("runtime_mode_escalation_denied"), "{said}");
        assert!(
            said.contains("Child runtime mode full-access is broader than parent mode auto."),
            "{said}"
        );
        let said = told(interaction_mode("plan", Some("default")));
        assert!(
            said.contains("interaction_mode_escalation_denied"),
            "{said}"
        );
        assert!(
            said.contains("Child interaction mode default is broader than parent mode plan."),
            "{said}"
        );
        assert_eq!(interaction_mode("default", Some("plan")).unwrap(), "plan");

        // A provider that lacks the inherited mode gets the broadest below it,
        // and a mode asked for by name is refused.
        let offered = ["approval-required", "full-access"];
        let inherited = runtime_mode("auto", None, "other", &offered);
        assert_eq!(inherited.unwrap(), "approval-required");
        let said = told(runtime_mode("auto", Some("auto"), "other", &offered));
        assert!(
            said.contains("Use one of: approval-required, full-access."),
            "{said}"
        );
    }

    #[test]
    fn a_title_is_one_line_and_a_retry_keeps_its_id() {
        assert_eq!(first_line(" \n  Two words  \nand more"), Some("Two words"));
        assert_eq!(first_line(" \n "), None);
        assert_eq!(command_id("a", "b"), command_id("a", "b"));
        assert_ne!(command_id("a", "b"), command_id("ab", ""));
    }
}

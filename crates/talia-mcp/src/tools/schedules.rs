//! `schedule_task`, `list_scheduled_tasks`, `delete_scheduled_task` and
//! `run_scheduled_task_now`, over `talia_kernel::ScheduledTaskTools`. Who may
//! do what, and what an answer says, is here (`McpToolAccess.ts`,
//! `OrchestratorMcpService.ts:2640-2990`).
//!
//! Every talia caller is an agent in a thread, so what upstream does for a
//! client outside one is not here.

use std::path::Path;
use std::sync::{Arc, LazyLock, OnceLock};

use async_trait::async_trait;
use regex::Regex;
use serde_json::{Map, Value, json};
use talia_app::{Registry, Want};
use talia_git::{GitDriver, GitSettings, Invoke};
use talia_kernel::ScheduledTaskTools;
use talia_prims::js;
use talia_provider::McpCapability;
use unicode_segmentation::UnicodeSegmentation;

use super::access::{Calling, Services, id_argument, text, unavailable};
use super::output;
use super::routed::{Check, FULL_ACCESS, add_routed};
use super::threads::links;
use crate::caller::Caller;
use crate::tool::{Tool, ToolCall, ToolError, ToolOutput};

/// The longest title made from a prompt, in UTF-16 units.
const TITLE_LIMIT: usize = 80;

#[derive(Clone, Copy)]
enum Which {
    Save,
    List,
    Delete,
    RunNow,
}

struct ScheduleTool {
    services: Arc<Services>,
    tasks: Want<dyn ScheduledTaskTools>,
    git: Arc<OnceLock<GitDriver>>,
    which: Which,
}

pub(super) fn register(app: &mut Registry, services: &Arc<Services>) {
    let tasks = app.wants::<dyn ScheduledTaskTools>();
    let git = Arc::new(OnceLock::new());
    for (name, which) in [
        ("schedule_task", Which::Save),
        ("list_scheduled_tasks", Which::List),
        ("delete_scheduled_task", Which::Delete),
        ("run_scheduled_task_now", Which::RunNow),
    ] {
        let tool = ScheduleTool {
            services: Arc::clone(services),
            tasks: tasks.clone(),
            git: Arc::clone(&git),
            which,
        };
        let check = match which {
            Which::List => Check::Reads,
            Which::Save | Which::Delete => Check::Writes,
            Which::RunNow => Check::Settings,
        };
        add_routed(app, services, name, check, tool);
    }
}

fn refused(code: &str, message: impl Into<String>) -> ToolError {
    ToolError::orchestrator(code, message.into())
}

const GATED: &str = "This task has a gate script, which runs in the folder of the task's thread or project. Only the person can change where it runs, in Settings under Scheduled tasks.";

fn invalid(message: &str) -> ToolError {
    refused("invalid_request", message)
}

/// What the service said when it failed.
fn could_not(what: &str, message: &str) -> ToolError {
    refused(
        "orchestration_error",
        format!("Could not {what}: {message}"),
    )
}

fn runtime_rank(mode: &str) -> u8 {
    match mode {
        "approval-required" => 0,
        "auto-accept-edits" => 1,
        "auto" => 2,
        _ => 3,
    }
}

fn foreign_bind(calling: &Calling) -> ToolError {
    invalid(match &calling.shell {
        None => "bindToCurrentThread needs an agent running inside a T3 thread.",
        Some(_) => {
            "bindToCurrentThread binds to this thread, which belongs to a different project."
        }
    })
}

fn mode_of<T: serde::Serialize>(mode: &T) -> String {
    match serde_json::to_value(mode) {
        Ok(Value::String(name)) => name,
        _ => String::new(),
    }
}

/// The service's own check of the capability, which says it in other words
/// than the access rules do.
fn may_orchestrate(caller: &Caller) -> Result<(), ToolError> {
    if caller.may(McpCapability::Orchestration) {
        return Ok(());
    }
    Err(refused(
        "capability_denied",
        "This MCP credential does not grant orchestration capabilities.",
    ))
}

static TIME_OF_DAY: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^([01]?[0-9]|2[0-3]):([0-5][0-9])$").ok());
static ISO_WITH_OFFSET: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(
        r"^([0-9]{4})-([0-9]{2})-([0-9]{2})T([01][0-9]|2[0-3]):[0-5][0-9](:[0-5][0-9](\.[0-9]+)?)?(Z|[+-]([01][0-9]|2[0-3]):[0-5][0-9])$",
    )
    .ok()
});

/// `isIsoWithOffset`: a real day, written with its offset.
fn is_instant(text: &str) -> bool {
    let Some(found) = ISO_WITH_OFFSET.as_ref().and_then(|it| it.captures(text)) else {
        return false;
    };
    let part = |at: usize| found[at].parse::<u32>().unwrap_or(0);
    let (year, month, day) = (part(1), part(2), part(3));
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let february = if leap { 29 } else { 28 };
    let days = [31, february, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    let index = usize::try_from(month).ok().and_then(|it| it.checked_sub(1));
    let last = index.and_then(|it| days.get(it));
    last.is_some_and(|last| day >= 1 && day <= *last)
}

/// The schedule as upstream's decoder leaves it (`ScheduledTaskUpsertSchedule`):
/// what the advertised schema cannot say of each kind, and no field of another
/// kind.
fn decoded_schedule(given: &Value) -> Result<Value, ToolError> {
    let at = |problem: &str, key: &str| {
        ToolError::InvalidArguments(format!("{problem}\n  at [\"schedule\"][\"{key}\"]"))
    };
    let field = |key: &str| given.get(key).ok_or_else(|| at("Missing key", key));
    let word = |key: &str| Ok::<_, ToolError>(js::trim(field(key)?.as_str().unwrap_or_default()));
    Ok(match text(given, "type") {
        Some("interval") => json!({ "type": "interval", "everyMs": field("everyMs")? }),
        Some("fixed_time") => {
            let time = word("timeOfDay")?;
            if !TIME_OF_DAY.as_ref().is_some_and(|it| it.is_match(time)) {
                let problem = r"Expected a string matching the RegExp ^([01]?\d|2[0-3]):([0-5]\d)$";
                return Err(at(problem, "timeOfDay"));
            }
            let mut schedule = json!({ "type": "fixed_time", "timeOfDay": time });
            if let Some(weekdays) = given.get("weekdays") {
                schedule["weekdays"] = weekdays.clone();
            }
            schedule
        }
        Some("once") => {
            let run_at = word("runAt")?;
            if !is_instant(run_at) {
                return Err(at("Expected an ISO date and time with an offset.", "runAt"));
            }
            json!({ "type": "once", "runAt": run_at })
        }
        _ => given.clone(),
    })
}

/// `firstLineTitle`.
fn first_line(title: &str) -> Option<&str> {
    title
        .split(['\r', '\n', '\u{2028}', '\u{2029}'])
        .map(js::trim)
        .find(|line| !line.is_empty())
}

/// `promptTitle`: the first line, cut between grapheme clusters.
fn prompt_title(prompt: &str) -> String {
    let line = first_line(prompt).unwrap_or_default();
    if js::utf16_len(line) <= TITLE_LIMIT {
        return line.to_owned();
    }
    let mut title = String::new();
    let mut length = 0;
    for grapheme in line.graphemes(true) {
        length += js::utf16_len(grapheme);
        if length > TITLE_LIMIT {
            break;
        }
        title.push_str(grapheme);
    }
    title
}

/// `scheduledTaskThreadMode`.
fn thread_mode(task: &Value) -> &str {
    text(task, "threadMode").unwrap_or(match task["threadId"] {
        Value::Null => "new_thread",
        _ => "continue",
    })
}

fn run_status(task: &Value) -> Value {
    let waits = task["lastRunQueued"] == true || task["lastRunInProgress"] == true;
    match text(task, "lastRunStatus") {
        Some("succeeded") if waits => "running".into(),
        _ => task["lastRunStatus"].clone(),
    }
}

/// `scheduledTaskSummary`.
fn summary(task: &Value, may_run: bool) -> Value {
    let mode = thread_mode(task);
    let mut summary = json!({
        "scheduledTaskId": task["id"],
        "title": task["title"],
        "prompt": task["prompt"],
        "enabled": task["enabled"],
        "projectId": task["projectId"],
        "boundThreadId": task["threadId"],
        "freshSession": mode == "fresh_session",
        "sendMode": if mode == "continue" { task["sendMode"].clone() } else { "queue".into() },
        "schedule": task["schedule"],
        "nextRunAt": task["nextRunAt"],
        "lastRunStatus": run_status(task),
    });
    let blocked = task.get("blockedByPolicy");
    if task["lastRunQueued"] == true {
        summary["lastRunQueued"] = true.into();
    }
    if let Some(webhook) = task.get("webhook") {
        if let Some(url) = text(webhook, "url")
            && may_run
            && blocked.is_none()
        {
            summary["webhookUrl"] = url.into();
        }
        let secret = webhook["hasSecret"] == true;
        summary["webhookSignature"] = if secret { "set" } else { "none" }.into();
    }
    if let Some(blocked) = blocked {
        summary["blockedByPolicy"] = blocked.clone();
    }
    summary
}

impl ScheduleTool {
    fn tasks(&self) -> Result<&Arc<dyn ScheduledTaskTools>, ToolError> {
        self.tasks.get().ok_or_else(|| unavailable("no schedules"))
    }

    /// What a caller without a thread schedules with
    /// (`projectDefaultModelSelection`).
    fn default_selection(&self, project: &str) -> Result<Value, ToolError> {
        let settings = self.services.settings.get();
        let settings = settings.map(|settings| settings.current());
        let found = settings.and_then(|settings| {
            let own = settings.project_settings_overrides.get(project);
            own.and_then(|own| own.default_model_selection.clone())
                .unwrap_or_else(|| settings.default_model_selection.clone())
        });
        let found = found.ok_or_else(|| {
            let message = format!(
                "Project {project} has no default model, so this caller cannot pick one for it."
            );
            refused("invalid_request", message)
        })?;
        Ok(json!(found))
    }

    /// `orchestratingCaller`.
    async fn orchestrating(&self, caller: &Arc<Caller>) -> Result<Calling, ToolError> {
        if !caller.may(McpCapability::Orchestration) {
            return Err(refused(
                "capability_denied",
                "This credential cannot control threads.",
            ));
        }
        self.services.acting_caller(caller).await
    }

    /// The modes a run of the task works in: its own, and those of the thread
    /// it is bound to.
    async fn run_modes(&self, task: &Value) -> Result<Vec<(String, String)>, ToolError> {
        let of = |value: &Value| {
            let mode = |key: &str| text(value, key).unwrap_or_default().to_owned();
            (mode("runtimeMode"), mode("interactionMode"))
        };
        let mut modes = vec![of(task)];
        if let Some(thread) = text(task, "threadId")
            && let Some(shell) = self.services.shell(thread).await.map_err(unavailable)?
        {
            modes.push(of(&shell));
        }
        Ok(modes)
    }

    /// `requireScheduledTaskWithinLimits`.
    async fn within_limits(&self, calling: &Calling, task: &Value) -> Result<(), ToolError> {
        let runtime = mode_of(&calling.runtime_mode);
        let interaction = mode_of(&calling.interaction_mode);
        for (asked_runtime, asked_interaction) in self.run_modes(task).await? {
            if runtime_rank(&asked_runtime) > runtime_rank(&runtime) {
                return Err(refused(
                    "runtime_mode_escalation_denied",
                    format!(
                        "Child runtime mode {asked_runtime} is broader than parent mode {runtime}."
                    ),
                ));
            }
            if interaction == "plan" && asked_interaction != "plan" {
                return Err(refused(
                    "interaction_mode_escalation_denied",
                    format!(
                        "Child interaction mode {asked_interaction} is broader than parent mode {interaction}."
                    ),
                ));
            }
        }
        Ok(())
    }

    /// The task with `id`, if the caller may change it (`loadScheduledTask`).
    async fn load(&self, calling: &Calling, id: &str) -> Result<Value, ToolError> {
        let tasks = self.tasks()?.list_tasks().await;
        let tasks = tasks.map_err(|message| could_not("load scheduled task", &message))?;
        let Some(task) = tasks.into_iter().find(|task| task["id"] == id) else {
            return Err(refused(
                "task_not_found",
                format!("Scheduled task {id} was not found."),
            ));
        };
        self.within_limits(calling, &task).await?;
        Ok(task)
    }

    /// The folder of the project (`requireProject`).
    async fn project_folder(&self, id: &str) -> Result<String, ToolError> {
        let listed = match self.services.projects.get() {
            Some(projects) => projects.list().await.map_err(super::access::failed)?,
            None => Vec::new(),
        };
        let found = listed.into_iter().find(|project| project.id.as_str() == id);
        let found = found.ok_or_else(|| invalid(&format!("Project {id} was not found.")))?;
        Ok(found.workspace_root.to_string())
    }

    fn git(&self) -> &GitDriver {
        self.git.get_or_init(|| {
            let mut settings = GitSettings::new(std::env::vars_os().collect());
            settings.ceiling = Some(self.services.options.get().base_dir.clone());
            GitDriver::new(settings, Arc::clone(&self.services.env.get().uuids))
        })
    }

    /// What git prints, or `None` when it fails.
    async fn ask_git(&self, folder: &str, args: &[&str]) -> Option<String> {
        const OPERATION: &str = "McpScheduleTask.baseRef";
        let invoke = Invoke::new(OPERATION, Path::new(folder), args);
        let done = self.git().run(invoke).await.ok()?;
        Some(done.stdout)
    }

    /// `resolvePrimaryRemoteName`: `origin`, else the first.
    async fn primary_remote(&self, folder: &str) -> Option<String> {
        let remotes = self.ask_git(folder, &["remote"]).await?;
        let mut names = remotes.lines().map(str::trim).filter(|it| !it.is_empty());
        let first = names.clone().next()?;
        let origin = names.any(|name| name == "origin");
        Some(if origin { "origin" } else { first }.to_owned())
    }

    /// The branch a task's new worktrees start from
    /// (`resolveScheduledTaskBaseRef`).
    async fn base_ref(&self, folder: &str) -> String {
        const CONVENTIONAL: [&str; 2] = ["main", "master"];
        let exists = async |revision: String| {
            let commit = format!("{revision}^{{commit}}");
            let args = [
                "rev-parse",
                "--verify",
                "--quiet",
                "--end-of-options",
                &commit,
            ];
            self.ask_git(folder, &args).await.is_some()
        };
        if let Some(remote) = self.primary_remote(folder).await {
            let head = format!("refs/remotes/{remote}/HEAD");
            let args = [
                "rev-parse",
                "--verify",
                "--quiet",
                "--symbolic-full-name",
                &head,
            ];
            let prefix = format!("refs/remotes/{remote}/");
            let default = self.ask_git(folder, &args).await.and_then(|full| {
                let name = full.trim().strip_prefix(&prefix)?;
                (!name.is_empty() && name != "HEAD").then(|| name.to_owned())
            });
            for branch in default.iter().map(String::as_str).chain(CONVENTIONAL) {
                if exists(format!("refs/remotes/{remote}/{branch}")).await {
                    return format!("{remote}/{branch}");
                }
            }
        }
        for branch in CONVENTIONAL {
            if exists(format!("refs/heads/{branch}")).await {
                return branch.to_owned();
            }
        }
        "main".to_owned()
    }

    /// `scheduledTaskWorkspaceStrategy`.
    async fn workspace(&self, bound: bool, project: &str) -> Result<Value, ToolError> {
        if bound {
            return Ok(json!({ "type": "root" }));
        }
        let folder = self.project_folder(project).await?;
        let base = self.base_ref(&folder).await;
        Ok(json!({ "type": "worktree", "baseRef": base, "startFromOrigin": true }))
    }

    async fn save(
        &self,
        caller: &Arc<Caller>,
        args: &Map<String, Value>,
    ) -> Result<Value, ToolError> {
        match id_argument(args, "scheduledTaskId") {
            None => self.create(caller, args).await,
            Some(id) => self.update(caller, id, args).await,
        }
    }

    async fn create(
        &self,
        caller: &Arc<Caller>,
        args: &Map<String, Value>,
    ) -> Result<Value, ToolError> {
        let calling = self.services.acting_caller(caller).await?;
        calling.not_linked("schedule tasks in this environment")?;
        let prompt = id_argument(args, "prompt");
        let (Some(prompt), Some(schedule)) = (prompt, args.get("schedule")) else {
            return Err(invalid(
                "A new scheduled task needs `prompt` and `schedule`.",
            ));
        };
        may_orchestrate(caller)?;
        let own_project = calling.own("projectId");
        let project = calling.project(id_argument(args, "projectId"))?;
        self.project_folder(project).await?;
        let asked = args.get("bindToCurrentThread").and_then(Value::as_bool);
        let bind = asked.unwrap_or(Some(project) == own_project);
        if bind && Some(project) != own_project {
            return Err(foreign_bind(&calling));
        }
        let selection = match &calling.shell {
            Some(shell) => shell["modelSelection"].clone(),
            None => self.default_selection(project)?,
        };
        let title = id_argument(args, "title").and_then(first_line);
        let title = match title {
            Some(title) => title.to_owned(),
            None => match prompt_title(prompt) {
                title if title.is_empty() => "Scheduled task".to_owned(),
                title => title,
            },
        };
        let fresh = args.get("freshSession").and_then(Value::as_bool) == Some(true);
        let mode = match (fresh, bind) {
            (true, _) => "fresh_session",
            (false, true) => "continue",
            (false, false) => "new_thread",
        };
        let mut input = json!({
            "title": title,
            "prompt": prompt,
            "enabled": args.get("enabled").and_then(Value::as_bool).unwrap_or(true),
            "schedule": schedule,
            "projectId": project,
            "threadId": if bind { json!(calling.own("id")) } else { Value::Null },
            "threadMode": mode,
            "workspaceStrategy": self.workspace(bind, project).await?,
            "modelSelection": selection,
            "runtimeMode": mode_of(&calling.runtime_mode),
            "interactionMode": mode_of(&calling.interaction_mode),
            "createdBy": "agent",
            "creationSource": "mcp",
        });
        if let Some(send) = args.get("sendMode") {
            input["sendMode"] = send.clone();
        }
        if let Some(key) = id_argument(args, "clientRequestId") {
            let part = |text: &str| js::encode_uri_component(text).map_err(unavailable);
            let namespace = part(caller.namespace())?;
            let command = format!("command:mcp:{namespace}:schedule-task:{}", part(key)?);
            let replayed = format!("scheduled-task:{command}");
            input["commandId"] = command.into();
            let tasks = self.tasks()?.list_tasks().await;
            let tasks = tasks.map_err(|message| could_not("load scheduled task", &message))?;
            if let Some(task) = tasks
                .into_iter()
                .find(|task| task["id"] == replayed.as_str())
            {
                self.within_limits(&calling, &task).await?;
                // The same key saves over the task, wherever this call would put it.
                if !task["gateScript"].is_null() {
                    return Err(invalid(GATED));
                }
            }
        }
        let task = self.tasks()?.save_task(input).await;
        let task = task.map_err(|message| could_not("schedule task", &message))?;
        let may_run = self.within_limits(&calling, &task).await.is_ok();
        Ok(summary(&task, may_run))
    }

    async fn update(
        &self,
        caller: &Arc<Caller>,
        id: &str,
        args: &Map<String, Value>,
    ) -> Result<Value, ToolError> {
        let calling = self.orchestrating(caller).await?;
        calling.not_linked("change this environment's scheduled tasks")?;
        let existing = self.load(&calling, id).await?;
        let project = text(&existing, "projectId").unwrap_or_default();
        let bind = args.get("bindToCurrentThread").and_then(Value::as_bool);
        let fresh = args.get("freshSession").and_then(Value::as_bool);
        if bind == Some(true) && Some(project) != calling.own("projectId") {
            return Err(foreign_bind(&calling));
        }
        let was_bound = !existing["threadId"].is_null();
        if bind == Some(false) && fresh == Some(true) && was_bound {
            return Err(invalid(
                "To move this task to a new thread with fresh sessions, first unbind it with bindToCurrentThread: false, then set freshSession: true in a second call.",
            ));
        }
        let thread = match bind {
            None => existing["threadId"].clone(),
            Some(true) => json!(calling.own("id")),
            Some(false) => Value::Null,
        };
        let workspace = if thread.is_null() != was_bound {
            existing["workspaceStrategy"].clone()
        } else {
            self.workspace(!thread.is_null(), project).await?
        };
        let old_mode = thread_mode(&existing);
        let mode = if fresh.is_none() && bind.is_none() {
            old_mode
        } else if fresh.unwrap_or(bind != Some(false) && old_mode == "fresh_session") {
            "fresh_session"
        } else if thread.is_null() && (bind == Some(false) || old_mode == "new_thread") {
            "new_thread"
        } else {
            "continue"
        };
        // Unlike upstream. A gate script runs unattended in the folder of the task's thread, or
        // of its project: who can move it can have other files run under a name such as
        // `./check.sh`. An unbound task in another mode is bound to the thread of its next run.
        let binds_later = thread.is_null() && mode != old_mode;
        if !existing["gateScript"].is_null() && (thread != existing["threadId"] || binds_later) {
            return Err(invalid(GATED));
        }
        let title = id_argument(args, "title").and_then(first_line);
        let enabled = args.get("enabled").and_then(Value::as_bool);
        let mut input = json!({
            "id": existing["id"],
            "requireExisting": true,
            "title": title.map_or_else(|| existing["title"].clone(), Value::from),
            "prompt": id_argument(args, "prompt")
                .map_or_else(|| existing["prompt"].clone(), Value::from),
            "enabled": enabled.map_or_else(|| existing["enabled"].clone(), Value::from),
            "schedule": args.get("schedule").unwrap_or(&existing["schedule"]),
            "projectId": existing["projectId"],
            "threadId": thread,
            "threadMode": mode,
            "workspaceStrategy": workspace,
            "modelSelection": existing["modelSelection"],
            "runtimeMode": existing["runtimeMode"],
            "interactionMode": existing["interactionMode"],
            "createdBy": existing["createdBy"],
            "creationSource": existing["creationSource"],
        });
        if let Some(send) = args.get("sendMode") {
            input["sendMode"] = send.clone();
        }
        let task = self.tasks()?.save_task(input).await;
        let task = task.map_err(|message| could_not("update scheduled task", &message))?;
        Ok(summary(&task, false))
    }

    async fn list(
        &self,
        caller: &Arc<Caller>,
        args: &Map<String, Value>,
    ) -> Result<Value, ToolError> {
        may_orchestrate(caller)?;
        let calling = self.services.load_caller(caller).await?;
        let project = id_argument(args, "projectId").or_else(|| calling.own("projectId"));
        let only = id_argument(args, "scheduledTaskId");
        let tasks = self.tasks()?.list_tasks().await;
        let tasks = tasks.map_err(|message| could_not("list scheduled tasks", &message))?;
        let tasks: Vec<Value> = tasks
            .iter()
            .filter(|task| project.is_none_or(|project| task["projectId"] == project))
            .filter(|task| only.is_none_or(|id| task["id"] == id))
            .map(|task| {
                let mut summary = summary(task, false);
                if only.is_none()
                    && let Some(fields) = summary.as_object_mut()
                {
                    fields.remove("prompt");
                }
                summary
            })
            .collect();
        Ok(json!({ "tasks": tasks }))
    }

    async fn delete(
        &self,
        caller: &Arc<Caller>,
        args: &Map<String, Value>,
    ) -> Result<Value, ToolError> {
        let calling = self.orchestrating(caller).await?;
        calling.not_linked("change this environment's scheduled tasks")?;
        let id = id_argument(args, "scheduledTaskId").unwrap_or_default();
        self.load(&calling, id).await?;
        let deleted = self.tasks()?.delete_task(id).await;
        deleted.map_err(|message| could_not("delete scheduled task", &message))?;
        Ok(json!({ "scheduledTaskId": id, "deleted": true }))
    }

    async fn run_now(
        &self,
        caller: &Arc<Caller>,
        args: &Map<String, Value>,
    ) -> Result<Value, ToolError> {
        const WHAT: &str = "change projects or environment settings";
        let calling = self.orchestrating(caller).await?;
        calling.not_linked(WHAT)?;
        calling.full_access(FULL_ACCESS, WHAT)?;
        let id = id_argument(args, "taskId").unwrap_or_default();
        let tasks = self.tasks()?;
        let listed = tasks.list_tasks().await.map_err(unavailable)?;
        if !listed.iter().any(|task| task["id"] == id) {
            return Err(invalid("The scheduled task was not found."));
        }
        let ran = tasks.run_task_now(id).await;
        let ran = ran.map_err(|message| refused("orchestration_error", message))?;
        let task = &ran.task;
        let mut result = json!({
            "taskId": task["id"],
            "threadId": ran.thread_id,
            "lastRunStatus": run_status(task),
            "lastRunError": task["lastRunError"],
            "runCount": task["runCount"],
            "nextRunAt": task["nextRunAt"],
        });
        if let Some(thread) = &ran.thread_id {
            let environment = self.services.environment_id().await?;
            let link = links::thread_link_for(caller, environment, thread.as_str(), "");
            result["link"] = link.into();
        }
        if task["lastRunQueued"] == true {
            result["lastRunQueued"] = true.into();
        }
        Ok(result)
    }
}

#[async_trait]
impl Tool for ScheduleTool {
    fn is_available(&self) -> bool {
        self.tasks.get().is_some()
    }

    async fn call(&self, call: ToolCall) -> Result<ToolOutput, ToolError> {
        let (caller, mut args) = (&call.caller, call.arguments);
        if let Some(schedule) = args.get_mut("schedule") {
            *schedule = decoded_schedule(schedule)?;
        }
        let args = &args;
        let (name, result) = match self.which {
            Which::Save => ("schedule_task", self.save(caller, args).await),
            Which::List => ("list_scheduled_tasks", self.list(caller, args).await),
            Which::Delete => ("delete_scheduled_task", self.delete(caller, args).await),
            Which::RunNow => ("run_scheduled_task_now", self.run_now(caller, args).await),
        };
        Ok(output(name, &result?))
    }
}

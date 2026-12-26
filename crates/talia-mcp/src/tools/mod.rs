//! The tools this crate brings itself. Each is one entry of upstream's toolkits
//! under `apps/server/src/mcp/toolkits`.

mod access;
mod background;
mod capabilities;
mod environment;
mod feedback;
mod forge;
mod guides;
mod handoff;
mod html;
mod import;
mod issues;
mod mcp_servers;
mod pending;
mod projects;
mod pull_requests;
mod report;
mod review_position;
mod routed;
mod schedules;
mod secret;
mod tasks;
mod themes;
mod threads;
mod user_action;
mod widgets;
mod workflows;
mod worktrees;

use std::sync::Arc;

use serde_json::{Map, Value, json};
use talia_app::{Feature, Registry};
use talia_kernel::{
    AttachmentTexts, DelegatedTasks, Dispatcher, EventSink, LinkedEnvironments, PageRenderer,
    Reads, Sessions, SettingsReader, ThreadWorktrees, WorkflowRuns, WorktreeRestore,
};
use talia_shell::ProjectShells;
use tokio::sync::OnceCell;
use tokio::sync::Semaphore;

use self::access::Services;
use self::routed::{Check, add_routed};
use self::tasks::{Task, TaskTool};
pub use self::widgets::WidgetToolsFeature;
use self::worktrees::{Worktree, WorktreeTool};
use crate::catalogue::DEFINITIONS;
use crate::preview_themes::PreviewThemes;
use crate::secrets::Secrets;
use crate::tool::{Tool, ToolCall, ToolError, ToolOutput, add_open_tool, add_tool};

/// What the tools here are made of.
fn services(app: &mut Registry) -> Arc<Services> {
    Arc::new(Services {
        store: app.needs(),
        env: app.needs(),
        options: app.needs(),
        reads: app.wants::<dyn Reads>(),
        dispatcher: app.wants::<dyn Dispatcher>(),
        sink: app.wants::<dyn EventSink>(),
        restore: app.wants::<dyn WorktreeRestore>(),
        texts: app.wants::<dyn AttachmentTexts>(),
        settings: app.wants::<dyn SettingsReader>(),
        projects: app.wants::<dyn ProjectShells>(),
        linked: app.wants::<dyn LinkedEnvironments>(),
        renderer: app.wants::<dyn PageRenderer>(),
        themes: app.wants::<PreviewThemes>(),
        environment_id: OnceCell::new(),
        history: Semaphore::new(access::HISTORY_READS),
    })
}

/// A tool that only an agent whose turn runs may call.
struct Acting<T> {
    services: Arc<Services>,
    tool: T,
}

#[async_trait::async_trait]
impl<T: Tool> Tool for Acting<T> {
    async fn call(&self, call: ToolCall) -> Result<ToolOutput, ToolError> {
        self.services.acting_caller(&call.caller).await?;
        self.tool.call(call).await
    }

    fn is_available(&self) -> bool {
        self.tool.is_available()
    }
}

/// Like [`add_tool`], for a tool of another feature that changes something
/// (`McpToolAccess.actsAsCaller`): an agent that no longer owns a run of its
/// thread is refused before it reaches the tool.
pub fn add_acting_tool(app: &mut Registry, name: &'static str, tool: impl Tool + 'static) {
    let services = services(app);
    add_tool(app, name, Acting { services, tool });
}

/// The tools that act on this server's threads. Those of a service nobody
/// brought are not offered.
pub struct AgentToolsFeature;

impl Feature for AgentToolsFeature {
    fn name(&self) -> &'static str {
        "agent-tools"
    }

    fn register(&self, app: &mut Registry) {
        let services = services(app);

        threads::register(app, &services);
        schedules::register(app, &services);
        pull_requests::register(app, &services);
        forge::register(app, &services);
        guides::register(app, &services);
        issues::register(app, &services);
        pending::register(app, &services);
        projects::register(app, &services);
        handoff::register(app, &services);
        environment::register(app, &services);
        mcp_servers::register(app, &services);
        themes::register(app, &services);
        feedback::register(app, &services);
        report::register(app, &services);
        import::register(app, &services);
        routed::register(app, &services);

        let tasks = app.wants::<dyn DelegatedTasks>();
        for (name, task) in [
            ("delegate_task", Task::Delegate),
            ("task_status", Task::Status),
            ("task_cancel", Task::Cancel),
        ] {
            let tool = TaskTool {
                services: Arc::clone(&services),
                tasks: tasks.clone(),
                task,
            };
            add_tool(app, name, tool);
        }

        let capabilities = capabilities::Capabilities {
            services: Arc::clone(&services),
            delegated: tasks.clone(),
        };
        add_routed(
            app,
            &services,
            "orchestrator_capabilities",
            Check::Reads,
            capabilities,
        );
        let worktrees = app.wants::<dyn ThreadWorktrees>();
        for (name, tool) in [
            ("t3_worktree_handoff", Worktree::Handoff),
            ("t3_worktree_status", Worktree::Status),
            // The others are about the worktree of the agent's own thread.
            ("t3_worktree_list", Worktree::List),
        ] {
            let tool = WorktreeTool {
                services: Arc::clone(&services),
                worktrees: worktrees.clone(),
                tool,
            };
            if tool.tool == Worktree::List {
                add_routed(app, &services, name, Check::Reads, tool);
            } else {
                add_tool(app, name, tool);
            }
        }

        let background_wait = background::BackgroundWait {
            services: Arc::clone(&services),
            reads: app.wants::<dyn Reads>(),
            sessions: app.wants::<dyn Sessions>(),
        };
        add_tool(app, "t3_background_wait", background_wait);

        let request_secret = secret::RequestSecret {
            services: Arc::clone(&services),
            secrets: app.wants::<Secrets>(),
        };
        add_tool(app, "request_secret", request_secret);

        let workflow = workflows::Workflows {
            services: Arc::clone(&services),
            runs: app.wants::<dyn WorkflowRuns>(),
        };
        // It checks every caller itself.
        add_open_tool(app, "t3_workflow", workflow);

        add_tool(app, "html_render", html::Render(Arc::clone(&services)));
        add_tool(app, "html_preview", html::Preview(Arc::clone(&services)));

        let own = Arc::clone(&services);
        add_tool(app, "send_to_user", move |call: ToolCall| {
            let services = Arc::clone(&own);
            async move { send_to_user(&services, &call).await }
        });
    }
}

/// The web app shows the message from the tool call itself.
async fn send_to_user(services: &Services, call: &ToolCall) -> Result<ToolOutput, ToolError> {
    services.acting_caller(&call.caller).await?;
    let result = json!({
        "sentMessage": call.arguments.get("message"),
        "message": "Shown to the user. Don't repeat it.",
    });
    Ok(output("send_to_user", &result))
}

/// A result as upstream encodes it: only the fields of the tool's output
/// schema, in its order.
fn output(tool: &str, result: &Value) -> ToolOutput {
    let definition = DEFINITIONS.iter().find(|it| it.name == tool);
    let schema = definition.and_then(|it| it.output_schema.as_ref());
    schema
        .map_or_else(|| result.clone(), |schema| shaped(schema, result))
        .into()
}

fn alternatives(schema: &Value) -> impl Iterator<Item = &Value> {
    ["anyOf", "oneOf"]
        .into_iter()
        .filter_map(|key| schema.get(key).and_then(Value::as_array))
        .flatten()
}

/// Whether the value may be meant by this branch of a union: every field the
/// branch asks for is there, and one with a fixed value has it.
fn fits(schema: &Value, value: &Value) -> bool {
    let Some(value) = value.as_object() else {
        return false;
    };
    let required = schema.get("required").and_then(Value::as_array);
    let Some(fields) = schema.get("properties").and_then(Value::as_object) else {
        return false;
    };
    required
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .all(|key| value.contains_key(key))
        && fields.iter().all(|(key, field)| {
            let allowed = field.get("enum").and_then(Value::as_array);
            match (value.get(key), allowed) {
                (Some(value), Some(allowed)) => allowed.contains(value),
                _ => true,
            }
        })
}

fn shaped(schema: &Value, value: &Value) -> Value {
    match value {
        Value::Object(fields) => {
            let Some(known) = schema.get("properties").and_then(Value::as_object) else {
                // A union, or an object of any keys.
                let branch = alternatives(schema).find(|branch| {
                    fits(branch, value) || alternatives(branch).any(|it| fits(it, value))
                });
                return branch.map_or_else(|| value.clone(), |branch| shaped(branch, value));
            };
            let mut ordered = Map::new();
            for (key, field) in known {
                if let Some(value) = fields.get(key) {
                    ordered.insert(key.clone(), shaped(field, value));
                }
            }
            Value::Object(ordered)
        }
        Value::Array(items) => {
            let of = |schema: &Value| schema.get("items").cloned();
            let item = of(schema).or_else(|| alternatives(schema).find_map(of));
            let Some(item) = item else {
                return value.clone();
            };
            items.iter().map(|value| shaped(&item, value)).collect()
        }
        _ => value.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_result_has_the_fields_of_its_schema_in_that_order() {
        let schema = json!({
            "type": "object",
            "properties": {
                "id": { "type": "string" },
                "rows": { "type": "array", "items": {
                    "type": "object", "properties": { "a": {}, "b": {} },
                } },
                "icon": { "anyOf": [
                    { "type": "object", "required": ["kind", "emoji"], "properties": {
                        "kind": { "enum": ["emoji"] }, "emoji": {},
                    } },
                    { "type": "object", "required": ["kind", "name"], "properties": {
                        "kind": { "enum": ["symbol"] }, "name": {},
                    } },
                    { "type": "null" },
                ] },
                "missing": {},
            },
        });
        let value = json!({
            "icon": { "name": "x", "kind": "symbol", "more": 1 },
            "rows": [{ "b": 1, "a": 2, "c": 3 }],
            "id": "1",
            "other": true,
        });
        assert_eq!(
            talia_json::stringify(&shaped(&schema, &value)),
            r#"{"id":"1","rows":[{"a":2,"b":1}],"icon":{"kind":"symbol","name":"x"}}"#
        );
    }
}

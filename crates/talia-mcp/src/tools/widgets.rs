//! `t3_widget_set`, `t3_widget_list` and `t3_widget_delete` (`toolkits/homeWidgets`): the
//! widgets of the Home Screen of the user's phone, which `talia-widgets` keeps. Upstream serves
//! them only behind the `home_widgets` flag of `T3CODE_FEATURE_FLAGS` (`FeatureFlags.ts`).

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::{Feature, Registry, Want};
use talia_prims::feature_flags::{self, FeatureFlags, InvalidFlags};
use talia_provider::McpCapability;
use talia_widgets::{WidgetError, Widgets};

use super::access::{Services, unavailable};
use super::{output, services};
use crate::tool::{Tool, ToolCall, ToolError, ToolOutput, add_open_tool};

const PLACEMENT: &str = "Saved. On their phone, the user long-presses the Home Screen, adds the T3 Code widget, and picks this one by title. It updates when the T3 Code app syncs.";

/// What work that a link started hears it cannot do.
const CHANGES: &str = "change this environment's Home Screen widgets";

#[derive(Clone, Copy)]
enum Which {
    Set,
    List,
    Delete,
}

struct WidgetTool {
    services: Arc<Services>,
    widgets: Want<Widgets>,
    which: Which,
}

impl WidgetTool {
    /// `McpToolAccess.writes`: a credential that controls threads, an agent whose turn runs,
    /// and no work a link started.
    async fn writes(&self, call: &ToolCall) -> Result<(), ToolError> {
        if !call.caller.may(McpCapability::Orchestration) {
            return Err(ToolError::orchestrator(
                "capability_denied",
                "This credential cannot control threads.",
            ));
        }
        let calling = self.services.acting_caller(&call.caller).await?;
        calling.not_linked(CHANGES)
    }
}

fn refused(error: WidgetError) -> ToolError {
    ToolError::orchestrator("invalid_request", error.message)
}

#[async_trait]
impl Tool for WidgetTool {
    async fn call(&self, mut call: ToolCall) -> Result<ToolOutput, ToolError> {
        let Some(widgets) = self.widgets.get() else {
            return Err(unavailable("This server keeps no widgets."));
        };
        let id = call.arguments.get("id").and_then(Value::as_str);
        let id = id.map(str::to_owned);
        let (name, result) = match self.which {
            Which::List => {
                let list = widgets.list().await.map_err(refused)?;
                ("t3_widget_list", json!({ "widgets": list }))
            }
            Which::Set => {
                self.writes(&call).await?;
                let thread = call.caller.thread_id().map(|id| id.as_str().to_owned());
                let content = json!({
                    "title": call.arguments.shift_remove("title"),
                    "elements": call.arguments.shift_remove("elements"),
                });
                let widget = widgets.set(id, content, thread).await.map_err(refused)?;
                let saved = json!({ "widget": widget, "placement": PLACEMENT });
                ("t3_widget_set", saved)
            }
            Which::Delete => {
                self.writes(&call).await?;
                let id = id.unwrap_or_default();
                let deleted = widgets.delete(id).await.map_err(refused)?;
                ("t3_widget_delete", deleted)
            }
        };
        Ok(output(name, &result))
    }

    fn is_available(&self) -> bool {
        self.widgets.get().is_some()
    }
}

/// The widget tools, when the flag is on.
pub struct WidgetToolsFeature {
    flags: Result<FeatureFlags, InvalidFlags>,
}

impl WidgetToolsFeature {
    /// `flags` is the value of `T3CODE_FEATURE_FLAGS`.
    #[must_use]
    pub fn new(flags: Option<&str>) -> Self {
        Self {
            flags: feature_flags::parse(flags),
        }
    }
}

impl Default for WidgetToolsFeature {
    fn default() -> Self {
        Self::new(std::env::var(feature_flags::VARIABLE).ok().as_deref())
    }
}

impl Feature for WidgetToolsFeature {
    fn name(&self) -> &'static str {
        "widget-tools"
    }

    fn register(&self, app: &mut Registry) {
        match &self.flags {
            Ok(flags) if flags.home_widgets => {}
            Ok(_) => return,
            // Said once, here: the other readers of the list only go without it.
            Err(invalid) => {
                tracing::warn!("{invalid}");
                return;
            }
        }
        let services = services(app);
        for (name, which) in [
            ("t3_widget_set", Which::Set),
            ("t3_widget_list", Which::List),
            ("t3_widget_delete", Which::Delete),
        ] {
            let tool = WidgetTool {
                services: Arc::clone(&services),
                widgets: app.wants(),
                which,
            };
            add_open_tool(app, name, tool);
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::Value;
    use talia_prims::feature_flags::parse;

    #[test]
    fn reads_the_flags_as_upstream_does() {
        let recorded: Value =
            serde_json::from_str(include_str!("../../tests/fixtures/wire/widget-tools.json"))
                .unwrap();
        let cases = recorded["flags"].as_array().unwrap();
        assert!(cases.len() > 20);
        for case in cases {
            let flags = parse(case[0].as_str()).unwrap_or_default();
            assert_eq!(flags.home_widgets, case[1], "{}", case[0]);
            assert_eq!(flags.secret_providers, case[2], "{}", case[0]);
            let app = flags.github_app_client_id.as_deref();
            assert_eq!(app, case[3].as_str(), "{}", case[0]);
        }
    }
}

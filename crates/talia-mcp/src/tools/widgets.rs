//! `t3_widget_set`, `t3_widget_list` and `t3_widget_delete` (`toolkits/homeWidgets`): the
//! widgets of the Home Screen of the user's phone, which `talia-widgets` keeps. Upstream serves
//! them only behind the `home_widgets` flag of `T3CODE_FEATURE_FLAGS` (`FeatureFlags.ts`).

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::{Feature, Registry, Want};
use talia_prims::js;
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
    /// `McpToolAccess.writes`: an agent whose turn runs, and no work a link started.
    async fn writes(&self, call: &ToolCall) -> Result<(), ToolError> {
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

/// `home_widgets` of a `name,name=value` list: a bare name is on, a later entry wins, and one
/// value that is no switch turns every flag off.
fn home_widgets(list: Option<&str>) -> bool {
    let truth = |word: &str| match word {
        "true" | "yes" | "on" | "1" | "y" => Some(true),
        "false" | "no" | "off" | "0" | "n" => Some(false),
        _ => None,
    };
    // An empty value is as good as none.
    let mut switches = [("secret_providers", ""), ("home_widgets", "")];
    for entry in list.unwrap_or_default().split(',') {
        let (name, value) = entry.split_once('=').unwrap_or((entry, "true"));
        let name = js::trim(name);
        if let Some(switch) = switches.iter_mut().find(|(known, _)| *known == name) {
            switch.1 = js::trim(value);
        }
    }
    let bad = |(_, value): &(_, &str)| !value.is_empty() && truth(value).is_none();
    !switches.iter().any(bad) && truth(switches[1].1) == Some(true)
}

/// The widget tools, when the flag is on.
pub struct WidgetToolsFeature {
    on: bool,
}

impl WidgetToolsFeature {
    /// `flags` is the value of `T3CODE_FEATURE_FLAGS`.
    #[must_use]
    pub fn new(flags: Option<&str>) -> Self {
        Self {
            on: home_widgets(flags),
        }
    }
}

impl Default for WidgetToolsFeature {
    fn default() -> Self {
        Self::new(std::env::var("T3CODE_FEATURE_FLAGS").ok().as_deref())
    }
}

impl Feature for WidgetToolsFeature {
    fn name(&self) -> &'static str {
        "widget-tools"
    }

    fn register(&self, app: &mut Registry) {
        if !self.on {
            return;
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

    #[test]
    fn reads_the_flag_as_upstream_does() {
        let recorded: Value =
            serde_json::from_str(include_str!("../../tests/fixtures/wire/widget-tools.json"))
                .unwrap();
        let cases = recorded["flags"].as_array().unwrap();
        assert!(cases.len() > 10);
        for case in cases {
            let on = super::home_widgets(case[0].as_str());
            assert_eq!(on, case[1].as_bool().unwrap(), "{}", case[0]);
        }
    }
}

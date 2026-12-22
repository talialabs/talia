//! `t3_environment_read` and `t3_environment_preferences_update`: what this
//! server is, how loaded its computer is, and the preferences an agent may
//! change.

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Map, Value, json};
use talia_app::{Environment, Registry, Want};
use talia_contracts::ServerSettings;
use talia_kernel::{HostMachine, SettingsWriter};

use super::access::{Services, unavailable};
use super::output;
use super::routed::{Check, add_routed};
use super::threads::cut;
use crate::tool::{Tool, ToolCall, ToolError, ToolOutput};

/// Code points of the writing instructions an agent is shown.
const INSTRUCTIONS: usize = 4000;

#[derive(Clone, Copy)]
enum Which {
    Read,
    Update,
}

struct Preferences {
    services: Arc<Services>,
    environment: Want<dyn Environment>,
    machine: Want<dyn HostMachine>,
    writer: Want<dyn SettingsWriter>,
    which: Which,
}

pub(super) fn register(app: &mut Registry, services: &Arc<Services>) {
    for (name, which, check) in [
        ("t3_environment_read", Which::Read, Check::Reads),
        (
            "t3_environment_preferences_update",
            Which::Update,
            Check::Settings,
        ),
    ] {
        let tool = Preferences {
            services: Arc::clone(services),
            environment: app.wants(),
            machine: app.wants(),
            writer: app.wants(),
            which,
        };
        add_routed(app, services, name, check, tool);
    }
}

/// `preferences`: the part of the settings an agent sees.
fn shown(settings: &ServerSettings) -> Result<Value, ToolError> {
    let all = serde_json::to_value(settings).map_err(unavailable)?;
    let held = |key: &str| all.get(key).cloned().unwrap_or_default();
    let mut style = held("sourceControlWritingStyle");
    if let Some(style) = style.as_object_mut() {
        let text = style.get("customInstructions").and_then(Value::as_str);
        let (text, truncated) = cut(text.unwrap_or_default(), INSTRUCTIONS);
        let text = text.to_owned();
        style.insert("customInstructions".into(), json!(text));
        style.insert("truncated".into(), json!(truncated));
    }
    Ok(json!({
        "environmentName": held("environmentName"),
        "defaultThreadEnvMode": held("defaultThreadEnvMode"),
        "newWorktreesStartFromOrigin": held("newWorktreesStartFromOrigin"),
        "enableProviderUpdateChecks": held("enableProviderUpdateChecks"),
        "backgroundActivity": { "profile": held("backgroundActivity")["profile"] },
        "sourceControlWritingStyle": style,
    }))
}

impl Preferences {
    async fn read(&self) -> Result<Value, ToolError> {
        let environment = self.environment.get();
        let environment = environment.ok_or_else(|| unavailable("no environment"))?;
        let described = environment.descriptor().await.map_err(unavailable)?;
        let settings = self.services.settings.get();
        let settings = settings.ok_or_else(|| unavailable("no settings"))?;
        let mut answer = Map::new();
        for key in ["environmentId", "label", "serverVersion", "platform"] {
            let value = described.get(key).cloned().unwrap_or_default();
            answer.insert(key.into(), value);
        }
        answer.insert("preferences".into(), shown(&settings.current())?);
        if let Some(machine) = self.machine.get()
            && let Some(machine) = machine.machine().await
        {
            answer.insert("machine".into(), machine);
        }
        Ok(Value::Object(answer))
    }

    async fn update(&self, patch: &Map<String, Value>) -> Result<Value, ToolError> {
        let writer = self.writer.get();
        let writer = writer.ok_or_else(|| unavailable("no settings"))?;
        let settings = writer.update(Value::Object(patch.clone())).await;
        shown(&*settings.map_err(unavailable)?)
    }
}

#[async_trait]
impl Tool for Preferences {
    fn is_available(&self) -> bool {
        match self.which {
            Which::Read => self.services.settings.get().is_some(),
            Which::Update => self.writer.get().is_some(),
        }
    }

    async fn call(&self, call: ToolCall) -> Result<ToolOutput, ToolError> {
        match self.which {
            Which::Read => {
                self.services.caller(&call.caller).await?;
                let answer = self.read().await?;
                Ok(output("t3_environment_read", &answer))
            }
            Which::Update => {
                let answer = self.update(&call.arguments).await?;
                Ok(output("t3_environment_preferences_update", &answer))
            }
        }
    }
}

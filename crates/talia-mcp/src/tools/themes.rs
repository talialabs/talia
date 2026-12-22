//! `t3_theme_read` and `t3_theme_set` (`toolkits/theme`): the look of the app
//! itself. `talia-themes` publishes the themes and keeps the defaults.

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Map, Value, json};
use talia_app::{Registry, Want};
use talia_kernel::{EnvironmentThemes, ThemeRefusal};

use super::access::{Services, unavailable};
use super::output;
use super::routed::{Check, add_routed};
use crate::tool::{Tool, ToolCall, ToolError, ToolOutput};

#[derive(Clone, Copy)]
enum Which {
    Read,
    Set,
}

struct Theme {
    services: Arc<Services>,
    themes: Want<dyn EnvironmentThemes>,
    which: Which,
}

pub(super) fn register(app: &mut Registry, services: &Arc<Services>) {
    for (name, which, check) in [
        ("t3_theme_read", Which::Read, Check::Reads),
        // It changes what every client of this environment shows.
        ("t3_theme_set", Which::Set, Check::Settings),
    ] {
        let tool = Theme {
            services: Arc::clone(services),
            themes: app.wants(),
            which,
        };
        add_routed(app, services, name, check, tool);
    }
}

fn refused(error: ThemeRefusal) -> ToolError {
    match error {
        ThemeRefusal::Refused(why) => ToolError::orchestrator("invalid_request", why),
        ThemeRefusal::Failed(why) => unavailable(why),
    }
}

/// What `t3_theme_read` says of what the themes answered.
fn shown(found: &Value) -> Value {
    let published = found["themes"].as_array().map(Vec::as_slice);
    let published: Vec<Value> = published
        .unwrap_or_default()
        .iter()
        .map(|theme| {
            json!({
                "id": theme["id"],
                "name": theme["name"],
                "hasCss": theme["css"].as_str().is_some_and(|css| !css.is_empty()),
                "hasBackground": !theme["background"].is_null(),
            })
        })
        .collect();
    let mut shown = json!({
        "current": found["current"],
        "sidebarRowLayout": found["sidebarRowLayout"],
        "builtIn": found["builtIn"],
        "published": published,
        "themesDir": found["themesDir"],
        "guide": found["guide"],
    });
    if let Some(theme) = found["theme"].as_object() {
        let mut theme = theme.clone();
        theme.shift_remove("id");
        theme.shift_remove("background");
        shown["theme"] = theme.into();
    }
    shown
}

/// What `t3_theme_set` asks of the themes, and what it answers when done.
fn asked(arguments: &Map<String, Value>) -> Result<(Value, Value), ToolError> {
    let has = |key| arguments.contains_key(key);
    let named = has("themeId");
    if (!named && has("theme")) || (!named && !has("appearance") && !has("sidebarRowLayout")) {
        let why = "Give `themeId`, `appearance`, `sidebarRowLayout`, or several. `theme` needs a `themeId`.";
        return Err(ToolError::orchestrator("invalid_request", why));
    }
    let mut done = Map::new();
    for key in ["themeId", "appearance"] {
        if let Some(value) = arguments.get(key) {
            done.insert(key.to_owned(), value.clone());
        }
    }
    done.insert("published".to_owned(), has("theme").into());
    Ok((Value::Object(arguments.clone()), done.into()))
}

#[async_trait]
impl Tool for Theme {
    fn is_available(&self) -> bool {
        self.themes.get().is_some()
    }

    async fn call(&self, call: ToolCall) -> Result<ToolOutput, ToolError> {
        let themes = self.themes.get();
        let themes = themes.ok_or_else(|| unavailable("no themes"))?;
        match self.which {
            Which::Read => {
                self.services.caller(&call.caller).await?;
                let id = call.arguments.get("themeId").and_then(Value::as_str);
                let found = themes.read(id).await.map_err(refused)?;
                Ok(output("t3_theme_read", &shown(&found)))
            }
            Which::Set => {
                let (input, done) = asked(&call.arguments)?;
                themes.apply(input).await.map_err(refused)?;
                Ok(output("t3_theme_set", &done))
            }
        }
    }
}

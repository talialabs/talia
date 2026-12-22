//! Pi's slash commands and skills (`commands.ts`).

use serde_json::{Value, json};
use talia_prims::js;

/// `/compact`, with what follows it (`parsePiCompactCommand`).
pub fn parse_compact(message: &str) -> Option<Option<String>> {
    let rest = js::trim(message).strip_prefix("/compact")?;
    if rest.is_empty() {
        return Some(None);
    }
    if !rest.chars().next().is_some_and(js::is_js_whitespace) {
        return None;
    }
    let instructions = js::trim(rest);
    Some((!instructions.is_empty()).then(|| instructions.to_owned()))
}

/// Pi's list omits the builtins of its own screen; `/compact` is sent as the
/// protocol's command.
pub fn with_builtins(commands: Vec<Value>) -> Vec<Value> {
    let compact = json!({
        "name": "compact",
        "description": "Summarize the conversation and reduce context usage",
        "input": { "hint": "Optional instructions" },
    });
    std::iter::once(compact)
        .chain(commands.into_iter().filter(|it| it["name"] != "compact"))
        .collect()
}

/// A value of a command that says something.
fn said<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    let text = js::trim(value.get(key)?.as_str()?);
    (!text.is_empty()).then_some(text)
}

fn scope(scope: &str) -> &str {
    match js::to_lower_case(js::trim(scope)).as_str() {
        "global" | "personal" => "user",
        "workspace" | "local" => "project",
        _ => scope,
    }
}

/// The slash commands and the skills of `get_commands`.
pub fn discovered(data: &Value) -> (Vec<Value>, Vec<Value>) {
    let (mut commands, mut skills) = (Vec::new(), Vec::new());
    for command in data["commands"].as_array().into_iter().flatten() {
        let Some(name) = said(command, "name") else {
            continue;
        };
        let description = said(command, "description");
        if said(command, "source") != Some("skill") {
            let mut out = json!({ "name": name });
            if let Some(description) = description {
                out["description"] = description.into();
            }
            commands.push(out);
            continue;
        }
        let name = name.strip_prefix("skill:").unwrap_or(name);
        if name.is_empty() {
            continue;
        }
        let source = &command["sourceInfo"];
        let interface = &command["interface"];
        let path = said(source, "path")
            .or_else(|| said(command, "path"))
            .map_or_else(|| format!("pi:skill:{name}"), str::to_owned);
        let mut out = json!({ "name": name, "path": path, "enabled": true });
        let mut set = |key: &str, value: Option<&str>| {
            if let Some(value) = value {
                out[key] = value.into();
            }
        };
        set("description", description);
        set(
            "scope",
            said(source, "scope")
                .or_else(|| said(command, "location"))
                .map(scope),
        );
        set(
            "displayName",
            said(command, "displayName")
                .or_else(|| said(source, "displayName"))
                .or_else(|| said(interface, "displayName")),
        );
        set(
            "shortDescription",
            said(command, "shortDescription")
                .or_else(|| said(source, "shortDescription"))
                .or_else(|| said(interface, "shortDescription")),
        );
        skills.push(out);
    }
    (commands, skills)
}

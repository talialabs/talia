//! Instances talia does not run: every driver but Claude, listed as upstream
//! lists it while it is off, and the ones nobody can run.

use std::sync::OnceLock;

use serde_json::{Map, Value, json};
use talia_claude::launch;

use crate::config::Instance;
use crate::host::Host;

/// By driver, from upstream's server (`tests/oracle/server-config.mjs`).
fn templates() -> &'static Map<String, Value> {
    static TEMPLATES: OnceLock<Map<String, Value>> = OnceLock::new();
    TEMPLATES.get_or_init(|| {
        serde_json::from_str(include_str!("../data/disabled.json"))
            .expect("the embedded templates are generated and tested")
    })
}

fn continuation_key(host: &Host, instance: &Instance) -> String {
    let driver = instance.driver();
    if driver != "codex" {
        return format!("{driver}:instance:{}", instance.id.as_str());
    }
    let configured = instance.config("homePath").and_then(Value::as_str);
    let home = match configured.map(talia_prims::js::trim) {
        Some(path) if !path.is_empty() => launch::expand_home(path, &host.home()),
        _ => host.home().join(".codex").display().to_string(),
    };
    format!("codex:home:{}", launch::resolve(None, &home).display())
}

/// The snapshot of an instance of a driver upstream has and talia has not.
pub fn snapshot(host: &Host, instance: &Instance, now: i64) -> Value {
    let Some(Value::Object(template)) = templates().get(instance.driver()) else {
        return unavailable(instance, &reason_for(instance.driver()), now);
    };
    let mut out = json!({
        "instanceId": instance.id.as_str(),
        "driver": instance.driver(),
        "continuation": {"groupKey": continuation_key(host, instance)},
        "checkedAt": crate::iso(now),
    });
    for (key, value) in template {
        out[key.as_str()] = value.clone();
    }
    if let Some(name) = instance.display_name() {
        out["displayName"] = name.into();
    }
    if let Some(color) = instance.accent_color() {
        out["accentColor"] = color.into();
    }
    let binary = instance
        .config("binaryPath")
        .and_then(Value::as_str)
        .map_or("", talia_prims::js::trim);
    match instance.driver() {
        "codex" => out["setup"]["canInstall"] = matches!(binary, "" | "codex").into(),
        "antigravity" => out["setup"]["canInstall"] = binary.is_empty().into(),
        _ => {}
    }
    if out.get("versionAdvisory").is_some() {
        out["versionAdvisory"]["checkedAt"] = crate::iso(now).into();
    }
    out
}

fn reason_for(driver: &str) -> String {
    if driver == "grok" {
        "The legacy Grok Build ACP integration was retired. You can read existing threads and start new work with Grok Build.".to_owned()
    } else {
        format!("Driver '{driver}' is not registered in this build.")
    }
}

/// `buildUnavailableProviderSnapshot`, for an instance nothing can run.
pub fn unavailable(instance: &Instance, reason: &str, now: i64) -> Value {
    let name = instance.display_name().unwrap_or(match instance.driver() {
        "grok" => "Grok Build (legacy ACP)",
        "claudeAgent" => "Claude",
        driver => driver,
    });
    let mut out = json!({
        "instanceId": instance.id.as_str(),
        "driver": instance.driver(),
        "displayName": name,
        "enabled": false,
        "installed": false,
        "version": null,
        "status": "disabled",
        "auth": {"status": "unknown"},
        "checkedAt": crate::iso(now),
        "message": reason,
        "availability": "unavailable",
        "unavailableReason": reason,
        "models": [],
        "slashCommands": [],
        "skills": [],
    });
    if let Some(color) = instance.accent_color() {
        out["accentColor"] = color.into();
    }
    out
}

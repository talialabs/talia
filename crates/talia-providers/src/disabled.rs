//! Instances talia does not run: every driver but Claude, listed as upstream
//! lists it while it is off or, when the settings have it on, as one that does
//! not work, and the ones nobody can run.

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
    // The web app reads the settings to see what is on, and gives a new thread
    // the first such agent whose status is not "error".
    if instance.enabled() {
        // Not every driver has a name of its own: an ACP agent's is its instance's.
        let name = template.get("displayName").and_then(Value::as_str);
        let name = name
            .or(instance.display_name())
            .unwrap_or(instance.driver());
        out["enabled"] = true.into();
        out["status"] = "error".into();
        out["message"] = if instance.driver() == "cursor" {
            // Upstream carries its program (`@cursor/sdk`) with it, so it is
            // never "not found": talia has no driver for it.
            out["installed"] = true.into();
            format!("{name} does not run in talia yet.").into()
        } else {
            format!("{name} is not available on this server yet.").into()
        };
    }
    if let Some(name) = instance.display_name() {
        out["displayName"] = name.into();
    }
    if let Some(color) = instance.accent_color() {
        out["accentColor"] = color.into();
    }
    // Sign-in is not built for these, nor any installation but OpenAI's script,
    // so the app must offer no other. For Cursor it reads "cannot sign in" as
    // "an API key is set" and says so, hence nothing at all there.
    if instance.driver() == "cursor" {
        if let Some(out) = out.as_object_mut() {
            out.shift_remove("setup");
        }
    } else if out.get("setup").is_some() {
        out["setup"]["canAuthenticate"] = false.into();
        let path = instance.config("binaryPath").and_then(Value::as_str);
        let managed = instance.config("setupMode").and_then(Value::as_str) == Some("managed");
        out["setup"]["canInstall"] = (instance.driver() == "codex"
            && !managed
            && matches!(path.map(str::trim), None | Some("" | "codex")))
        .into();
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config;

    #[test]
    fn an_agent_that_is_on_but_cannot_run_is_an_error() {
        let host = Host::current("/nowhere".into());
        let listed = |driver: &str| {
            let instances = config::instances(&config::default_settings());
            let instance = instances.iter().find(|one| one.driver() == driver);
            snapshot(&host, instance.expect("a built-in instance"), 0)
        };
        let codex = listed("codex");
        assert_eq!(codex["enabled"], true);
        assert_eq!(codex["status"], "error");
        assert_eq!(
            codex["message"],
            "Codex is not available on this server yet."
        );
        let cursor = listed("cursor");
        assert_eq!(cursor["enabled"], false);
        assert_eq!(cursor["status"], "disabled");
    }

    #[test]
    fn a_grok_build_account_that_was_added_says_that_it_does_not_run() {
        let host = Host::current("/nowhere".into());
        // As the web app's "Add provider" writes it.
        let settings = serde_json::from_value(json!({"providerInstances": {
            "cursor_work": {"driver": "cursor", "enabled": true, "displayName": "Work"},
        }}))
        .expect("settings with an added account");
        let instances = config::instances(&settings);
        let added = instances
            .iter()
            .find(|one| one.id.as_str() == "cursor_work");
        let listed = snapshot(&host, added.expect("the added account"), 0);
        assert_eq!(listed["status"], "error");
        assert_eq!(listed["message"], "Grok Build does not run in talia yet.");
        // Without this the settings page reads "Not found".
        assert_eq!(listed["installed"], true);
        assert_eq!(listed["displayName"], "Work");
        assert_eq!(listed.get("setup"), None);
    }

    #[test]
    fn an_acp_agent_that_is_on_is_listed_and_named_by_its_instance() {
        let host = Host::current("/nowhere".into());
        let settings = serde_json::from_value(json!({"providerInstances": {
            "devReplay": {"driver": "acpRegistry", "displayName": "Replay"},
            "unnamed": {"driver": "acpRegistry"},
        }}))
        .expect("settings with two ACP agents");
        let instances = config::instances(&settings);
        let message = |id: &str| {
            let instance = instances.iter().find(|one| one.id.as_str() == id);
            snapshot(&host, instance.expect("the instance"), 0)["message"].clone()
        };
        assert_eq!(
            message("devReplay"),
            "Replay is not available on this server yet."
        );
        assert_eq!(
            message("unnamed"),
            "acpRegistry is not available on this server yet."
        );
    }

    #[test]
    fn nothing_offers_to_sign_in_and_only_codex_to_install() {
        let host = Host::current("/nowhere".into());
        let instances = config::instances(&config::default_settings());
        // Claude's are not made here (`claude/mod.rs`).
        for instance in instances
            .iter()
            .filter(|one| one.driver() != config::CLAUDE)
        {
            let listed = snapshot(&host, instance, 0);
            match listed.get("setup") {
                Some(setup) => {
                    let codex = instance.driver() == "codex";
                    let off = json!({"canAuthenticate": false, "canInstall": codex});
                    assert_eq!(setup, &off, "{}", instance.driver());
                }
                None => assert_eq!(listed["driver"], "cursor"),
            }
        }
    }
}

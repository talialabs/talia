//! Made-up data for pictures of the settings, the limits and the other things this area draws.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use talia_native_client::first_run::Local;
use talia_native_client::time::Millis;
use talia_native_client::usage::iso;

use crate::app::settings::{Choice, Page};
use crate::app::{App, Main};
use crate::scenes::{self, NOW};

const MINUTE: Millis = 60_000;

fn at(minutes: Millis) -> String {
    jiff_time(NOW + minutes * MINUTE)
}

/// `NOW` and minutes around it as the server writes times; `NOW` is 2026-12-21 12:00 UTC.
fn jiff_time(millis: Millis) -> String {
    let minutes = (millis - NOW) / MINUTE + 12 * 60;
    let day = 21 + minutes.div_euclid(24 * 60);
    let minute = minutes.rem_euclid(24 * 60);
    format!(
        "2026-12-{day:02}T{:02}:{:02}:00.000Z",
        minute / 60,
        minute % 60
    )
}

fn window(id: &str, kind: &str, label: &str, used: u8, resets: Millis, length: u32) -> Value {
    json!({"id": id, "kind": kind, "label": label, "usedPercent": used,
        "resetsAt": at(resets), "windowDurationMins": length})
}

/// The page of providers with everything the list can say of one, or with the first one open.
pub fn providers(app: &mut App, dark: bool, open: bool) {
    page(app, dark, Page::Providers);
    let Some(main) = app.main_mut() else { return };
    if open {
        main.show_provider("codex");
        return;
    }
    let mut config = config(46);
    let more = json!([
        {"instanceId": "claude_work", "driver": "claudeAgent", "displayName": "Work",
         "accentColor": "#16a34a", "enabled": true, "installed": true, "status": "error",
         "version": "2.1.0", "auth": {"status": "unauthenticated"}, "models": [],
         "message": "Claude is not signed in. Sign in on this page, or run the login command of \
    the program in a terminal on this machine, and then check the state of this provider again."},
        {"instanceId": "opencode", "driver": "opencode", "enabled": true, "installed": true,
         "status": "warning", "version": "0.9.2", "auth": {"status": "unknown"}, "models": [],
         "message": "The program answered late.",
         "compatibilityAdvisory": {"status": "unsupported", "recommendedVersion": "1.4.0"}},
        {"instanceId": "cursor", "driver": "cursor", "enabled": true, "installed": true,
         "status": "ready", "version": "1.0.3", "auth": {"status": "authenticated"}, "models": [],
         "versionAdvisory": {"status": "outdated", "latestVersion": "1.1.0"}},
        {"instanceId": "antigravity", "driver": "antigravity", "enabled": false,
         "installed": true, "status": "disabled", "auth": {"status": "unknown"}, "models": []}
    ]);
    if let (Some(all), Some(more)) = (config["providers"].as_array_mut(), more.as_array()) {
        all.extend(more.iter().cloned());
    }
    main.set_config(&config);
}

/// The configuration of a server with two providers, `session` percent of Claude's session spent.
#[must_use]
pub fn config(session: u8) -> Value {
    json!({
        "providers": [
            {"instanceId": "claudeAgent", "driver": "claudeAgent", "enabled": true,
             "installed": true, "status": "ready", "version": "2.1.0",
             "auth": {"status": "authenticated", "label": "Max", "email": "keeper@example.com"},
             "models": [{"slug": "claude-opus-5-5", "name": "Claude Opus 5.5", "isDefault": true,
                         "capabilities": {"optionDescriptors": [{"id": "effort", "label": "Effort",
                            "type": "select", "options": [{"id": "low", "label": "Low"},
                            {"id": "medium", "label": "Medium", "isDefault": true},
                            {"id": "high", "label": "High"}]}]}},
                        {"slug": "claude-sonnet-5-5", "name": "Claude Sonnet 5.5"}],
             "usageLimits": {"checkedAt": at(-1), "windows": [
                window("five_hour", "session", "Session", session, 95, 300),
                window("seven_day", "weekly", "Weekly", 41, 3 * 24 * 60, 10_080),
                window("seven_day_fable", "weekly", "Weekly · Fable", 12, 3 * 24 * 60, 10_080),
             ]}},
            {"instanceId": "codex", "driver": "codex", "enabled": true, "installed": true,
             "status": "ready", "auth": {"status": "authenticated", "label": "ChatGPT Plus Subscription"},
             "models": [{"slug": "gpt-6-sol", "name": "GPT-6 Sol", "isDefault": true}]}
        ],
        "settings": {"defaultRuntimeMode": "full-access",
            "textGenerationModelSelection": {"instanceId": "codex", "model": "gpt-6-luna"}}
    })
}

pub fn limits(app: &mut App, dark: bool, session: u8) {
    scenes::tools(app, dark);
    if let Some(main) = app.main_mut() {
        main.set_config(&config(session));
        // The thread's model is one the configuration has.
        main.choose_model("claudeAgent", "claude-opus-5-5");
    }
}

/// Several accounts of one provider, one of them a connection without limits.
fn several(main: &mut Main, now: Millis) {
    let mut config = config(86);
    // From the app's own clock, which is not that of the scenes where they are drawn into a file.
    for (index, minutes) in [95, 3 * 24 * 60, 3 * 24 * 60].into_iter().enumerate() {
        config["providers"][0]["usageLimits"]["windows"][index]["resetsAt"] =
            json!(iso(now + minutes * MINUTE));
    }
    let first = config["providers"][0].clone();
    let mut second = first.clone();
    second["instanceId"] = json!("claude_spare");
    second["displayName"] = json!("Spare");
    second["accentColor"] = json!("#3b82f6");
    second["auth"]["email"] = json!("spare@example.com");
    second["usageLimits"]["resetCredits"] = json!({"availableCount": 1});
    let mut third = first;
    third["instanceId"] = json!("claude_key");
    third["displayName"] = json!("Key");
    third["auth"] = json!({"status": "authenticated", "type": "apiKey"});
    third["usageLimits"] = json!({"checkedAt": at(-1), "windows": [],
        "unavailable": {"reason": "unsupported"},
        "externalUsage": {"url": "https://example.com/usage"}});
    if let Some(providers) = config["providers"].as_array_mut() {
        providers.extend([second, third]);
    }
    main.set_config(&config);
}

/// `/usage-limits`: the limits over the message field.
pub fn limits_panel(app: &mut App, dark: bool) {
    limits(app, dark, 86);
    let now = app.time();
    if let Some(main) = app.main_mut() {
        several(main, now);
        main.open_limits_panel();
    }
}

/// The list of the projects that a page can be for, open: with so many it has a search field.
pub fn projects_list(app: &mut App, dark: bool) {
    page(app, dark, Page::Threads);
    let Some(main) = app.main_mut() else {
        return;
    };
    let shell = Arc::make_mut(&mut main.view.shell);
    let names = [
        "Breakwater",
        "Ferry times",
        "Keeper's log",
        "Pier lights",
        "Radio room",
        "Tide tables",
    ];
    for name in names {
        let Some(first) = shell.projects.first() else {
            return;
        };
        let mut more = (**first).clone();
        let id = name.to_lowercase().replace([' ', '\''], "-");
        more.workspace_root = format!("/home/keeper/code/{id}");
        more.id = id;
        name.clone_into(&mut more.title);
        shell.projects.push(Arc::new(more));
    }
    main.toggle_choice(Choice::Scope);
}

/// The settings page over the window.
pub fn page(app: &mut App, dark: bool, page: Page) {
    limits(app, dark, 46);
    if let Some(main) = app.main_mut() {
        main.open_settings(page);
    }
}

/// Asked before the server of this computer is stopped. None is looked after.
pub fn local_environment(app: &mut App, dark: bool) {
    page(app, dark, Page::Environments);
    app.here.config = Some(Local {
        program: None,
        base_dir: PathBuf::from("/nowhere"),
        home: PathBuf::from("/nowhere"),
        config_home: None,
        env: None,
        first_port: None,
        first_delay: Duration::ZERO,
    });
    app.ask_local_environment(true);
}

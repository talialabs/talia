//! Made-up data for pictures of the settings, the limits and the other things this area draws.

use serde_json::{Value, json};
use talia_native_client::time::Millis;

use crate::app::App;
use crate::app::settings::Page;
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

/// The settings page over the window.
pub fn page(app: &mut App, dark: bool, page: Page) {
    limits(app, dark, 46);
    if let Some(main) = app.main_mut() {
        main.open_settings(page);
    }
}

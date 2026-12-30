//! The card's session, week and context rows in their states: made-up data for their pictures.

use std::sync::Arc;

use serde_json::{Value, json};
use talia_native_client::Event;
use talia_native_client::wire::ContextUsage;

use crate::app::App;
use crate::details_card_scenes::calm;
use crate::scenes::Scene;

const HUB: &str = "http://hub.example:8317";

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("limits-plain", |app| plain(app, false, 38, 61)),
    ("limits-plain-dark", |app| plain(app, true, 38, 61)),
    ("limits-eighty", |app| plain(app, false, 80, 79)),
    ("limits-eighty-dark", |app| plain(app, true, 80, 79)),
    ("limits-ninety", |app| plain(app, false, 90, 89)),
    ("limits-ninety-dark", |app| plain(app, true, 90, 89)),
    ("limits-spent", |app| plain(app, false, 100, 97)),
    ("limits-spent-dark", |app| plain(app, true, 100, 97)),
    ("limits-two", |app| two(app, false)),
    ("limits-two-dark", |app| two(app, true)),
    ("limits-long", |app| long(app, false)),
    ("limits-long-dark", |app| long(app, true)),
    ("limits-unknown", |app| unknown(app, false)),
    ("limits-unknown-dark", |app| unknown(app, true)),
    ("limits-never", |app| never(app, false)),
    ("limits-never-dark", |app| never(app, true)),
    ("limits-kept", |app| kept(app, false, READ, RESET)),
    ("limits-kept-dark", |app| kept(app, true, READ, RESET)),
    ("limits-kept-reset", |app| {
        kept(
            app,
            false,
            "2026-12-21T09:35:00.000Z",
            "2026-12-21T11:00:00.000Z",
        );
    }),
    ("limits-kept-yesterday", |app| {
        kept(
            app,
            false,
            "2026-12-20T12:00:00.000Z",
            "2026-12-20T15:00:00.000Z",
        );
    }),
    // Of a week whose windows end late, so that both numbers still count.
    ("limits-kept-days", |app| {
        kept(app, false, "2026-12-17T12:00:00.000Z", RESET);
    }),
    ("limits-access", |app| access(app, false)),
    ("limits-access-dark", |app| access(app, true)),
];

/// When the limits were read, and when the session is reset.
const READ: &str = "2026-12-21T11:59:00.000Z";
const RESET: &str = "2026-12-21T15:00:00.000Z";

fn window(id: &str, kind: &str, label: &str, used: u8, resets: &str, length: u32) -> Value {
    json!({"id": id, "kind": kind, "label": label, "usedPercent": used, "resetsAt": resets,
        "windowDurationMins": length})
}

fn session(used: u8) -> Value {
    window("five_hour", "session", "Session", used, RESET, 300)
}

fn week(used: u8) -> Value {
    let resets = "2026-12-24T07:00:00.000Z";
    window("seven_day", "weekly", "Weekly", used, resets, 10_080)
}

fn limits(windows: &[Value]) -> Value {
    json!({"checkedAt": READ, "windows": windows})
}

fn claude(usage: Value) -> Value {
    let mut one = json!({"instanceId": "claudeAgent", "driver": "claudeAgent", "enabled": true,
        "installed": true, "status": "ready", "auth": {"status": "authenticated"},
        "models": [{"slug": "claude-opus-5-5", "name": "Claude Opus 5.5", "isDefault": true}]});
    if !usage.is_null() {
        one["usageLimits"] = usage;
    }
    one
}

/// The card with this provider and `sources`, and a context of which `used` of 200,000 tokens are
/// taken, or nothing said of it.
fn card(app: &mut App, dark: bool, provider: Value, sources: Value, used: Option<u64>) {
    calm(app, dark);
    let Some(main) = app.main_mut() else { return };
    main.set_config(
        &json!({"providers": [provider], "usageLimitSources": sources,
        "environment": {"environmentId": "laptop", "label": "Laptop"}, "settings": {}}),
    );
    let usage = used.and_then(|used| {
        let usage = json!({"usedTokens": used, "maxTokens": 200_000,
            "inputTokens": used * 9 / 10, "cachedInputTokens": used / 2,
            "outputTokens": used / 10});
        serde_json::from_value::<ContextUsage>(usage).ok()
    });
    if let Some(thread) = main.view.thread.as_mut() {
        Arc::make_mut(thread).context = usage;
    }
}

/// One login with a session and a week, and a context as full as the session.
fn plain(app: &mut App, dark: bool, used: u8, weekly: u8) {
    let provider = claude(limits(&[session(used), week(weekly)]));
    let context = Some(u64::from(used) * 2_000);
    card(app, dark, provider, json!([]), context);
}

/// A start before the server has spoken, with what this device kept: the effort is there and cannot
/// be changed, and the limits, one of which runs short, say when they were `read`. The session is
/// reset at `reset`.
fn kept(app: &mut App, dark: bool, read: &str, reset: &str) {
    let mut provider = claude(limits(&[session(38), week(92)]));
    provider["usageLimits"]["checkedAt"] = read.into();
    provider["usageLimits"]["windows"][0]["resetsAt"] = reset.into();
    provider["models"][0]["capabilities"] = json!({"optionDescriptors": [
        {"id": "effort", "label": "Effort", "type": "select", "options": [
            {"id": "low", "label": "Low"},
            {"id": "high", "label": "High", "isDefault": true}]}]});
    card(app, dark, provider, json!([]), Some(76_000));
    // By the real clock the windows would be over, and no number of them is shown then.
    let now = app.now;
    app.stop_time(now);
    let Some(main) = app.main_mut() else { return };
    let config = main.server_config().value().clone();
    main.set_config(&Value::Null);
    main.view.catalog = Arc::default();
    main.heard(Event::KeptConfig(config));
}

/// A hub that serves the model from two providers: a folding row for each.
fn two(app: &mut App, dark: bool) {
    let mut provider = claude(limits(&[]));
    provider["usageLimits"]["unavailable"] = json!({"reason": "unsupported"});
    provider["auth"]["endpoint"] = HUB.into();
    let member = |id: &str, driver: &str, windows: &[Value]| {
        json!({"id": id, "driver": driver, "email": format!("{id}@example.com"),
            "usageLimits": limits(windows)})
    };
    let mut other = member("three", "codex", &[session(12), week(48)]);
    other["models"] = json!(["claude-opus-5-5"]);
    let accounts = [
        member("one", "claudeAgent", &[session(20), week(30)]),
        member("two", "claudeAgent", &[session(70), week(92)]),
        other,
    ];
    let hub = json!([{"id": "hub", "kind": "cliproxy", "label": "Proxy", "origin": HUB,
        "checkedAt": "2026-12-21T11:59:00.000Z", "accounts": accounts}]);
    card(app, dark, provider, hub, Some(62_000));
}

fn long(app: &mut App, dark: bool) {
    let provider = claude(limits(&[
        window(
            "five_hour",
            "session",
            "Session of five hours, for every model there is",
            38,
            "2026-12-21T15:00:00.000Z",
            300,
        ),
        week(61),
        window(
            "seven_day_model",
            "weekly",
            "Weekly · A model with a very long name indeed",
            12,
            "2026-12-24T07:00:00.000Z",
            10_080,
        ),
    ]));
    let quota = json!([{"id": "quotas", "kind": "http", "label": "Gateway", "accounts": [],
        "checkedAt": "2026-12-21T11:59:00.000Z",
        "quotaAccounts": [{"id": "q", "providerInstanceId": "claudeAgent",
            "label": "The team whose name does not end where the card does",
            "windows": [week(45)]}]}]);
    card(app, dark, provider, quota, Some(199_000));
}

/// The provider could not read them, and the size of the context is not known.
fn unknown(app: &mut App, dark: bool) {
    let mut provider = claude(limits(&[]));
    provider["usageLimits"]["unavailable"] =
        json!({"reason": "probeFailed", "message": "The read timed out."});
    card(app, dark, provider, json!([]), None);
    let Some(main) = app.main_mut() else { return };
    let usage = serde_json::from_value::<ContextUsage>(json!({"usedTokens": 61_000}));
    if let Some(thread) = main.view.thread.as_mut() {
        Arc::make_mut(thread).context = usage.ok();
    }
}

/// The server never reported limits, and the agent says nothing of its context.
fn never(app: &mut App, dark: bool) {
    card(app, dark, claude(Value::Null), json!([]), None);
}

fn access(app: &mut App, dark: bool) {
    let mut provider = claude(limits(&[]));
    provider["usageLimits"]["needsUsageAccess"] = true.into();
    if let Some(main) = app.main_mut() {
        main.may_manage(Some(true));
    }
    card(app, dark, provider, json!([]), Some(6_000));
    // The scene's first screen may be made only now.
    if let Some(main) = app.main_mut() {
        main.may_manage(Some(true));
    }
}

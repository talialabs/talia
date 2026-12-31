//! Made-up usage for pictures and tests of the usage page.

use serde_json::{Value, json};
use talia_native_client::attached::{File, Source};
use talia_native_client::connection::State as Connection;
use talia_native_client::limits::Checks;
use talia_native_client::usage::{self, Provider, SUMMARY, iso, pools};
use talia_native_client::{Action, Event, Refusal};

use crate::app::usage::{Breakdown, Metric, Pointer};
use crate::app::usage_segment::part_of;
use crate::app::{App, Main, Server};
use crate::scenes::NOW;
use crate::settings_scenes;

fn bucket(day: u32, provider: &str, model: &str, size: u32, cost: f64) -> Value {
    json!({"day": format!("2026-12-{day:02}"), "provider": provider, "model": model,
        "totals": {"uncachedInputTokens": size * 40, "cachedInputTokens": size * 9000,
            "cacheCreationTokens": size * 300, "outputTokens": size * 120,
            "reasoningTokens": size * 30},
        "costUsd": cost, "cacheSavingsUsd": cost * 2.5,
        "categoryCostUsd": {"input": cost * 0.05, "cacheRead": cost * 0.4,
            "cacheWrite": cost * 0.25, "output": cost * 0.3},
        "costSource": "modelPriced", "records": size, "unpricedRecords": 0, "sessions": 1})
}

fn source(provider: &str, path: &str, sessions: u32) -> Value {
    json!({"fingerprint": {"hostId": "keeper", "provider": provider,
            "resolvedHomePath": path, "volumeId": "1:2"},
        "status": "ok", "scannedFiles": sessions, "skippedFiles": 0, "malformedRecords": 0,
        "distinctSessions": sessions, "message": null})
}

/// What a server answers for the thirty days up to [`NOW`].
#[must_use]
pub fn summary() -> Value {
    let claude = [
        4, 9, 6, 0, 3, 14, 22, 11, 8, 0, 0, 17, 26, 19, 12, 31, 24, 9, 15, 6, 5,
    ];
    let codex = [
        0, 3, 5, 2, 0, 6, 4, 9, 12, 7, 0, 3, 8, 14, 11, 5, 9, 16, 7, 10, 4,
    ];
    let mut buckets = Vec::new();
    for (day, (&one, &other)) in (1..).zip(claude.iter().zip(&codex)) {
        if one > 0 {
            let cost = f64::from(one) * 0.83;
            buckets.push(bucket(day, "claude", "claude-opus-5-5", one * 100, cost));
            buckets.push(bucket(
                day,
                "claude",
                "claude-sonnet-5-5",
                one * 30,
                cost * 0.12,
            ));
        }
        if other > 0 {
            buckets.push(bucket(
                day,
                "codex",
                "gpt-6-sol",
                other * 80,
                f64::from(other) * 0.41,
            ));
        }
    }
    json!({"contractVersion": 6, "readAt": "2026-12-21T12:00:00.000Z", "timeZone": "UTC",
        "sinceDay": "2026-11-22", "untilDay": "2026-12-21", "buckets": buckets,
        "sources": [source("claude", "/home/keeper/.claude", 38),
            source("codex", "/home/keeper/.codex", 17)],
        "pricing": {"status": "fresh", "source": "made up", "fetchedAt": null, "knownModels": 3},
        "scanDurationMs": 12, "accessRequests": []})
}

/// The same as the server saved it: a day less, and marked as being read again.
#[must_use]
pub fn saved_summary() -> Value {
    let mut saved = summary();
    if let Some(buckets) = saved["buckets"].as_array_mut() {
        buckets.retain(|bucket| bucket["day"] != "2026-12-21");
    }
    for source in saved["sources"].as_array_mut().into_iter().flatten() {
        source["refreshing"] = json!(true);
    }
    saved
}

/// Answers what the page last asked for.
pub fn answer(main: &mut Main, summary: Value) {
    hear(main, Ok(summary));
}

/// Refuses it.
pub fn refuse(main: &mut Main, tag: &str, text: &str) {
    let (tag, text) = (tag.to_owned(), text.to_owned());
    hear(main, Err(Refusal { tag, text }));
}

fn hear(main: &mut Main, answer: Result<Value, Refusal>) {
    let Server::Scripted(actions) = &main.server else {
        return;
    };
    let asked = actions.iter().rev().find_map(|action| match action {
        Action::Call { number, call } if call.method == SUMMARY => Some(*number),
        _ => None,
    });
    if let Some(number) = asked {
        main.heard(Event::Answered { number, answer });
    }
}

/// Every question about what this session may do. Several parts of the app ask it, each for itself.
#[must_use]
pub fn sessions_asked(main: &Main) -> Vec<u64> {
    let Server::Scripted(actions) = &main.server else {
        return Vec::new();
    };
    let sessions = actions.iter().filter_map(|action| match action {
        Action::Fetch {
            number,
            source: Source::Own(path),
            ..
        } if path == usage::SESSION => Some(*number),
        _ => None,
    });
    sessions.collect()
}

/// Answers what the page asked about this session: it may say what the agents may read.
pub fn session(main: &mut Main) {
    session_with(main, &["providers:manage", "settings:write"]);
}

/// The same for a session with these scopes.
pub fn session_with(main: &mut Main, scopes: &[&str]) {
    for number in sessions_asked(main) {
        let session = json!({"authenticated": true, "auth": {},
            "scopes": scopes, "permissions": scopes});
        let file = Ok(File {
            bytes: session.to_string().into_bytes().into(),
            decoded: None,
        });
        main.heard(Event::Fetched { number, file });
    }
}

/// The details of one model, open.
pub fn model(app: &mut App, dark: bool) {
    page(app, dark, Metric::Cost, Breakdown::Model);
    if let Some(main) = app.main_mut() {
        main.pick_usage_model(Provider::Claude, "claude-opus-5-5");
    }
}

/// The usage page, filled.
pub fn page(app: &mut App, dark: bool, metric: Metric, breakdown: Breakdown) {
    settings_scenes::limits(app, dark, 46);
    if let Some(main) = app.main_mut() {
        main.usage.metric = metric;
        main.usage.breakdown = breakdown;
        main.open_usage(NOW);
        answer(main, summary());
    }
}

/// The page with what the server saved, while it reads anew, and once that has failed.
pub fn older(app: &mut App, dark: bool, failed: bool) {
    settings_scenes::limits(app, dark, 46);
    if let Some(main) = app.main_mut() {
        main.view.connection = Connection::Connected { failures: 0 };
        main.open_usage(NOW);
        answer(main, saved_summary());
        if failed {
            refuse(main, "UsageReadError", "The disk is full.");
        }
    }
}

/// The pointer over the chart: what the column came to stands beside it.
pub fn pointed(app: &mut App) {
    page(app, false, Metric::Cost, Breakdown::Model);
    if let Some(main) = app.main_mut() {
        main.usage.hovered = Some(20);
        main.usage.pointer = Pointer {
            at: [400.0, 60.0],
            width: 600.0,
        };
    }
}

fn window(id: &str, kind: &str, label: &str, used: u8, minutes: i64, length: u32) -> Value {
    json!({"id": id, "kind": kind, "label": label, "usedPercent": used,
        "resetsAt": iso(NOW + minutes * 60_000), "windowDurationMins": length})
}

fn login(instance: &str, driver: &str, name: &str, plan: &str, windows: &Value) -> Value {
    json!({"instanceId": instance, "driver": driver, "displayName": name, "enabled": true,
        "installed": true, "status": "ready", "models": [{"slug": "m", "name": "M"}],
        "auth": {"status": "authenticated", "email": format!("{instance}@example.com"),
            "label": plan},
        "usageLimits": {"checkedAt": iso(NOW - 60_000), "windows": windows,
            "resetCredits": {"availableCount": u8::from(instance == "codex")}}})
}

/// Two logins of Claude, pooled, and one of Codex.
#[must_use]
pub fn providers() -> Value {
    let session = |used, minutes| window("five_hour", "session", "Session", used, minutes, 300);
    let week = |used, minutes| window("seven_day", "weekly", "Weekly", used, minutes, 10_080);
    json!([
        login(
            "claudeAgent",
            "claudeAgent",
            "Work",
            "Max",
            &json!([session(62, 132), week(41, 4_100)])
        ),
        login(
            "claude_spare",
            "claudeAgent",
            "Spare",
            "Pro",
            &json!([session(8, 251), week(77, 1_730)])
        ),
        login(
            "codex",
            "codex",
            "Codex",
            "ChatGPT Plus Subscription",
            &json!([
                window("primary", "session", "Session", 23, 96, 300),
                window("secondary", "weekly", "Weekly", 88, 6_300, 10_080),
            ])
        ),
    ])
}

/// The limits tab with the question before a reset credit is used.
pub fn credit(app: &mut App) {
    limits(app, false);
    if let Some(offer) = app.credit_offers().into_iter().next() {
        app.ask_credit(offer, "");
    }
}

/// Eight logins of Claude, whose names begin alike, and one of Codex.
pub fn eight(app: &mut App, dark: bool) {
    accounts(app, dark, 8);
}

/// Three logins of Claude, one of them with a session that has not begun, and one of Codex.
pub fn three(app: &mut App, dark: bool) {
    accounts(app, dark, 3);
}

/// One login of Claude and one of Codex.
pub fn one(app: &mut App, dark: bool) {
    accounts(app, dark, 1);
}

fn accounts(app: &mut App, dark: bool, count: usize) {
    limits(app, dark);
    let names = [
        "Work", "Spare", "Night", "Study", "Shared", "Travel", "Lab", "Archive",
    ];
    let logins = (0_u8..).zip(names).take(count).map(|(at, name)| {
        let used = [85, 62, 8, 41, 100, 23, 77, 50][usize::from(at)];
        let left = i64::from(at) * 31 + 20;
        let mut session = window("five_hour", "session", "Session", used, left, 300);
        if count == 3 && at == 2 {
            session["usedPercent"] = json!(0);
            session["resetsAt"] = Value::Null;
        }
        let week = window(
            "seven_day",
            "weekly",
            "Weekly",
            100 - used,
            left * 40,
            10_080,
        );
        let mut one = login(
            &format!("claude_{}", name.to_lowercase()),
            "claudeAgent",
            &format!("Claude {name}"),
            "Max",
            &json!([session, week]),
        );
        one["usageLimits"]["resetCredits"] = json!({"availableCount": u8::from(at == 1)});
        one
    });
    let mut all: Vec<Value> = logins.collect();
    all.extend(providers().as_array().and_then(|all| all.last()).cloned());
    if let Some(main) = app.main_mut() {
        main.configured(&json!({"type": "providerStatuses", "payload": {"providers": all}}));
    }
}

/// The limits tab, filled.
pub fn limits(app: &mut App, dark: bool) {
    settings_scenes::limits(app, dark, 46);
    if let Some(main) = app.main_mut() {
        main.configured(&json!({"type": "providerStatuses",
            "payload": {"providers": providers()}}));
        main.open_usage(NOW);
        session(main);
        answer(main, summary());
    }
}

/// After a night without a network: windows of two accounts were reset since they were read.
fn overnight(read: i64) -> Value {
    let mut all = providers();
    for (at, session) in [(0, -50), (2, -20)] {
        let limits = &mut all[at]["usageLimits"];
        limits["checkedAt"] = json!(iso(NOW - read * 60_000));
        limits["windows"][0]["usedPercent"] = json!(100);
        limits["windows"][0]["resetsAt"] = json!(iso(NOW + session * 60_000));
    }
    all
}

/// Resets that have passed, right after them.
pub fn reset(app: &mut App, dark: bool) {
    limits(app, dark);
    if let Some(main) = app.main_mut() {
        // A server that reads again by itself, so that the page does not ask in the picture.
        let mut config = main.server_config().value().clone();
        config["environment"]["capabilities"]["limitsReadAfterReset"] = json!(true);
        config["providers"] = overnight(70);
        main.set_config(&config);
    }
}

/// The same after a refresh that could not read one of them.
pub fn unread(app: &mut App, dark: bool) {
    reset(app, dark);
    if let Some(main) = app.main_mut() {
        let mut all = overnight(14 * 60);
        main.configured(&json!({"type": "providerStatuses", "payload": {"providers": all}}));
        main.limits_not_read(NOW);
        all[1]["usageLimits"]["checkedAt"] = json!(iso(NOW));
        all[2] = providers()[2].clone();
        main.configured(&json!({"type": "providerStatuses", "payload": {"providers": all}}));
    }
}

/// The details card of a thread whose account's session was reset.
pub fn card_reset(app: &mut App, dark: bool) {
    settings_scenes::limits(app, dark, 100);
    if let Some(main) = app.main_mut() {
        let mut config = settings_scenes::config(100);
        let limits = &mut config["providers"][0]["usageLimits"];
        limits["checkedAt"] = json!(iso(NOW - 70 * 60_000));
        limits["windows"][0]["resetsAt"] = json!(iso(NOW - 20 * 60_000));
        main.set_config(&config);
    }
}

/// The pop-up of one login's part of a bar, as a press opens it.
pub fn part(app: &mut App, dark: bool) {
    limits(app, dark);
    if let Some(main) = app.main_mut() {
        let config = main.server_config().value();
        let place = pools::Place {
            id: "",
            label: "",
            config,
            checks: Checks::default(),
        };
        let found = pools::read(&[place], &[], NOW).pools.into_iter().next();
        let part = found.and_then(|pool| {
            let window = pool.windows.into_iter().next()?;
            let columns = window.columns.into_iter();
            let mut login = columns.filter_map(|column| match column {
                pools::Column::Segment(one) => Some(one.login),
                _ => None,
            });
            let login = login.next_back()?;
            Some(part_of(&pool.driver, &window.key, &login))
        });
        main.press_segment(&part.unwrap_or_default());
    }
}

/// Before the server may read an agent's files.
pub fn access(app: &mut App, dark: bool) {
    settings_scenes::limits(app, dark, 46);
    if let Some(main) = app.main_mut() {
        main.open_usage(NOW);
        session(main);
        let mut asked = summary();
        asked["accessRequests"] = json!([
            {"instanceId": "claudeAgent", "driver": "claudeAgent", "provider": "claude", "paths": []},
            {"instanceId": "codex", "driver": "codex", "provider": "codex", "paths": []},
            // Of no provider the configuration lists: asked about only once it does.
            {"instanceId": "claude_spare", "driver": "claudeAgent", "provider": "claude",
                "paths": []},
        ]);
        answer(main, asked);
    }
}

//! What an instance shows after checks and turn reports, against what
//! upstream's own code made of the same steps (`tests/oracle/usage-limits.mjs`).

use serde_json::{Value, json};
use talia_providers::usage::{self, Published, Reason, Window};

#[test]
fn checks_and_reports_come_to_what_upstream_shows() {
    let cases: Value = serde_json::from_str(include_str!("../fixtures/usage-limits.json")).unwrap();
    for case in cases.as_array().unwrap() {
        let mut published = Published::default();
        let mut overage_included = None;
        for (at, step) in case["steps"].as_array().unwrap().iter().enumerate() {
            let time = step["at"].as_str().unwrap();
            if let Some(windows) = step.get("windows") {
                let windows: Vec<Window> = serde_json::from_value(windows.clone()).unwrap();
                published.report(&windows, time);
            } else if let Some(info) = step.get("event") {
                if let Some(window) = usage::event_window(info, overage_included.as_deref()) {
                    published.report(&[window], time);
                }
            } else {
                let (limits, name) = match step.get("probe") {
                    Some(response) => usage::response_limits(response, time),
                    None => (usage::failed(time), None),
                };
                let failed = limits
                    .unavailable
                    .as_ref()
                    .is_some_and(|unavailable| unavailable.reason == Reason::ProbeFailed);
                if !failed {
                    overage_included = name;
                }
                published.checked(Some(limits));
            }
            assert_eq!(
                json!(published.limits()),
                step["shown"],
                "{} at step {at}",
                case["name"]
            );
            for (driver, key) in [("claudeAgent", "readings"), ("codex", "codexReadings")] {
                let readings = published.readings(driver).into_iter();
                let readings: Vec<Value> = readings
                    .map(|(limits, partial)| json!({"limits": limits, "partial": partial}))
                    .collect();
                assert_eq!(json!(readings), step[key], "{} at step {at}", case["name"]);
            }
        }
    }
}

/// An account whose limits cannot be read says where else to see them.
#[test]
fn the_link_to_the_usage_elsewhere_stays() {
    let read = json!({
        "checkedAt": "2026-12-22T00:00:00.000Z",
        "windows": [],
        "unavailable": {"reason": "unsupported", "message": "Not here."},
        "externalUsage": {"label": "ChatGPT usage", "url": "https://chatgpt.com/#settings/Usage"},
    });
    let mut published = Published::default();
    published.checked(serde_json::from_value(read.clone()).unwrap());
    assert_eq!(json!(published.limits()), read);
}

#[test]
fn the_command_is_offered_where_a_driver_has_limits() {
    let provider = |id: &str, driver: &str, limits: bool| {
        let mut provider = json!({
            "instanceId": id,
            "driver": driver,
            "enabled": true,
            "installed": true,
            "slashCommands": [{"name": "usage-limits", "description": "old"}, {"name": "compact"}],
        });
        if limits {
            provider["usageLimits"] = json!({"checkedAt": "", "windows": []});
        }
        provider
    };
    let mut providers = [
        provider("one", "claudeAgent", true),
        provider("two", "claudeAgent", false),
        provider("other", "codex", false),
    ];
    let untouched = providers[2].clone();
    usage::add_command(&mut providers, &Default::default());
    let commands = json!([
        {"name": "compact"},
        {"name": "usage-limits", "description": "Show this provider's usage limits"},
    ]);
    assert_eq!(providers[0]["slashCommands"], commands);
    assert_eq!(providers[1]["slashCommands"], commands);
    assert_eq!(providers[2], untouched);
    // Where there are no folders none are made up: the web app drops an
    // instance whose `workspaceSnapshots` is null.
    assert!(
        providers
            .iter()
            .all(|provider| provider.get("workspaceSnapshots").is_none())
    );
}

#[test]
fn the_command_is_offered_for_what_the_usage_limit_sources_read() {
    let provider = |driver: &str| json!({"driver": driver, "slashCommands": []});
    let offered = |sources: &[&str]| {
        let mut providers = [provider("codex"), provider("cursor")];
        let sources = sources.iter().map(|&driver| driver.to_owned()).collect();
        usage::add_command(&mut providers, &sources);
        providers.map(|provider| provider["slashCommands"] != json!([]))
    };
    assert_eq!(offered(&[]), [false, false]);
    assert_eq!(offered(&["cursor"]), [false, true]);
    // A hub that could not be read may route any driver.
    assert_eq!(offered(&["*"]), [true, true]);
}

//! Cleaning up and finding faults: made-up data for the pictures of the pages Worktrees,
//! Maintenance and Diagnostics.

use serde_json::{Value, json};
use talia_native_client::upkeep::telemetry::Identity;

use crate::app::App;
use crate::app::settings::Page;
use crate::app::upkeep::diagnostics::From;
use crate::scenes::Scene;
use crate::settings_scenes;
use talia_native_client::Machine;

fn config() -> Value {
    json!({
        "environment": {"environmentId": "environment-workshop", "label": "workshop", "capabilities": {
            "storageCleanup": true, "storageCleanupRun": true,
            "settledWorktreeCleanup": true, "worktreesDirectory": true,
            "otlpEndpointCheck": true, "projectWorktreeCleanup": true,
            "deleteOldToolCalls": true,
        }},
        "observability": {"logsDirectoryPath": "/srv/lighthouse-state/logs"},
        "availableEditors": ["file-manager"],
        "settings": {
            "branchNamingMode": "static", "branchNamePrefix": "t3", "branchNameInstructions": "",
            "worktreesDirectory": "",
            "storageCleanup": {
                "worktreeKeepWhen": "uncommitted-changes", "worktreeAfterDays": 45,
                "worktreeSettledAfterDays": null, "worktreeOnMerge": true,
                "worktreeOnDelete": false, "worktreeUnchanged": false,
                "browserArtifactsAfterDays": 30, "logsAfterDays": null,
            },
        },
    })
}

fn report() -> Value {
    json!({
        "trigger": "manual", "startedAt": "2026-12-22T09:00:00.000Z",
        "finishedAt": "2026-12-22T09:00:01.000Z", "omittedCount": 0, "bytesFreed": 48_300_000,
        "counts": {"removed": 1, "kept": 1, "failed": 0},
        "entries": [
            {"kind": "worktree", "outcome": "removed", "reason": "pull request was merged",
             "path": "/srv/worktrees/lighthouse/lamp-timer", "projectPath": "/srv/lighthouse",
             "threadId": "one", "threadTitle": "Fix the lamp timer", "bytes": 48_300_000},
            {"kind": "worktree", "outcome": "kept", "reason": "uncommitted changes",
             "path": "/srv/worktrees/lighthouse/fog-horn", "projectPath": "/srv/lighthouse",
             "threadId": "two", "threadTitle": "Louder fog horn"},
        ],
    })
}

/// The page over invented settings.
pub fn page(app: &mut App, dark: bool, page: Page) {
    settings_scenes::page(app, dark, page);
    if let Some(main) = app.main_mut() {
        main.set_config(&config());
        main.set_cleanup_report(&report());
        main.set_may_run_cleanup(true);
    }
}

fn worktrees(app: &mut App) {
    page(app, false, Page::Worktrees);
}

fn worktrees_dark(app: &mut App) {
    page(app, true, Page::Worktrees);
}

fn maintenance(app: &mut App) {
    page(app, false, Page::Maintenance);
}

fn maintenance_dark(app: &mut App) {
    page(app, true, Page::Maintenance);
}

/// One project of two machines' worth: it has rules of its own, and the head names both.
fn project(app: &mut App) {
    page(app, false, Page::Maintenance);
    let rules = json!({
        "worktreeKeepWhen": "uncommitted-changes", "worktreeAfterDays": 7,
        "worktreeSettledAfterDays": null, "worktreeOnMerge": true,
        "worktreeOnDelete": false, "worktreeUnchanged": false,
    });
    let mut said = config();
    said["settings"]["projectSettingsOverrides"] =
        json!({"p1": {"worktreeCleanup": {"mode": "custom", "rules": rules}}});
    if let Some(main) = app.main_mut() {
        main.set_config(&said);
        main.set_settings_scope(Some("p1".to_owned()));
    }
    let known = |id: &str, label: &str| Machine {
        environment_id: id.to_owned(),
        label: label.to_owned(),
        origin: format!("https://{label}.example.test"),
        current: id == "environment-workshop",
    };
    app.machines.known = vec![
        known("environment-workshop", "workshop"),
        known("environment-attic", "attic"),
    ];
    app.machines.current = Some("environment-workshop".to_owned());
}

/// The folds open: every rule and what the last run did.
fn open(app: &mut App) {
    page(app, false, Page::Maintenance);
    if let Some(main) = app.main_mut() {
        main.toggle_advanced();
        main.toggle_last_run();
    }
}

/// The rules changed while "Delete now" was asked, and it was pressed: it is asked again.
fn ask_changed(app: &mut App, dark: bool) {
    page(app, dark, Page::Maintenance);
    let mut changed = config();
    changed["settings"]["storageCleanup"]["worktreeOnMerge"] = json!(false);
    if let Some(main) = app.main_mut() {
        main.ask_delete_now();
        main.cleanup_question_shown(-10.0);
        main.set_config(&changed);
        main.confirm_delete_now(0.0, 0.5);
    }
}

/// A database from before it shrank on its own, with three GiB that history cleanup freed.
fn database_of(app: &mut App, dark: bool) {
    page(app, dark, Page::Maintenance);
    if let Some(main) = app.main_mut() {
        main.set_may_maintain(true);
        main.set_database_status(json!({
            "databaseBytes": 8_589_934_592_u64, "reclaimableBytes": 3_221_225_472_u64,
            "incrementalVacuumEnabled": false, "canReclaim": true,
            "compactCommand": "sqlite3 '/srv/lighthouse-state/state.sqlite' 'PRAGMA auto_vacuum = INCREMENTAL; VACUUM'",
        }));
    }
}

fn database(app: &mut App) {
    database_of(app, false);
}

fn database_ask(app: &mut App) {
    database_of(app, true);
    if let Some(main) = app.main_mut() {
        main.ask_reclaim();
    }
}

/// The question before old tool calls are deleted, over a database of eight GiB.
fn old_tool_calls(app: &mut App) {
    database_of(app, false);
    if let Some(main) = app.main_mut() {
        main.press_old_tool_calls();
    }
}

fn asking(app: &mut App, dark: bool) {
    page(app, dark, Page::Maintenance);
    if let Some(main) = app.main_mut() {
        main.ask_delete_now();
    }
}

fn ask(app: &mut App) {
    asking(app, false);
}

fn ask_dark(app: &mut App) {
    asking(app, true);
}

fn some(value: Value) -> Value {
    json!({"_tag": "Some", "value": value})
}

fn none() -> Value {
    json!({"_tag": "None"})
}

fn processes() -> Value {
    json!({
        "serverPid": 41, "readAt": "2026-12-22T09:00:00.000Z", "processCount": 2,
        "totalRssBytes": 402_000_000, "totalCpuPercent": 7.5, "error": none(),
        "processes": [
            {"pid": 700, "startTimeMs": 1000, "name": "lamp-agent", "command": "lamp-agent serve",
             "cpuPercent": 6.0, "rssBytes": 330_000_000, "depth": 0, "childPids": [701]},
            {"pid": 701, "startTimeMs": 2000, "name": null, "command": "/usr/bin/fog-horn --loud",
             "cpuPercent": 1.5, "rssBytes": 72_000_000, "depth": 1, "childPids": []},
        ],
    })
}

fn traces() -> Value {
    json!({
        "readAt": "2026-12-22T09:00:00.000Z", "recordCount": 1820, "parseErrorCount": 0,
        "failureCount": 3, "slowSpanThresholdMs": 1000, "slowSpanCount": 1,
        "partialFailure": none(), "error": none(),
        "topSpansByCount": [{"name": "git.status", "count": 640, "failureCount": 1,
            "averageDurationMs": 42.0, "maxDurationMs": 910.0}],
        "slowestSpans": [{"name": "provider.turn", "durationMs": 48_000,
            "endedAt": "2026-12-22T08:59:00.000Z", "traceId": "9f1c2ab7d4e05f669f1c2ab7d4e05f66", "spanId": "1a2b"}],
        "commonFailures": [{"name": "git.fetch", "cause": "could not reach the remote", "count": 3,
            "lastSeenAt": "2026-12-22T08:30:00.000Z"}],
        "latestFailures": [{"name": "orchestration.providerCommandReactor.processDomainEventSafely", "cause": "could not reach the remote",
            "durationMs": 5_000, "endedAt": "2026-12-22T08:30:00.000Z",
            "traceId": "77aa01bc22dd33ee77aa01bc22dd33ee", "spanId": "3c4d"}],
        "latestWarningAndErrorLogs": [{"spanName": "git.fetch", "level": "Warning",
            "message": "fetch timed out", "seenAt": "2026-12-22T08:30:00.000Z",
            "traceId": "77aa01bc22dd33ee77aa01bc22dd33ee", "spanId": "3c4d"}],
    })
}

fn telemetry() -> Value {
    let aggregate = |count: u64, cpu: f64, rss: u64| {
        json!({"processCount": count, "currentCpuPercent": cpu, "cpuTimeMs": 90_000,
               "currentRssBytes": rss, "peakRssBytes": rss, "ioReadBytes": 4_000_000,
               "ioWriteBytes": 2_000_000, "ioReadBytesPerSecond": 1_200.0,
               "ioWriteBytesPerSecond": 800.0, "processStarts": 3, "processExits": 1})
    };
    let process = |pid: u32, ppid: u32, depth: u32, name: &str, category: &str, rss: u64| {
        json!({"identity": {"pid": pid, "startTimeMs": pid * 10}, "ppid": ppid,
               "childPids": if pid == 41 { json!([700]) } else { json!([]) }, "depth": depth,
               "name": name, "command": name, "category": category, "cpuPercent": 2.5,
               "cpuTimeMs": 30_000, "residentBytes": rss, "ioReadBytesPerSecond": 100.0,
               "ioWriteBytesPerSecond": 0.0})
    };
    json!({
        "readAt": "2026-12-22T09:00:00.000Z", "sampleIntervalMs": 5000,
        "processes": [
            process(41, 1, 0, "talia-server", "server", 180_000_000),
            process(700, 41, 1, "lamp-agent", "provider-root", 330_000_000),
        ],
        "groups": {"backend": aggregate(2, 8.0, 510_000_000),
                   "electron": aggregate(0, 0.0, 0),
                   "monitor": aggregate(1, 0.2, 9_000_000),
                   "allT3": aggregate(3, 8.2, 519_000_000)},
        "power": {"idle": "false", "idleSeconds": null, "locked": "false", "suspended": false,
                  "onBattery": "false", "lowPowerMode": "false", "thermalState": "nominal"},
        "speedLimitPercent": none(),
        "attribution": {"entries": [{"component": "git", "operation": "status",
            "logicalReadBytes": 12_000_000, "logicalWriteBytes": 0, "count": 640,
            "durationMs": 27_000.0}]},
        "health": {"native": {"status": "healthy", "lastSampleAt": none(), "lastError": none()},
                   "desktop": {"status": "unsupported", "lastSampleAt": none(), "lastError": none()},
                   "sidecarVersion": some(json!("1.0.0")), "sidecarPid": some(json!(52)),
                   "restartCount": 0, "collectionDurationMicros": 850.0,
                   "scannedProcessCount": 230, "retainedProcessCount": 3,
                   "inaccessibleProcessCount": 0},
    })
}

fn history() -> Value {
    let buckets: Vec<Value> = (0..12)
        .map(|at| {
            json!({"startedAt": format!("2026-12-22T08:{:02}:00.000Z", 45 + at),
                   "avgCpuPercent": f64::from(at % 5) * 4.0, "maxCpuPercent": 30,
                   "ioReadBytes": 100_000, "ioWriteBytes": 40_000})
        })
        .collect();
    json!({"buckets": buckets, "topProcesses": [{
        "identity": {"pid": 700, "startTimeMs": 7000}, "name": "lamp-agent",
        "command": "lamp-agent serve", "category": "provider-root", "maxCpuPercent": 61.0,
        "cpuTimeMs": 45_000, "peakRssBytes": 340_000_000, "ioReadBytes": 2_000_000,
        "ioWriteBytes": 900_000, "sampleCount": 180,
    }]})
}

fn diagnostics_page(app: &mut App, dark: bool) {
    page(app, dark, Page::Diagnostics);
    if let Some(main) = app.main_mut() {
        main.set_diagnostics_access(&json!({"authenticated": true, "permissions": [
            "diagnostics:read", "environment:maintain", "orchestration:operate", "settings:write",
        ]}));
        main.set_telemetry(&telemetry());
        main.set_diagnostics_answers(processes(), traces(), history());
    }
}

fn diagnostics(app: &mut App) {
    diagnostics_page(app, false);
}

fn diagnostics_dark(app: &mut App) {
    diagnostics_page(app, true);
}

/// The native monitor has stopped, so the older one's history stands on the page.
fn older_page(app: &mut App, dark: bool) {
    diagnostics_page(app, dark);
    let mut stopped = telemetry();
    stopped["health"]["native"]["status"] = "stopped".into();
    let buckets: Vec<Value> = (0..12)
        .map(|at| {
            json!({"startedAt": format!("2026-12-22T08:{:02}:00.000Z", 45 + at),
                   "avgCpuPercent": f64::from(at % 5) * 4.0, "maxCpuPercent": 30})
        })
        .collect();
    if let Some(main) = app.main_mut() {
        main.set_telemetry(&stopped);
        main.set_older_history(json!({
            "readAt": "2026-12-22T09:00:00.000Z", "sampleIntervalMs": 5000,
            "retainedSampleCount": 180, "totalCpuSecondsApprox": 45.0, "buckets": buckets,
            "topProcesses": [{
                "processKey": "700:7000", "pid": 700, "command": "lamp-agent serve",
                "name": "lamp-agent", "depth": 0, "isServerRoot": false,
                "currentCpuPercent": 2.5, "avgCpuPercent": 8.0, "maxCpuPercent": 61.0,
                "cpuSecondsApprox": 45.0, "maxRssBytes": 340_000_000,
            }],
        }));
    }
}

/// The question before a process is stopped.
fn stopping(app: &mut App) {
    diagnostics_page(app, false);
    if let Some(main) = app.main_mut() {
        let identity = Identity {
            pid: 700,
            start_time_ms: 1000,
        };
        main.ask_signal(
            identity,
            "SIGKILL",
            "lamp-agent".to_owned(),
            From::Processes,
        );
    }
}

/// The dialog of the background intervals.
fn background(app: &mut App) {
    page(app, false, Page::Maintenance);
    if let Some(main) = app.main_mut() {
        main.open_background_dialog();
    }
}

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("settings-worktrees", worktrees),
    ("settings-worktrees-dark", worktrees_dark),
    ("settings-maintenance", maintenance),
    ("settings-maintenance-dark", maintenance_dark),
    ("settings-maintenance-open", open),
    ("settings-maintenance-project", project),
    ("settings-maintenance-ask", ask),
    ("settings-maintenance-ask-dark", ask_dark),
    ("settings-maintenance-ask-changed", |app| {
        ask_changed(app, false);
    }),
    ("settings-maintenance-ask-changed-dark", |app| {
        ask_changed(app, true);
    }),
    ("settings-maintenance-background", background),
    ("settings-maintenance-database", database),
    ("settings-maintenance-database-ask", database_ask),
    ("settings-maintenance-old-tool-calls", old_tool_calls),
    ("settings-diagnostics", diagnostics),
    ("settings-diagnostics-dark", diagnostics_dark),
    ("settings-diagnostics-older", |app| older_page(app, false)),
    ("settings-diagnostics-older-dark", |app| {
        older_page(app, true)
    }),
    ("settings-diagnostics-stop", stopping),
];

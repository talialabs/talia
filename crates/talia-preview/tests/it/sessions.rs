//! The sessions, against the same calls on upstream's `Manager`.

use std::sync::Arc;

use serde_json::{Value, json};
use talia_preview::model::{
    Adjustment, Clear, ColorScheme, NavStatus, PreviewError, Runtime, Viewport,
};
use talia_preview::sessions::{Open, Sessions, Status};
use talia_prims::{ManualClock, SeededRandom, Uuids};
use tokio::sync::mpsc::UnboundedReceiver;

struct Run {
    sessions: Sessions,
    events: UnboundedReceiver<talia_preview::model::Event>,
    steps: Vec<Value>,
}

impl Run {
    fn new() -> Self {
        let clock = Arc::new(ManualClock::at(0));
        let uuids = Arc::new(Uuids::new(
            Arc::new(SeededRandom::from_number(1)),
            clock.clone(),
        ));
        let sessions = Sessions::new(clock, uuids);
        let events = sessions.subscribe();
        Self {
            sessions,
            events,
            steps: Vec::new(),
        }
    }

    fn step(&mut self, name: &str, outcome: Result<Value, PreviewError>) {
        let mut step = match outcome {
            Ok(value) => json!({ "name": name, "ok": value }),
            Err(error) => json!({ "name": name, "error": error.to_value() }),
        };
        let mut published = Vec::new();
        while let Ok(event) = self.events.try_recv() {
            published.push(serde_json::to_value(event).expect("event"));
        }
        step["events"] = published.into();
        self.steps.push(step);
    }
}

fn snapshot(value: Result<talia_preview::model::Snapshot, PreviewError>) -> Result<Value, PreviewError> {
    value.map(|snapshot| serde_json::to_value(snapshot).expect("snapshot"))
}

fn nothing(value: Result<(), PreviewError>) -> Result<Value, PreviewError> {
    value.map(|()| Value::Null)
}

fn loaded() -> Status {
    Status {
        nav_status: NavStatus::Success {
            url: "http://localhost:5173/".into(),
            title: "App".into(),
        },
        can_go_back: false,
        can_go_forward: true,
    }
}

#[test]
fn publishes_and_answers_what_upstream_does() {
    let mut run = Run::new();
    let mut tabs = Vec::new();
    let opens = [
        (
            "open-server",
            Open {
                thread_id: "thread-1".into(),
                url: Some("localhost:5173".into()),
                runtime: Some(Runtime::Server),
                viewport: Some(Viewport::Freeform {
                    width: 390,
                    height: 844,
                }),
                color_scheme: Some(ColorScheme::Dark),
                zoom_factor: Some(1.25),
                ..Open::default()
            },
        ),
        (
            "open-blank",
            Open {
                thread_id: "thread-1".into(),
                ..Open::default()
            },
        ),
        (
            "open-owned",
            Open {
                thread_id: "thread-2".into(),
                url: Some("https://example.com".into()),
                runtime: Some(Runtime::Server),
                reveal: Some(true),
                automation_owner: Some("session-1".into()),
                profile_id: Some("work".into()),
                opener_tab_id: Some("tab_9".into()),
                ..Open::default()
            },
        ),
    ];
    for (name, open) in opens {
        let opened = run.sessions.open(open);
        if let Ok(opened) = &opened {
            tabs.push((opened.thread_id.clone(), opened.tab_id.clone()));
        }
        run.step(name, snapshot(opened));
    }
    let refused = run.sessions.open(Open {
        thread_id: "thread-1".into(),
        url: Some("file:///etc/passwd".into()),
        ..Open::default()
    });
    run.step("open-refused", snapshot(refused));

    let server = tabs[0].clone();
    let blank = tabs[1].clone();
    let owned = tabs[2].clone();
    let outcome = run
        .sessions
        .report_status(&server.0, &server.1, loaded(), false);
    run.step("report-server-tab-by-client", nothing(outcome));
    let outcome = run
        .sessions
        .report_status(&server.0, &server.1, loaded(), true);
    run.step("report-server-tab", nothing(outcome));
    let outcome = run.sessions.report_status(
        &blank.0,
        &blank.1,
        Status {
            nav_status: NavStatus::LoadFailed {
                url: "http://localhost:1/".into(),
                title: String::new(),
                code: -102,
                description: "ERR_CONNECTION_REFUSED".into(),
                download: None,
            },
            can_go_back: true,
            can_go_forward: false,
        },
        false,
    );
    run.step("report-failed", nothing(outcome));
    let outcome = run
        .sessions
        .report_status("thread-1", "tab_404", loaded(), false);
    run.step("report-unknown", nothing(outcome));
    let outcome = run.sessions.resize(
        &server.0,
        &server.1,
        Viewport::Preset {
            width: 375,
            height: 667,
            preset_id: "iphone-se".into(),
        },
    );
    run.step("resize", snapshot(outcome));
    let outcome = run.sessions.adjust(
        &server.0,
        &server.1,
        Some(ColorScheme::Light),
        Some(1.0),
        Adjustment {
            hard_reload: true,
            clear: Some(Clear::Cache),
        },
    );
    run.step("adjust", snapshot(outcome));
    let outcome = run.sessions.adjust(
        &server.0,
        &server.1,
        None,
        Some(0.5),
        Adjustment::default(),
    );
    run.step("adjust-zoom", snapshot(outcome));
    let outcome = run.sessions.mark_headless(&server.0, &server.1);
    run.step("headless", nothing(outcome));
    let outcome = run.sessions.mark_headless(&server.0, &server.1);
    run.step("headless-again", nothing(outcome));
    let outcome = run.sessions.request_reveal(&owned.0, &owned.1, false);
    run.step("reveal", nothing(outcome));
    let listed = run.sessions.list("thread-1").to_value();
    run.step("list", Ok(listed));
    run.sessions.close(&blank.0, Some(&blank.1));
    run.step("close-one", Ok(Value::Null));
    run.sessions.close("thread-1", Some("tab_404"));
    run.step("close-unknown", Ok(Value::Null));
    run.sessions.close("thread-1", None);
    run.step("close-thread", Ok(Value::Null));
    let listed = run.sessions.list("thread-1").to_value();
    run.step("list-after", Ok(listed));
    let listed = run.sessions.list("thread-2").to_value();
    run.step("list-other", Ok(listed));

    // The process's own random ids, and numbers written as JavaScript does.
    let epoch = run.sessions.epoch().to_owned();
    let text = talia_json::stringify(&Value::Array(run.steps)).replace(&epoch, "<epoch>");
    let mut ours: Value = serde_json::from_str(&text).expect("json");
    mask_reveal_ids(&mut ours);
    let upstream: Value =
        serde_json::from_str(include_str!("../fixtures/sessions.json")).expect("fixture");
    let ours = ours.as_array().expect("steps");
    let upstream = upstream.as_array().expect("steps");
    for (ours, upstream) in ours.iter().zip(upstream) {
        // Compared as text: the order of the keys is part of the wire.
        assert_eq!(
            talia_json::stringify(ours),
            talia_json::stringify(upstream),
            "{}",
            upstream["name"]
        );
    }
    assert_eq!(ours.len(), upstream.len());
}

fn mask_reveal_ids(value: &mut Value) {
    match value {
        Value::Array(items) => items.iter_mut().for_each(mask_reveal_ids),
        Value::Object(map) => {
            if let Some(request) = map.get_mut("revealRequest") {
                request["id"] = "<id>".into();
            }
            map.values_mut().for_each(mask_reveal_ids);
        }
        _ => {}
    }
}

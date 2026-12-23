//! The usage of two machines side by side, for pictures and tests.

use serde_json::{Value, json};
use talia_native_client::Machine;
use talia_native_client::connection::State as Connection;

use crate::app::usage::{Breakdown, Metric};
use crate::app::{App, Main, Screen};
use crate::scenes::NOW;
use crate::{settings_scenes, usage_rest_scenes, usage_scenes};

/// What "Tower" answers: the same sessions of another machine, and a model of its own.
#[must_use]
pub fn tower_summary() -> Value {
    let mut summary = usage_scenes::summary();
    for source in summary["sources"].as_array_mut().into_iter().flatten() {
        source["fingerprint"]["hostId"] = "tower".into();
    }
    for bucket in summary["buckets"].as_array_mut().into_iter().flatten() {
        if bucket["model"] == "gpt-6-sol" {
            bucket["model"] = "gpt-6-terra".into();
        }
    }
    summary
}

fn known(id: &str, label: &str) -> Machine {
    Machine {
        environment_id: id.to_owned(),
        label: label.to_owned(),
        origin: format!("https://{id}.example.test"),
        current: id == "env-desk",
    }
}

fn tower(app: &mut App, dark: bool) -> Option<Box<Main>> {
    settings_scenes::limits(app, dark, 46);
    let screen = std::mem::replace(&mut app.screen, Screen::Pairing(Box::default()));
    let Screen::Main(mut main) = screen else {
        return None;
    };
    main.environment = "Tower".into();
    main.view.connection = Connection::Connected { failures: 0 };
    // What it has asked so far stays: an answer to one of those questions is still waited for.
    Some(main)
}

/// "Desk" with its figures, "Tower" connected and asked, and "Cellar" which could not be reached.
pub fn three(app: &mut App, dark: bool, metric: Metric) {
    let Some(other) = tower(app, dark) else {
        return;
    };
    settings_scenes::limits(app, dark, 46);
    if let Some(main) = app.main_mut() {
        main.environment = "Desk".into();
        main.view.connection = Connection::Connected { failures: 0 };
    }
    app.machines.known = vec![
        known("env-desk", "Desk"),
        known("env-tower", "Tower"),
        known("env-cellar", "Cellar"),
    ];
    app.machines.current = Some("env-desk".to_owned());
    app.machines.hold_screen("env-tower", other);
    if let Some(main) = app.main_mut() {
        main.usage.metric = metric;
        main.usage.breakdown = Breakdown::Model;
        main.open_usage(NOW);
        usage_scenes::answer(main, usage_scenes::summary());
    }
    app.usage_tick(NOW);
}

/// [`three`] once "Tower" has answered too.
pub fn answered(app: &mut App, dark: bool) {
    three(app, dark, Metric::Cost);
    if let Some(other) = app.scripted_aside("env-tower") {
        usage_scenes::answer(other, tower_summary());
    }
}

/// The settings of "Tower": its own input price of one model, and a model mapped to another.
#[must_use]
pub fn tower_settings() -> Value {
    let mut settings = usage_rest_scenes::settings();
    settings["usagePriceOverrides"]["gpt-6-sol"]["inputCostPerMillionTokens"] = json!(2.5);
    settings
}

/// "Custom model prices" for "Desk" and "Tower", which do not agree on one rate.
pub fn prices(app: &mut App, dark: bool) {
    three(app, dark, Metric::Cost);
    usage_rest_scenes::configure(app, &usage_rest_scenes::settings());
    if let Some(tower) = app.scripted_aside("env-tower") {
        tower.configured(&json!({"type": "snapshot", "config": {
            "environment": {"capabilities": {"usageModelAliases": true}},
            "providers": [], "settings": tower_settings()}}));
        usage_scenes::answer(tower, tower_summary());
    }
    if let Some(main) = app.main_mut() {
        usage_scenes::session(main);
        main.open_prices(None);
    }
    // The dialog learns of the other machines here and asks what may be done on them.
    app.usage_tick(NOW);
    if let Some(tower) = app.scripted_aside("env-tower") {
        usage_scenes::session(tower);
    }
    app.usage_tick(NOW);
}

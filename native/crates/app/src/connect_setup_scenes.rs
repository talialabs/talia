//! What comes after a sign-in to Talia Connect, and the question of the first start: made-up states
//! for the pictures and tests.

use std::sync::Arc;

use serde_json::Value;
use talia_native_client::connect::{Refusal, SignIn};

use crate::app::connect_setup::Step;
use crate::app::first_run::Welcome;
use crate::app::settings::Page;
use crate::app::welcome_pages::Place;
use crate::app::{App, Main};
use crate::connect_devices_scenes::requires;
use crate::connect_switch_scenes::{
    linked, may_everything, no_place, says, unlinked, unlinked_for,
};
use crate::scenes::Scene;
use crate::{connect_scenes, first_run_scenes, settings_scenes};

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("connect-setup", |app| publish(app, false)),
    ("connect-setup-dark", |app| publish(app, true)),
    ("connect-setup-full", |app| full(app, false)),
    ("connect-setup-full-dark", |app| full(app, true)),
    ("connect-setup-devices", |app| devices(app, false)),
    ("connect-setup-devices-dark", |app| devices(app, true)),
    ("connect-setup-no-others", |app| no_others(app, false)),
    ("connect-setup-no-others-dark", |app| no_others(app, true)),
    ("connect-setup-unlisted", |app| unlisted(app, false)),
    ("connect-setup-unlisted-dark", |app| unlisted(app, true)),
    ("connect-setup-left-out", |app| left_out(app, false)),
    ("connect-setup-left-out-dark", |app| left_out(app, true)),
    ("connect-setup-command", |app| command(app, false)),
    ("connect-setup-command-dark", |app| command(app, true)),
    ("welcome-sign-in", |app| welcome(app, false)),
    ("welcome-sign-in-dark", |app| welcome(app, true)),
];

/// The server on this computer is "Workshop", it is shown, and it has said that it stands so.
fn stands(app: &mut App, dark: bool, state: &Value) {
    connect_scenes::signed_in(app, dark, Page::Home);
    for one in &mut app.machines.known {
        match one.environment_id.as_str() {
            "workshop" => "http://127.0.0.1:3773".clone_into(&mut one.origin),
            "laptop" => "https://laptop.example.ts.net".clone_into(&mut one.origin),
            _ => {}
        }
    }
    let now = app.time();
    if let Some(main) = app.main_mut() {
        main.set_config(&settings_scenes::config(46));
        requires(main, false);
        main.ask_session();
        may_everything(main, "loopback-browser");
        main.ask_connect_state(now);
        says(main, state);
        main.close_settings();
    }
}

fn publish(app: &mut App, dark: bool) {
    stands(app, dark, &unlinked());
    app.show_setup(Step::Publish);
}

/// The account has all the machines that it may have.
fn full(app: &mut App, dark: bool) {
    publish(app, dark);
    if let Some(main) = app.main_mut() {
        main.show_connect_failure(no_place());
    }
}

fn devices(app: &mut App, dark: bool) {
    stands(app, dark, &linked());
    app.show_setup(Step::Devices);
}

/// The account has no machine but this computer.
fn no_others(app: &mut App, dark: bool) {
    devices(app, dark);
    Arc::make_mut(&mut app.connect.roster).machines.clear();
}

/// The account's list could not be read again.
fn unlisted(app: &mut App, dark: bool) {
    devices(app, dark);
    Arc::make_mut(&mut app.connect.roster).problem = Some(Refusal::unreachable());
}

/// The organization that manages the server does not allow it.
fn left_out(app: &mut App, dark: bool) {
    stands(app, dark, &unlinked());
    if let Some(main) = app.main_mut() {
        denies(main);
    }
    app.show_setup(Step::Devices);
}

/// This app may do too little on this computer's server.
fn command(app: &mut App, dark: bool) {
    stands(app, dark, &unlinked_for("never"));
    app.show_setup(Step::Devices);
}

/// The server's organization does not allow Talia Connect.
fn denies(main: &mut Main) {
    let mut config = main.server_config().value().clone();
    config["managedPolicy"] = serde_json::json!({
        "organization": "Example Corp", "limits": {"connect": false},
    });
    main.set_config(&config);
}

fn welcome(app: &mut App, dark: bool) {
    let mut last = Welcome::default();
    last.place = Place::Connect;
    first_run_scenes::shown(app, last);
    app.dark = Some(dark);
    app.connect.shows(SignIn::Out { why: None });
}

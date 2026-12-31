//! The switch "Talia Connect" of a machine: made-up states for its pictures and tests.

use std::sync::Arc;

use serde_json::{Value, json};
use talia_native_client::connect::{
    Ask, Failure, Heard, Known, LinkState, LinkStep, Reach, SignIn, Told,
};
use talia_native_client::ssh::Target;
use talia_native_client::{Action, Event, Machine};

pub use crate::access_scenes::may_everything;
use crate::app::settings::Page;
use crate::app::{App, Main, Server};
use crate::connect_devices_scenes::{requires, snapshot};
use crate::connect_scenes::machine;
use crate::scenes::Scene;
use crate::{access_scenes, connect_scenes, settings_scenes};

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("connect-switch-off", |app| off(app, false)),
    ("connect-switch-off-dark", |app| off(app, true)),
    ("connect-switch-signed-out", |app| signed_out(app, false)),
    ("connect-switch-signed-out-dark", |app| {
        signed_out(app, true)
    }),
    ("connect-switch-works", |app| works(app, false)),
    ("connect-switch-works-dark", |app| works(app, true)),
    ("connect-switch-on", |app| on(app, false)),
    ("connect-switch-on-dark", |app| on(app, true)),
    ("connect-switch-home-off", |app| home(app, false, false)),
    ("connect-switch-home-off-dark", |app| home(app, true, false)),
    ("connect-switch-home-on", |app| home(app, false, true)),
    ("connect-switch-home-on-dark", |app| home(app, true, true)),
    ("connect-switch-loopback", |app| {
        loopback(app, false, &unlinked())
    }),
    ("connect-switch-loopback-dark", |app| {
        loopback(app, true, &unlinked());
    }),
    ("connect-switch-loopback-on", |app| {
        loopback(app, false, &linked_at_home(true));
    }),
    ("connect-switch-loopback-on-dark", |app| {
        loopback(app, true, &linked_at_home(true));
    }),
    ("connect-switch-loopback-unsure", |app| {
        loopback(app, false, &Value::Null);
    }),
    ("connect-switch-loopback-unsure-dark", |app| {
        loopback(app, true, &Value::Null);
    }),
    ("connect-switch-away", |app| away(app, false)),
    ("connect-switch-away-dark", |app| away(app, true)),
    ("connect-switch-full", |app| full(app, false)),
    ("connect-switch-full-dark", |app| full(app, true)),
    ("connect-switch-no-room", |app| no_room(app, false)),
    ("connect-switch-no-room-dark", |app| no_room(app, true)),
    ("connect-switch-there", |app| there(app, false, "press")),
    ("connect-switch-there-dark", |app| {
        there(app, true, "press");
    }),
    ("connect-switch-failed", |app| failed(app, false)),
    ("connect-switch-failed-dark", |app| failed(app, true)),
    ("connect-switch-command", |app| there(app, false, "never")),
    ("connect-switch-command-dark", |app| {
        there(app, true, "never");
    }),
    ("connect-switch-older", |app| older(app, false)),
    ("connect-switch-older-dark", |app| older(app, true)),
    ("connect-switch-unencrypted", |app| unencrypted(app, false)),
    ("connect-switch-unencrypted-dark", |app| {
        unencrypted(app, true);
    }),
    ("connect-switch-ssh", |app| over_ssh(app, false)),
    ("connect-switch-ssh-dark", |app| over_ssh(app, true)),
];

#[must_use]
pub fn signed_in() -> SignIn {
    SignIn::In {
        id: "sign-in-1".to_owned(),
        user: Some("user_1".to_owned()),
        identity: Some("someone@example.org".to_owned()),
    }
}

/// A machine that is in nobody's account.
#[must_use]
pub fn unlinked() -> Value {
    json!({"linked": false, "cloudUserId": null, "relayUrl": null, "relayIssuer": null,
        "managedTunnelActive": false, "publishAgentActivity": false, "linkRevoked": false,
        "linkableHere": true})
}

/// The same, for a sign-in without the right to link it, which stands so to getting it.
#[must_use]
pub fn unlinked_for(right: &str) -> Value {
    let mut state = unlinked();
    state["linkableHere"] = json!(false);
    state["connectRight"] = json!(right);
    state["connectCommand"] = json!("~/.local/share/talia-app/talia connect");
    state
}

/// The machine did not give the right to link it.
#[must_use]
pub fn not_given() -> Failure {
    let words = "Could not switch Talia Connect on: The server did not answer in time.";
    Failure {
        words: words.to_owned(),
        short: words.to_owned(),
        full: None,
        ..no_place()
    }
}

/// One of the person's own, whose tunnel is open.
#[must_use]
pub fn linked() -> Value {
    json!({"linked": true, "cloudUserId": "user_1", "relayUrl": "https://relay.example.org",
        "relayIssuer": "https://relay.example.org", "managedTunnelActive": true,
        "publishAgentActivity": false, "holdWebhooksWhileOffline": false, "linkRevoked": false,
        "linkableHere": true, "reachability": {"status": "reachable", "checkedAt": "2026-12-21T11:59:40.000Z",
            "readyConnections": 4, "protocol": "quic"}})
}

/// Where Talia Connect leads to the machine in the pictures: a name that nobody has.
pub const ANYWHERE: &str = "prod-0123456789abcdef.example.org";

/// The same as [`linked`], which also says where that is, as while its tunnel is open.
#[must_use]
pub fn linked_open() -> Value {
    let mut state = linked();
    state["tunnelHostname"] = ANYWHERE.into();
    state
}

/// What was asked about the link, in turn: with None how it stands, else what it is switched to.
#[must_use]
pub fn asked(main: &Main) -> Vec<(u64, Option<bool>)> {
    let Server::Scripted(actions) = &main.server else {
        return Vec::new();
    };
    let asked = actions.iter().filter_map(|action| match action {
        Action::Connect {
            ask: Ask::Hold { .. } | Ask::AtHome { .. },
            ..
        } => None,
        Action::Connect { number, ask } => Some((
            *number,
            match ask {
                Ask::Switch { on, .. } => Some(*on),
                Ask::State | Ask::Look | Ask::Hold { .. } | Ask::AtHome { .. } => None,
            },
        )),
        _ => None,
    });
    asked.collect()
}

/// The machine says how it stands, when it was asked.
pub fn says(main: &mut Main, state: &Value) {
    says_over(main, state, true);
}

/// The same over a way over which its word for its addresses counts or does not.
pub fn says_over(main: &mut Main, state: &Value, is_sure: bool) {
    let Ok(state) = serde_json::from_value::<LinkState>(state.clone()) else {
        return;
    };
    let state = state.heard(is_sure);
    let asks = asked(main).into_iter().rev();
    if let Some((number, _)) = asks.into_iter().find(|(_, switch)| switch.is_none()) {
        let heard = Heard::State(Known::Read(Box::new(state)));
        main.heard(Event::Connect { number, heard });
    }
}

impl App {
    /// The account has the shown machine, at this address.
    pub fn list_shown(&mut self, origin: &str) {
        let mut one = machine(
            self.shown_server(),
            "Machine",
            "2026-12-20T09:00:00Z",
            Reach::Online,
        );
        origin.clone_into(&mut one.linked.origin);
        Arc::make_mut(&mut self.connect.roster).machines = vec![one];
    }
}

/// What "Hold webhooks while offline" was switched to, in turn, with the numbers.
#[must_use]
pub fn holds(main: &Main) -> Vec<(u64, bool)> {
    let Server::Scripted(actions) = &main.server else {
        return Vec::new();
    };
    let holds = actions.iter().filter_map(|action| match action {
        Action::Connect {
            number,
            ask: Ask::Hold { on },
        } => Some((*number, *on)),
        _ => None,
    });
    holds.collect()
}

/// The same of "Local network access".
#[must_use]
pub fn at_home(main: &Main) -> Vec<(u64, bool)> {
    let Server::Scripted(actions) = &main.server else {
        return Vec::new();
    };
    let presses = actions.iter().filter_map(|action| match action {
        Action::Connect {
            number,
            ask: Ask::AtHome { on },
        } => Some((*number, *on)),
        _ => None,
    });
    presses.collect()
}

/// The same as [`linked`], by a server that can let the devices of the account in at home.
#[must_use]
pub fn linked_at_home(on: bool) -> Value {
    let mut state = linked();
    state["accountDevicesAtHome"] = on.into();
    state["homeAddresses"] = if on {
        json!(["http://192.168.1.20:3773", "http://100.101.1.2:3773"])
    } else {
        json!([])
    };
    state
}

/// What comes of the last press.
pub fn told(main: &mut Main, told: Told) {
    let asks = asked(main).into_iter().rev();
    if let Some((number, _)) = asks.into_iter().find(|(_, switch)| switch.is_some()) {
        let heard = Heard::Told(told);
        main.heard(Event::Connect { number, heard });
    }
}

/// The account has all the machines that it may have.
#[must_use]
pub fn no_place() -> Failure {
    let words = "Your account already has its 5 machines, which is all it may have. Take one out \
        of the account that you do not use, then turn this on again.";
    Failure {
        words: words.to_owned(),
        short: words.to_owned(),
        full: Some(5),
        trace: None,
        listed: false,
        otherwise: None,
    }
}

/// The page about phones, of a machine that stands so. None: it has not answered.
pub(crate) fn phone(app: &mut App, dark: bool, sign_in: SignIn, state: Option<&Value>) {
    access_scenes::open(app, dark, "https://box.example.ts.net");
    app.connect.shows(sign_in);
    // The shown server is the one on this computer.
    let id = app.shown_server().to_owned();
    app.machines.known.retain(|one| one.environment_id != id);
    app.machines.known.push(Machine {
        environment_id: id,
        label: "Box".to_owned(),
        origin: "http://127.0.0.1:4773".to_owned(),
        current: true,
    });
    let now = app.time();
    if let Some(main) = app.main_mut() {
        main.set_config(&settings_scenes::config(46));
        requires(main, false);
        main.open_settings(Page::Phone);
        main.want_connect_state(true, now);
        main.ask_connect_state(now);
        if let Some(state) = state {
            says(main, state);
        }
    }
}

fn page(app: &mut App, dark: bool, sign_in: SignIn, state: &Value) {
    access_scenes::open(app, dark, "https://box.example.ts.net");
    app.connect.shows(sign_in);
    let now = app.time();
    if let Some(main) = app.main_mut() {
        main.set_config(&settings_scenes::config(46));
        requires(main, false);
        main.access_event(&snapshot(&[], &[]));
        main.ask_connect_state(now);
        says(main, state);
    }
}

fn off(app: &mut App, dark: bool) {
    page(app, dark, signed_in(), &unlinked());
}

fn signed_out(app: &mut App, dark: bool) {
    page(app, dark, SignIn::Out { why: None }, &unlinked());
}

fn on(app: &mut App, dark: bool) {
    page(app, dark, signed_in(), &linked());
    connect_scenes::has_tunnels(app, 2, 5);
}

/// Whether the devices of the account get in at home without the tunnel.
fn home(app: &mut App, dark: bool, on: bool) {
    page(app, dark, signed_in(), &linked_at_home(on));
    connect_scenes::has_tunnels(app, 2, 5);
}

/// A server that listens on this computer alone, and what it says of the port at home. Null: it has
/// not answered.
fn loopback(app: &mut App, dark: bool, state: &Value) {
    access_scenes::open(app, dark, "http://127.0.0.1:4773");
    app.connect.shows(signed_in());
    let now = app.time();
    if let Some(main) = app.main_mut() {
        main.set_config(&settings_scenes::config(46));
        requires(main, false);
        main.access_event(&snapshot(&[], &[]));
        main.ask_connect_state(now);
        if !state.is_null() {
            says(main, state);
        }
    }
}

/// The account has all the machines that it may have, and nobody has pressed yet.
fn no_room(app: &mut App, dark: bool) {
    page(app, dark, signed_in(), &unlinked());
    connect_scenes::has_tunnels(app, 5, 5);
}

/// The same as [`linked_open`], but nobody gets there.
#[must_use]
pub fn linked_unreached() -> Value {
    let mut state = linked_open();
    state["reachability"] = json!({"status": "unreachable",
        "checkedAt": "2026-12-21T11:59:40.000Z", "cause": "edge_unreachable",
        "reason": "The tunnel cannot connect: port 7844 is blocked.", "hint": null,
        "fix": "Allow outgoing connections to port 7844 on this machine's network."});
    state
}

fn away(app: &mut App, dark: bool) {
    page(app, dark, signed_in(), &linked_unreached());
}

fn works(app: &mut App, dark: bool) {
    page(app, dark, signed_in(), &unlinked());
    if let Some(main) = app.main_mut() {
        main.show_connect_step(LinkStep::Opening);
    }
}

/// A press found only a way that nothing encrypts.
fn unencrypted(app: &mut App, dark: bool) {
    page(app, dark, signed_in(), &unlinked());
    if let Some(main) = app.main_mut() {
        main.show_connect_question("http://192.168.1.20:3773");
    }
}

fn full(app: &mut App, dark: bool) {
    no_room(app, dark);
    if let Some(main) = app.main_mut() {
        main.show_connect_failure(no_place());
    }
}

/// A machine that was paired without the right.
fn there(app: &mut App, dark: bool, right: &str) {
    page(app, dark, signed_in(), &unlinked_for(right));
}

fn failed(app: &mut App, dark: bool) {
    there(app, dark, "press");
    if let Some(main) = app.main_mut() {
        main.show_connect_failure(not_given());
    }
}

/// An older server that the app gets to over SSH: what is to be run is a line for this computer.
fn over_ssh(app: &mut App, dark: bool) {
    older(app, dark);
    if let Some(main) = app.main_mut() {
        main.open_in.ssh = Target::typed("workshop", "", "").ok();
    }
}

fn older(app: &mut App, dark: bool) {
    let mut state = unlinked();
    state["linkableHere"] = json!(false);
    page(app, dark, signed_in(), &state);
    if let Some(main) = app.main_mut() {
        main.environment = "Workshop".into();
    }
}

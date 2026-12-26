//! "Phone & browser" in the settings: made-up states for its pictures and tests.

use serde_json::Value;
use talia_native_client::connect::SignIn;

use crate::app::App;
use crate::connect_switch_scenes::{linked, linked_unreached, phone, signed_in, unlinked};
use crate::scenes::Scene;

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("phone-reached", |app| shows(app, false, &linked())),
    ("phone-reached-dark", |app| shows(app, true, &linked())),
    ("phone-off", |app| shows(app, false, &unlinked())),
    ("phone-off-dark", |app| shows(app, true, &unlinked())),
    ("phone-shut", |app| shows(app, false, &linked_unreached())),
    ("phone-shut-dark", |app| {
        shows(app, true, &linked_unreached());
    }),
    ("phone-signed-out", |app| signed_out(app, false)),
    ("phone-signed-out-dark", |app| signed_out(app, true)),
    ("phone-unchecked", |app| shows(app, false, &unchecked())),
    ("phone-asking", |app| phone(app, false, signed_in(), None)),
];

/// Its tunnel is open, and nobody has looked yet where it leads.
fn unchecked() -> Value {
    let mut state = linked();
    if let Some(state) = state.as_object_mut() {
        state.remove("reachability");
    }
    state
}

fn shows(app: &mut App, dark: bool, state: &Value) {
    phone(app, dark, signed_in(), Some(state));
}

fn signed_out(app: &mut App, dark: bool) {
    let out = SignIn::Out { why: None };
    phone(app, dark, out, Some(&unlinked()));
}

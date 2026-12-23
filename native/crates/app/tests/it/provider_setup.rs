//! Installing a provider from its page: the "Runtime" row under "Setup".

use rune::Runtime;
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native_client::Action;

use crate::providers::{WHOLE, answer, press, sized};
use crate::window::actions;

/// The last call, which is of `method`: its number and payload.
fn called(runtime: &Runtime<App>, method: &str) -> (u64, Value) {
    match actions(runtime).last() {
        Some(Action::Call { number, call }) => {
            assert_eq!(call.method, method);
            (*number, call.payload.clone())
        }
        other => panic!("nothing was asked for: {other:?}"),
    }
}

fn said(runtime: &Runtime<App>, words: &str) -> bool {
    format!("{:?}", runtime.elements()).contains(words)
}

#[test]
fn a_program_that_is_downloading_can_be_cancelled_and_tried_again() {
    let mut runtime = sized("providers-install", WHOLE);
    assert!(said(&runtime, "Installing on Lighthouse…"));
    assert!(said(&runtime, "42.0 / 98.0 MB  43%"));
    assert!(runtime.find("provider-install").is_none());

    press(&mut runtime, "provider-install-cancel");
    let (number, payload) = called(&runtime, "provider.install.cancel");
    assert_eq!(
        payload,
        json!({"instanceId": "claude_work", "operationId": "install-1"})
    );
    let cancelled = json!({"phase": "cancelled", "message": "The installation was cancelled."});
    answer(&mut runtime, number, Ok(cancelled));
    assert!(said(&runtime, "The installation was cancelled."));

    press(&mut runtime, "provider-install");
    let (number, payload) = called(&runtime, "provider.install.start");
    assert_eq!(payload, json!({"instanceId": "claude_work"}));
    answer(&mut runtime, number, Err("No room left."));
    assert!(said(&runtime, "No room left."));
    assert!(said(&runtime, "Retry installation"));
}

#[test]
fn a_downloaded_runtime_is_removed_only_after_the_question() {
    let mut runtime = sized("providers-install-remove", WHOLE);
    assert!(said(
        &runtime,
        "Remove the downloaded Antigravity runtime from Lighthouse?"
    ));
    let before = actions(&runtime).len();
    press(&mut runtime, "remove-cancel");
    assert_eq!(actions(&runtime).len(), before);

    press(&mut runtime, "provider-install-remove");
    for _ in 0..8 {
        runtime.frame(0.1);
    }
    press(&mut runtime, "remove-confirm");
    let (_, payload) = called(&runtime, "provider.install.remove");
    assert_eq!(payload, json!({"instanceId": "antigravity"}));
}

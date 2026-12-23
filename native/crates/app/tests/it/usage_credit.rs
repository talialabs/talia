//! Using a banked reset credit, with scripted answers only.

use rune::Runtime;
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::app::usage::Metric;
use talia_native_client::usage::pools::REFRESH;
use talia_native_client::{Action, Event, NOT_REACHED, Refusal};

use crate::window::{actions, main_of};
use crate::{scene, settle};

const CONSUME: &str = "provider.consumeResetCredit";

fn main_of_mut(runtime: &mut Runtime<App>) -> &mut talia_native::app::Main {
    runtime.state.main_mut().expect("the main screen")
}

fn sent(runtime: &Runtime<App>, method: &str) -> Vec<(u64, Value)> {
    let found = actions(runtime).iter().filter_map(|action| match action {
        Action::Call { number, call } if call.method == method => {
            Some((*number, call.payload.clone()))
        }
        _ => None,
    });
    found.collect()
}

fn answer(runtime: &mut Runtime<App>, method: &str, value: Result<Value, Refusal>) {
    let number = sent(runtime, method).last().expect("a call").0;
    let main = runtime.state.main_mut().expect("the main screen");
    main.heard(Event::Answered {
        number,
        answer: value,
    });
    settle(runtime);
}

fn press(runtime: &mut Runtime<App>, key: &str) {
    assert!(runtime.find(key).is_some(), "no {key}");
    runtime.click(key);
    settle(runtime);
}

fn confirm_key(runtime: &Runtime<App>) -> String {
    let asked = main_of(runtime).credit_asked().expect("a question");
    format!("confirm-credit:{}", asked.input)
}

fn use_the_first(runtime: &mut Runtime<App>) {
    press(runtime, "use-credit:0");
    let key = confirm_key(runtime);
    press(runtime, &key);
}

#[test]
fn a_credit_is_asked_about_first_and_sent_once() {
    let mut runtime = scene("usage-limits");
    press(&mut runtime, "use-credit:0");
    assert!(sent(&runtime, CONSUME).is_empty());
    press(&mut runtime, "keep-credit");
    assert!(main_of(&runtime).credit_asked().is_none());
    use_the_first(&mut runtime);
    assert_eq!(sent(&runtime, CONSUME).len(), 1);
    assert!(sent(&runtime, CONSUME)[0].1["instanceId"].is_string());
    // While it is not answered there is nothing to press.
    press(&mut runtime, "use-credit:0");
    assert!(main_of(&runtime).credit_asked().is_none());
    answer(&mut runtime, CONSUME, Ok(json!({"outcome": "reset"})));
    assert_eq!(
        main_of(&runtime).credit_said(),
        Some("Reset applied. Your windows have cleared.")
    );
    assert_eq!(sent(&runtime, CONSUME).len(), 1);
}

#[test]
fn after_a_lost_answer_the_limits_are_read_before_another_credit() {
    let mut runtime = scene("usage-limits");
    use_the_first(&mut runtime);
    let lost = Refusal {
        tag: NOT_REACHED.to_owned(),
        text: "gone".to_owned(),
    };
    answer(&mut runtime, CONSUME, Err(lost.clone()));
    let said = main_of(&runtime).credit_said().expect("words");
    assert!(said.contains("may have been used"), "{said}");
    press(&mut runtime, "use-credit:0");
    assert!(main_of(&runtime).credit_asked().is_none());
    // The server answers `Ok` also where it read nothing: the limits have not moved.
    answer(&mut runtime, REFRESH, Ok(json!({"providers": []})));
    press(&mut runtime, "use-credit:0");
    assert!(main_of(&runtime).credit_asked().is_none());
    press(&mut runtime, "read-limits-again");
    reported(&mut runtime, |provider| {
        provider["usageLimits"]["checkedAt"] = json!("2099-01-01T00:00:00.000Z");
    });
    answer(&mut runtime, REFRESH, Ok(json!({"providers": []})));
    press(&mut runtime, "use-credit:0");
    assert!(main_of(&runtime).credit_asked().is_some());
    assert_eq!(sent(&runtime, CONSUME).len(), 1);
}

/// The server's word on the providers, each changed by `change`.
fn reported(runtime: &mut Runtime<App>, change: impl Fn(&mut Value)) {
    let main = main_of_mut(runtime);
    let mut providers = main.server_config().value()["providers"].clone();
    for provider in providers.as_array_mut().expect("providers") {
        change(provider);
    }
    main.configured(&json!({"type": "providerStatuses", "payload": {"providers": providers}}));
    settle(runtime);
}

#[test]
fn a_question_is_not_answered_for_another_login() {
    let mut runtime = scene("usage-credit");
    let asked = main_of(&runtime)
        .credit_asked()
        .expect("a question")
        .clone();
    // The same instance, signed in to another account with as many credits.
    reported(&mut runtime, |provider| {
        provider["auth"]["email"] = json!("other@example.org");
    });
    main_of_mut(&mut runtime).use_credit();
    settle(&mut runtime);
    assert!(sent(&runtime, CONSUME).is_empty(), "{asked:?}");
    assert_eq!(
        main_of(&runtime).credit_said(),
        Some("The limits have changed. Nothing was sent.")
    );
}

#[test]
fn leaving_the_tab_forgets_the_question() {
    let mut runtime = scene("usage-credit");
    main_of_mut(&mut runtime).show_usage_metric(Metric::Tokens, 0);
    assert!(main_of(&runtime).credit_asked().is_none());
}

#[test]
fn a_question_about_limits_that_changed_sends_nothing() {
    let mut runtime = scene("usage-credit");
    let key = confirm_key(&runtime);
    main_of_mut(&mut runtime)
        .configured(&json!({"type": "providerStatuses", "payload": {"providers": []}}));
    settle(&mut runtime);
    assert!(runtime.find(&key).is_none());
    main_of_mut(&mut runtime).use_credit();
    settle(&mut runtime);
    assert!(sent(&runtime, CONSUME).is_empty());
}

#[test]
fn a_managed_policy_leaves_the_credits() {
    let mut runtime = scene("usage-limits");
    let main = main_of_mut(&mut runtime);
    let mut config = main.server_config().value().clone();
    config["managedPolicy"] =
        json!({"organization": "Example Corp", "lockedSettings": ["providerInstances"]});
    main.set_config(&config);
    settle(&mut runtime);
    press(&mut runtime, "use-credit:0");
    assert!(main_of(&runtime).credit_asked().is_none());
}

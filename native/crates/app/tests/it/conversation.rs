//! What is done with a thread's messages and runs.

use rune::Runtime;
use serde_json::json;
use talia_native::app::App;
use talia_native_client::{Action, Event};

use crate::window::actions;
use crate::{scene, settle};

fn click(runtime: &mut Runtime<App>, key: &str) {
    assert!(runtime.find(key).is_some(), "no {key}");
    runtime.click(key);
    settle(runtime);
}

#[test]
fn a_failed_run_is_sent_again_once_and_its_strip_can_be_put_away() {
    let mut runtime = scene("run-failed");
    let sent = actions(&runtime).len();
    click(&mut runtime, "retry");
    // Under way: a second press does nothing.
    click(&mut runtime, "retry");
    let asked = &actions(&runtime)[sent..];
    let [Action::Call { call, .. }] = asked else {
        panic!("{asked:?}");
    };
    assert_eq!(call.payload["type"], "message.dispatch");
    assert_eq!(call.payload["retryOfRunId"], "r1");
    assert_eq!(call.payload["text"], "Import last year's tide log.");

    // Taken, but the server has not said yet how the run goes on: still no second press.
    let &Action::Call { number, .. } = &asked[0] else {
        unreachable!();
    };
    let main = runtime.state.main_mut().expect("the main screen");
    let answer = Ok(json!({}));
    main.heard(Event::Answered { number, answer });
    settle(&mut runtime);
    click(&mut runtime, "retry");
    assert_eq!(actions(&runtime).len(), sent + 1);

    assert!(runtime.find("failed-run").is_some());
    click(&mut runtime, "dismiss");
    assert!(runtime.find("failed-run").is_none());
}

#[test]
fn a_sent_picture_opens_over_the_window_and_closes_again() {
    let mut runtime = scene("sent-pictures");
    // Each picture that is not here is asked for once.
    let asked = { actions(&runtime).iter() }
        .filter(|action| matches!(action, Action::Call { call, .. } if call.method == "assets.createUrl"))
        .count();
    assert_eq!(asked, 4);

    assert!(runtime.find("preview").is_none());
    click(&mut runtime, "picture:chart");
    assert!(runtime.find("preview").is_some());
    click(&mut runtime, "close-preview");
    assert!(runtime.find("preview").is_none());
}

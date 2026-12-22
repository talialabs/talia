//! What is done with a thread's messages and runs.

use rune::Runtime;
use talia_native::app::App;
use talia_native_client::Action;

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

    assert!(runtime.find("failed-run").is_some());
    click(&mut runtime, "dismiss");
    assert!(runtime.find("failed-run").is_none());
}

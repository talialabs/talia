//! The message that stays while the server brings over old threads.

use rune::Runtime;
use serde_json::{Value, json};
use talia_native::app::App;

use crate::{scene, settle};

fn told(runtime: &mut Runtime<App>, status: &str) {
    let event: Value = json!({"type": "legacyThreadMigration",
        "payload": {"status": status, "totalThreadCount": 1204}});
    let main = runtime.state.main_mut().expect("the main screen");
    main.restoring_heard(&event);
    settle(runtime);
}

fn said(runtime: &Runtime<App>) -> String {
    let words = (runtime.elements().into_iter()).filter_map(|element| element.text);
    words.collect::<Vec<_>>().join("\n")
}

#[test]
fn old_threads_being_moved_over_are_said_until_it_is_done() {
    let mut runtime = scene("limits");
    told(&mut runtime, "running");
    told(&mut runtime, "running");
    let words = said(&runtime);
    assert_eq!(
        words.matches("Restoring your threads…").count(),
        1,
        "{words}"
    );
    assert!(
        words.contains("Migrating 1,204 threads from the previous version."),
        "{words}"
    );
    told(&mut runtime, "complete");
    assert!(!said(&runtime).contains("Restoring your threads…"));
}

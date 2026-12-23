//! Against upstream's own answers (`tests/upstream/host_setup.record.ts`).

use serde_json::Value;

use super::*;
use crate::chrome::BrowserError;

#[test]
fn a_viewer_is_told_as_upstream_tells_it() {
    let recorded: Value =
        serde_json::from_str(include_str!("../../../tests/fixtures/host_setup.json"))
            .expect("the recording is JSON");
    assert_eq!(recorded["code"], CLOSE_CODE);
    let libraries: Vec<String> =
        serde_json::from_value(recorded["libraries"].clone()).expect("a list of names");
    let cases = recorded["cases"].as_array().expect("cases");
    assert!(!cases.is_empty());
    let mut shortened = 0;
    for case in cases {
        let text = |key: &str| case[key].as_str().expect("a text").to_owned();
        let (need, command) = (text("need"), text("command"));
        assert_eq!(
            talia_json::stringify(&message(&need, &command)),
            text("message")
        );
        let mut expected = text("reason");
        // Upstream's short command is of its own CLI.
        if expected.contains("npx t3") {
            shortened += 1;
            expected = talia_json::stringify(&json!({ "need": need, "command": SHORT }));
        }
        assert_eq!(reason(&need, &command), expected);
        assert!(reason(&need, &command).len() <= LONGEST_REASON);
        let error = if need == "sandbox" {
            BrowserError::Sandbox { command }
        } else {
            BrowserError::Libraries {
                libraries: libraries.clone(),
                command,
            }
        };
        assert_eq!(error.to_string(), text("error"));
    }
    assert!(shortened > 0);
}

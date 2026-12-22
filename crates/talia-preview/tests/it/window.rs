//! The frame window, against upstream's own.

use std::time::Duration;

use serde_json::{Value, json};
use talia_preview::stream::window::{Acked, Window};

#[test]
fn decides_as_upstream_over_every_recorded_run() {
    let runs: Vec<Vec<(String, u64, Value)>> =
        serde_json::from_str(include_str!("../fixtures/window.json")).expect("fixture");
    let mut fast_seen = false;
    for (number, steps) in runs.iter().enumerate() {
        let mut window = Window::default();
        for (step, (what, at, expected)) in steps.iter().enumerate() {
            let now = Duration::from_millis(*at);
            let answered = match what.as_str() {
                "canSend" => json!(window.can_send(now)),
                "sentProbe" => {
                    window.sent(now, true);
                    Value::Null
                }
                "sent" => {
                    window.sent(now, false);
                    Value::Null
                }
                "acked" => match window.acked(now) {
                    Some(Acked::Probe) => json!("probe"),
                    Some(Acked::Frame) => json!("frame"),
                    None => Value::Null,
                },
                _ => {
                    fast_seen |= window.fast();
                    json!([window.idle(), window.fast()])
                }
            };
            assert_eq!(&answered, expected, "run {number}, step {step}: {what}");
        }
    }
    assert!(fast_seen, "no run reaches a fast link");
}

//! `tests/upstream/breakdown.mjs` records the answers.

use serde_json::{Value, json};
use talia_claude_events::context_split;

#[test]
fn what_fills_the_window_is_read_as_upstream_reads_it() {
    let cases: Vec<Value> =
        serde_json::from_str(include_str!("../upstream/breakdown.json")).unwrap();
    for case in cases {
        let ours = context_split(&case["reply"]);
        assert_eq!(json!(ours), case["breakdown"], "{}", case["reply"]);
    }
}

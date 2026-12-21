//! What talia adds to upstream: room on the stack for deeply nested payloads,
//! and a bound on them.

use std::thread;

use serde_json::{Map, Value, json};
use talia_schema::schema;

fn nested(levels: usize) -> Value {
    let mut node = json!({"type": "identifier", "name": "a"});
    for _ in 0..levels {
        let mut not = Map::new();
        not.insert("type".to_owned(), json!("not"));
        not.insert("node".to_owned(), node);
        node = Value::Object(not);
    }
    node
}

/// Decodes on a thread with tokio's default worker stack.
fn decode(levels: usize) -> Result<(), String> {
    thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(move || {
            let found = schema("KeybindingWhenNode").expect("a recursive schema");
            found
                .decode(&nested(levels))
                .map(drop)
                .map_err(|error| error.message())
        })
        .expect("a thread")
        .join()
        .expect("no overflow")
}

#[test]
fn recursion_does_not_overflow() {
    // Around the change to a larger stack, and the most `JSON.parse` here reads.
    for levels in [30, 31, 32, 33, 90, 500] {
        assert_eq!(decode(levels), Ok(()), "{levels} levels");
    }
    let message = decode(600).expect_err("too deep");
    assert!(
        message.starts_with("Maximum schema depth exceeded"),
        "{message}"
    );
}

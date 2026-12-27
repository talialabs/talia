//! The program's words are read, and it is asked, as upstream does it
//! (`tests/upstream/record.mjs`). The `tailscale` here is `fake-tailscale.sh`;
//! the real one is never run.

mod again;
mod left;
mod managed;
mod parsed;
mod policy;
mod probe;

use std::sync::LazyLock;

use serde_json::Value;

pub(crate) static EXPECTED: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../upstream/expected.json")).expect("expected.json")
});

/// The rows of one list of `expected.json`.
pub(crate) fn rows(name: &str) -> &'static [Value] {
    EXPECTED[name].as_array().expect("a list")
}

//! Reading a thread over a link: `serve` gives this environment's threads to
//! the ones linked to it, `relay` gives a client here a thread of a linked one.

pub(crate) mod relay;
pub(crate) mod serve;

use std::fmt::Write as _;

use sha2::{Digest as _, Sha256};

const STREAM: &str = "/api/links/thread/stream";
const HISTORY: &str = "/api/links/thread/history";
const ITEM: &str = "/api/links/thread/item";

/// When the link now ends: each use keeps it for longer.
pub(crate) const EXPIRES_AT: &str = "t3-link-expires-at";

/// `linkedSnapshotHash`: of the snapshot's JSON as it is sent.
fn snapshot_hash(json: &str) -> String {
    let mut hash = String::with_capacity(64);
    for byte in Sha256::digest(json.as_bytes()) {
        // Writing to a `String` does not fail.
        let _ = write!(hash, "{byte:02x}");
    }
    hash
}

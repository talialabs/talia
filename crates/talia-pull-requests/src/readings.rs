//! The newest a detail or a summary has said of each pull request
//! (`lastGoodSummary`), which tells a diff that the branch has moved.

use std::sync::Mutex;

use indexmap::IndexMap;
use serde_json::{Value, json};
use talia_prims::DateTimeUtc;

use crate::answers::About;
use crate::list::lock;
use crate::summary::supersedes;

/// Upstream's `DETAIL_CACHE_CAPACITY`.
const HELD: usize = 128;

#[derive(Default)]
pub struct Readings(Mutex<IndexMap<About, Value>>);

impl Readings {
    /// Notes what `read`, a detail or a summary, says, unless a newer reading
    /// is held.
    pub(crate) fn note(&self, about: About, read: &Value) {
        let mut held = lock(&self.0);
        if !supersedes(held.get(&about), read) {
            return;
        }
        held.shift_remove(&about);
        if held.len() >= HELD {
            held.shift_remove_index(0);
        }
        let reading = json!({ "state": read["state"], "updatedAt": read["updatedAt"] });
        held.insert(about, reading);
    }

    /// When the pull request last changed, in milliseconds, as last seen.
    pub(crate) fn updated_at(&self, about: &About) -> Option<i64> {
        let held = lock(&self.0);
        let text = held.get(about)?["updatedAt"].as_str()?;
        DateTimeUtc::parse(text).map(DateTimeUtc::millis)
    }

    /// Drops the readings `which` names, with the answers about them.
    pub(crate) fn forget(&self, which: impl Fn(&About) -> bool) {
        lock(&self.0).retain(|about, _| !which(about));
    }
}

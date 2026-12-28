//! Issues of one repository that are read together (`issues.summaries`). On GitHub, where the app
//! looks at the linked ones every minute and which upstream does not have, what was read is held as
//! long as an issue read whole: two apps on one server then cost what one does. GitLab is asked each
//! time, as upstream does.

use std::collections::HashMap;
use std::sync::{Arc, PoisonError};

use indexmap::{IndexMap, IndexSet};
use serde_json::{Map, Value};

use super::{DETAIL_CAPACITY, DETAIL_TTL_MS, IssueService, Served};
use crate::tracker::TrackerError;

/// `None` for one that is not there.
type Summary = Option<Map<String, Value>>;

#[derive(Default)]
pub(super) struct Held {
    /// When each was read, and what.
    read: IndexMap<String, (i64, Summary)>,
    /// How often something was forgotten: a read that began before is not held.
    forgotten: u64,
    /// By repository: who asks now. The next waits, and finds what the first one read.
    asking: HashMap<String, Arc<tokio::sync::Mutex<()>>>,
}

/// Without those that are not there.
fn in_order<'a>(
    keys: &IndexSet<&'a str>,
    mut known: HashMap<&'a str, Summary>,
) -> Vec<Map<String, Value>> {
    let items = keys.iter().filter_map(|key| known.remove(key).flatten());
    items.collect()
}

impl IssueService {
    pub(super) fn forget_together(&self, key: &str) {
        let mut held = self.together.lock().unwrap_or_else(PoisonError::into_inner);
        held.read.shift_remove(key);
        held.forgotten += 1;
    }

    pub(super) async fn read_together(
        &self,
        served: &Served,
        keys: &[&str],
    ) -> Result<Vec<Map<String, Value>>, TrackerError> {
        if served.api.kind() != "github" {
            return served.api.summaries(served.scope(), keys).await;
        }
        let keys: IndexSet<&str> = keys.iter().copied().collect();
        let mut known: HashMap<&str, Summary> = HashMap::new();
        self.held_together(served, &keys, &mut known);
        if known.len() == keys.len() {
            return Ok(in_order(&keys, known));
        }
        let turn = {
            let mut held = self.together.lock().unwrap_or_else(PoisonError::into_inner);
            let repository = Self::detail_key(served, "");
            Arc::clone(held.asking.entry(repository).or_default())
        };
        let _turn = turn.lock().await;
        // Those before may have read it, or a write forgot it.
        known.clear();
        let forgotten = self.held_together(served, &keys, &mut known);
        let asked: Vec<&str> = { keys.iter().copied() }
            .filter(|key| !known.contains_key(key))
            .collect();
        if !asked.is_empty() {
            let items = served.api.summaries(served.scope(), &asked).await?;
            let mut found: HashMap<String, Map<String, Value>> = { items.into_iter() }
                .filter_map(|item| Some((item.get("key")?.as_str()?.to_owned(), item)))
                .collect();
            let now = self.clock.now_millis();
            let mut held = self.together.lock().unwrap_or_else(PoisonError::into_inner);
            let holds = held.forgotten == forgotten;
            for key in asked {
                let one = found.remove(key);
                if holds {
                    let place = Self::detail_key(served, key);
                    held.read.shift_remove(&place);
                    if held.read.len() >= DETAIL_CAPACITY {
                        held.read.shift_remove_index(0);
                    }
                    held.read.insert(place, (now, one.clone()));
                }
                known.insert(key, one);
            }
        }
        Ok(in_order(&keys, known))
    }

    /// Puts what is held of `keys` into `known`. Returns how often something was forgotten so far.
    fn held_together<'a>(
        &self,
        served: &Served,
        keys: &IndexSet<&'a str>,
        known: &mut HashMap<&'a str, Summary>,
    ) -> u64 {
        let now = self.clock.now_millis();
        let held = self.together.lock().unwrap_or_else(PoisonError::into_inner);
        for key in keys {
            let read = held.read.get(&Self::detail_key(served, key));
            if let Some((_, one)) = read.filter(|(at, _)| now - at < DETAIL_TTL_MS) {
                known.insert(*key, one.clone());
            }
        }
        held.forgotten
    }
}

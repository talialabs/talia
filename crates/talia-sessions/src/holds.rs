//! Instances whose program is being replaced
//! (`ProviderInstallationGate.ts`): while one is held, no process of it starts
//! and no session of Codex is taken up again, and one that was already opening
//! counts as work.

use std::collections::HashMap;
use std::sync::Arc;

use talia_contracts::ProviderInstanceId;
use tokio::sync::watch;

#[derive(Default)]
struct Counts {
    held: HashMap<ProviderInstanceId, usize>,
    opening: HashMap<ProviderInstanceId, usize>,
}

type Which = fn(&mut Counts) -> &mut HashMap<ProviderInstanceId, usize>;

fn held(counts: &mut Counts) -> &mut HashMap<ProviderInstanceId, usize> {
    &mut counts.held
}

fn opening(counts: &mut Counts) -> &mut HashMap<ProviderInstanceId, usize> {
    &mut counts.opening
}

/// How often each instance is held, and how many sessions of it are opening.
#[derive(Default)]
pub(crate) struct Holds(Arc<watch::Sender<Counts>>);

/// Counted until this drops.
pub(crate) struct Counted {
    counts: Arc<watch::Sender<Counts>>,
    which: Which,
    instances: Vec<ProviderInstanceId>,
}

impl Holds {
    fn count(&self, which: Which, instances: Vec<ProviderInstanceId>) -> Counted {
        Counted {
            counts: Arc::clone(&self.0),
            which,
            instances,
        }
    }

    /// Holds the instances until the guard drops.
    pub fn hold(&self, instances: &[ProviderInstanceId]) -> Counted {
        self.0.send_modify(|counts| {
            for instance in instances {
                *counts.held.entry(instance.clone()).or_default() += 1;
            }
        });
        self.count(held, instances.to_vec())
    }

    /// Waits until nobody holds the instance, then counts an opening of it
    /// until the guard drops.
    pub async fn enter(&self, instance: &ProviderInstanceId) -> Counted {
        let mut changes = self.0.subscribe();
        loop {
            // In one step, so that a hold either waits for this or sees it.
            let entered = self.0.send_if_modified(|counts| {
                let free = !counts.held.contains_key(instance);
                if free {
                    *counts.opening.entry(instance.clone()).or_default() += 1;
                }
                free
            });
            if entered {
                return self.count(opening, vec![instance.clone()]);
            }
            // The sender lives as long as `self`.
            let _ = changes
                .wait_for(|counts| !counts.held.contains_key(instance))
                .await;
        }
    }

    /// Whether a session of one of these instances is opening.
    pub fn opening(&self, instances: &[ProviderInstanceId]) -> bool {
        let counts = self.0.borrow();
        instances.iter().any(|id| counts.opening.contains_key(id))
    }
}

impl Drop for Counted {
    fn drop(&mut self) {
        self.counts.send_modify(|counts| {
            let map = (self.which)(counts);
            for instance in &self.instances {
                if let Some(count) = map.get_mut(instance) {
                    *count -= 1;
                    if *count == 0 {
                        map.remove(instance);
                    }
                }
            }
        });
    }
}

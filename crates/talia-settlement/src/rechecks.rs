//! Which branches without a pull request a scheduled sweep looks up, so their
//! git work does not grow with the number of idle threads
//! (`noPullRequestRechecks.ts`).

use std::collections::{HashMap, HashSet};

const MIN_MS: i64 = 30 * 60 * 1_000;
const MAX_MS: i64 = 24 * 60 * 60 * 1_000;
const IDLE_DIVISOR: i64 = 12;
const PER_SWEEP: usize = 4;

#[derive(Clone, Copy, Debug)]
struct Read {
    at: i64,
    found: bool,
}

#[derive(Debug, Default)]
pub struct Rechecks {
    reads: HashMap<String, Read>,
}

/// A branch to choose among, with its threads' latest activity.
#[derive(Clone, Debug)]
pub struct Branch<'a> {
    pub key: &'a str,
    pub activity_at: i64,
}

impl Rechecks {
    /// Every branch that last had a pull request, and the few longest unread
    /// that had none and are due. One idle a day is due every two hours.
    pub fn select(&mut self, now: i64, branches: &[Branch<'_>]) -> HashSet<String> {
        let mut selected = HashSet::new();
        let mut due: Vec<(&Branch<'_>, i64)> = Vec::new();
        for branch in branches {
            let read = self.reads.get(branch.key);
            if read.is_some_and(|read| read.found) {
                selected.insert(branch.key.to_owned());
                continue;
            }
            // Upstream divides as doubles; whole milliseconds round the same
            // way, as the read times are whole too.
            let delay = (now - branch.activity_at + IDLE_DIVISOR - 1)
                .div_euclid(IDLE_DIVISOR)
                .clamp(MIN_MS, MAX_MS);
            if read.is_some_and(|read| now - read.at < delay) {
                continue;
            }
            due.push((branch, read.map_or(i64::MIN, |read| read.at)));
        }
        due.sort_by(|(left, left_read), (right, right_read)| {
            left_read
                .cmp(right_read)
                .then(right.activity_at.cmp(&left.activity_at))
        });
        // Stamped before the lookup, so one that keeps failing cannot hold a
        // place in every sweep.
        for (branch, _) in due.into_iter().take(PER_SWEEP) {
            selected.insert(branch.key.to_owned());
            self.reads.insert(
                branch.key.to_owned(),
                Read {
                    at: now,
                    found: false,
                },
            );
        }
        selected
    }

    pub fn record(&mut self, key: &str, now: i64, found: bool) {
        self.reads.insert(key.to_owned(), Read { at: now, found });
    }

    /// Forgets the branches no thread has any more.
    pub fn retain(&mut self, keys: &HashSet<&str>) {
        self.reads.retain(|key, _| keys.contains(key.as_str()));
    }
}

//! Dragging from a row's "Close" over its neighbours closes all of them (`startCloseSweep`,
//! `usePullRequestCloseBatch`): the rows are marked while the pointer is down, and only its release
//! writes on the host.

use std::collections::{HashMap, HashSet};

use talia_native_client::commits::refusal_words;
use talia_native_client::pull_list::Entry;
use talia_native_client::pull_list_stack::Item;
use talia_native_client::time::Millis;
use talia_native_client::{Call, NOT_REACHED, Refusal, pull_review};

use super::super::Main;
use super::super::notices::Notice;
use super::super::pages::Page;
use super::{ACT_WITHIN, Press};

/// The rows one release closes, and how far that got.
#[derive(Debug)]
struct Batch {
    total: usize,
    left: usize,
    closed: usize,
    /// Sent, and no answer came: nobody knows whether those were closed.
    unknown: usize,
    failures: Vec<String>,
}

#[derive(Default)]
pub(super) struct Sweeps {
    /// The rows marked under the pointer, by [`Entry::key`].
    marked: Vec<String>,
    /// The rows of the origin's group as the drag found them; where they are others, or in another
    /// order, the drag is off.
    order: Vec<String>,
    off: bool,
    batches: HashMap<u64, Batch>,
}

/// The one line a release says of all of them.
fn summary(batch: &Batch) -> Notice {
    let noun = |count: usize| {
        if count == 1 {
            "pull request"
        } else {
            "pull requests"
        }
    };
    let (closed, total) = (batch.closed, batch.total);
    if batch.failures.is_empty() {
        return Notice::success(format!("Closed {closed} {}", noun(closed)));
    }
    let said: Vec<&str> = batch.failures.iter().take(3).map(String::as_str).collect();
    let mut title = format!("Closed {closed} of {total} {}", noun(total));
    if batch.unknown > 0 {
        let unknown = batch.unknown;
        title = format!("{title}; {unknown} more may have been closed");
    }
    Notice::error(title).text(said.join("\n"))
}

/// What one row's refusal says.
fn failure(entry: &Entry, refusal: &Refusal) -> String {
    let number = entry.number;
    let words = refusal_words(refusal);
    if pull_review::unsure(refusal) {
        return format!("#{number}: No answer came; it may have been done.");
    }
    if refusal.tag == NOT_REACHED {
        return format!("#{number}: {words} Nothing was sent.");
    }
    let hint = pull_review::hint_words("close", &entry.provider);
    format!(
        "#{number}: {}",
        pull_review::readable_failure(&words, &hint)
    )
}

impl Main {
    /// Whether a drag from a "Close" has this row.
    #[must_use]
    pub fn pull_swept(&self, key: &str) -> bool {
        self.pull_review.sweeps.marked.iter().any(|one| one == key)
    }

    /// Whether a release would close this row: not one that has something under way, nor a layer
    /// of a stack that is being worked on or whose end is unknown, as with a press on it.
    fn sweeps(&self, entry: &Entry) -> bool {
        entry.state == "open"
            && self.pull_review.offered(entry).contains(&"close")
            && self.pull_review.running(&entry.key()).is_none()
            && !self.pull_stack_holds_one(&entry.host, &entry.repository, entry.number)
    }

    /// The keys of the rows that stand one under the other around `origin`: to the ends of its
    /// group, or to a stack that is drawn as one. A layer of such a stack stands alone.
    fn group_of(&self, origin: &str) -> Vec<String> {
        let groups = self.pulls.groups();
        let mut held =
            { groups.iter() }.filter(|group| group.entries.iter().any(|one| one.key() == origin));
        let Some(group) = held.next() else {
            return Vec::new();
        };
        let items = group.items();
        let mut runs = items.split(|item| matches!(item, Item::Stack { .. }));
        let keys = |run: &[Item<'_>]| -> Vec<String> {
            let rows = run.iter().filter_map(|item| match item {
                Item::Row(one) => Some(one.key()),
                Item::Stack { .. } => None,
            });
            rows.collect()
        };
        { runs.by_ref().map(keys) }
            .find(|run| run.iter().any(|one| one == origin))
            .unwrap_or_else(|| vec![origin.to_owned()])
    }

    /// The pointer of a drag that began on the "Close" of `origin` is `below` rows under it (above
    /// it where negative): every row from there to the origin that can be closed is marked, within
    /// the origin's group. `None`: the pointer left the list, and nothing is marked.
    pub fn sweep_pulls(&mut self, origin: &str, below: Option<i64>) {
        let order = self.group_of(origin);
        let sweeps = &mut self.pull_review.sweeps;
        if sweeps.order.is_empty() {
            sweeps.order.clone_from(&order);
        }
        sweeps.off |= sweeps.order != order;
        let off = sweeps.off;
        let at = order.iter().position(|one| one == origin);
        let marked = (below.zip(at)).filter(|_| !off).map(|(below, at)| {
            let last = order.len() as i64 - 1;
            let to = (at as i64 + below).clamp(0, last) as usize;
            let passed: &[String] = &order[at.min(to)..=at.max(to)];
            let groups = self.pulls.groups();
            let entries = groups.iter().flat_map(|group| &group.entries);
            let rows = entries.filter(|one| passed.contains(&one.key()) && self.sweeps(one));
            rows.map(Entry::key).collect()
        });
        self.pull_review.sweeps.marked = marked.unwrap_or_default();
    }

    /// The pointer was let go (`release`), or the drag was called off.
    pub fn end_pull_sweep(&mut self, origin: &str, release: bool, now: Millis) {
        let order = self.group_of(origin);
        let held = std::mem::take(&mut self.pull_review.sweeps);
        self.pull_review.sweeps.batches = held.batches;
        if !release || held.off || held.order != order || !self.pull_may_write() {
            return;
        }
        let groups = self.pulls.groups();
        let entries = groups.iter().flat_map(|group| &group.entries);
        // Never twice the same: that would be two closes, and a count that never ends.
        let mut taken = HashSet::new();
        let batch: Vec<Entry> = entries
            .filter(|one| held.marked.contains(&one.key()) && self.sweeps(one))
            .filter(|one| taken.insert(one.key()))
            .cloned()
            .collect();
        self.close_pulls(batch, now);
    }

    /// A drag whose release will not come: the page was left.
    pub(crate) fn drop_pull_sweep(&mut self) {
        let sweeps = &mut self.pull_review.sweeps;
        sweeps.marked.clear();
        sweeps.order.clear();
        sweeps.off = false;
    }

    /// Closes each of these, and says once how that went.
    fn close_pulls(&mut self, entries: Vec<Entry>, now: Millis) {
        if entries.is_empty() {
            return;
        }
        self.notice = None;
        self.note_time(now);
        self.pull_review.tries += 1;
        let batch = self.pull_review.tries;
        self.pull_review.sweeps.batches.insert(
            batch,
            Batch {
                total: entries.len(),
                left: entries.len(),
                closed: 0,
                unknown: 0,
                failures: Vec::new(),
            },
        );
        for entry in entries {
            let key = entry.key();
            self.pull_review
                .running
                .insert(key.clone(), (batch, "close"));
            let press = Press {
                entry,
                action: "close",
                number: batch,
                at: now,
                claimed: false,
            };
            let mut payload = press.payload();
            payload["action"] = press.action.into();
            let call = Call::change(talia_native_client::commits::pulls::RUN_ACTION, payload)
                .within(ACT_WITHIN)
                .since(press.at);
            self.call(call, move |main, answer| {
                if !main.quick_current(&press) {
                    return;
                }
                main.pull_review.running.remove(&press.entry.key());
                let Some(held) = main.pull_review.sweeps.batches.get_mut(&batch) else {
                    return;
                };
                held.left -= 1;
                let changed = match answer {
                    Ok(_) => {
                        held.closed += 1;
                        true
                    }
                    Err(refusal) => {
                        let unsure = pull_review::unsure(&refusal);
                        held.unknown += usize::from(unsure);
                        held.failures.push(failure(&press.entry, &refusal));
                        unsure
                    }
                };
                let done = held.left == 0;
                if changed {
                    main.forget_pull_page(&press.entry);
                }
                if done && let Some(held) = main.pull_review.sweeps.batches.remove(&batch) {
                    main.notify(summary(&held));
                    if main.shows_page(Page::Pulls) {
                        main.refresh_pulls();
                    }
                }
            });
        }
    }
}

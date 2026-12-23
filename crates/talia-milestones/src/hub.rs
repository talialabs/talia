//! `MilestoneHub.ts`: the last thousand milestones, in memory only, and the
//! cursors that read on after one.

use std::collections::{HashSet, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use futures_util::stream::{self, BoxStream, StreamExt as _};
use talia_app::Need;
use talia_kernel::Env;
use talia_prims::DateTimeUtc;
use tokio::sync::broadcast;
use tokio::sync::broadcast::error::RecvError;

use crate::event::Milestone;
use crate::filter::Filter;

/// Enough for a client that was away for a while to catch up.
pub const KEPT: usize = 1_000;
/// Ids outlive the events they name, so a late repeat of an evicted one is
/// still one.
const IDS_KEPT: usize = 4 * KEPT;
/// A follower this far behind loses its oldest milestones, not the server's
/// memory.
pub const SUBSCRIBER_BACKLOG: usize = 256;

#[derive(Debug)]
struct Kept {
    event: Arc<Milestone>,
    seq: u64,
}

#[derive(Default)]
struct State {
    kept: VecDeque<Kept>,
    seen: HashSet<String>,
    /// The ids of `seen`, oldest first.
    order: VecDeque<String>,
    seq: u64,
    /// Sequence numbers restart with the server; the epoch tells an old cursor
    /// from a new one.
    epoch: Option<String>,
}

/// A milestone and the cursor that reads on after it.
#[derive(Clone, Debug, PartialEq)]
pub struct Positioned {
    pub event: Arc<Milestone>,
    pub cursor: String,
}

/// What a follower reads: a milestone, a position passed without one, or a gap.
#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    Milestone(Positioned),
    Position(String),
    Gap(String),
}

/// Where a read starts. `cursor: None` starts from now. A cursor from before a
/// restart, or one no longer kept, starts at the oldest kept milestone;
/// `max_age_ms` skips those older than that.
#[derive(Clone, Debug, Default)]
pub struct From {
    pub cursor: Option<String>,
    pub max_age_ms: Option<u64>,
    pub filter: Filter,
}

#[derive(Debug, PartialEq)]
pub struct Page {
    pub events: Vec<Positioned>,
    /// Reads on from here.
    pub cursor: String,
    /// Some were skipped.
    pub truncated: bool,
    pub has_more: bool,
}

pub struct Followed {
    pub cursor: String,
    pub truncated: bool,
    pub items: BoxStream<'static, Item>,
}

pub struct Hub {
    env: Need<Env>,
    state: Mutex<State>,
    live: broadcast::Sender<(Arc<Milestone>, u64)>,
}

/// `Number.prototype.toString(36)` of a time.
fn base36(mut value: i64) -> String {
    let negative = value < 0;
    let mut digits = Vec::new();
    loop {
        let digit = (value % 36).unsigned_abs();
        digits.push(char::from_digit(digit as u32, 36).unwrap_or('0'));
        value /= 36;
        if value == 0 {
            break;
        }
    }
    if negative {
        digits.push('-');
    }
    digits.iter().rev().collect()
}

impl State {
    fn epoch(&mut self, env: &Need<Env>) -> String {
        let epoch = self
            .epoch
            .get_or_insert_with(|| base36(DateTimeUtc::now(env.get().clock.as_ref()).millis()));
        epoch.clone()
    }

    fn cursor_at(&mut self, env: &Need<Env>, seq: u64) -> String {
        format!("{}.{seq}", self.epoch(env))
    }

    /// The sequence number of a cursor of this server.
    fn seq_of(&mut self, env: &Need<Env>, cursor: &str) -> Option<u64> {
        let mut parts = cursor.split('.');
        let (epoch, at) = (parts.next()?, parts.next()?.trim());
        // `Number("")` is 0.
        let at: f64 = match at {
            "" => 0.0,
            at => at.parse().ok()?,
        };
        let whole = at.fract() == 0.0 && at >= 0.0 && at <= self.seq as f64;
        (epoch == self.epoch(env) && whole).then_some(at as u64)
    }

    fn read(&mut self, env: &Need<Env>, from: &From, limit: usize) -> Page {
        let (mut entries, mut truncated) = match &from.cursor {
            None => (Vec::new(), false),
            Some(cursor) => {
                let after = self.seq_of(env, cursor);
                let oldest = self.kept.front().map_or(self.seq + 1, |kept| kept.seq);
                let truncated = after.is_none_or(|after| after + 1 < oldest);
                let entries: Vec<(Arc<Milestone>, u64)> = self
                    .kept
                    .iter()
                    .filter(|kept| after.is_none_or(|after| kept.seq > after))
                    .filter(|kept| from.filter.matches(&kept.event))
                    .map(|kept| (Arc::clone(&kept.event), kept.seq))
                    .collect();
                (entries, truncated)
            }
        };
        if let Some(age) = from.max_age_ms {
            // Kept in the order of publication, which `occurredAt` need not
            // follow, so each one is looked at.
            let now = DateTimeUtc::now(env.get().clock.as_ref()).millis();
            let floor = now.saturating_sub(i64::try_from(age).unwrap_or(i64::MAX));
            let before = entries.len();
            entries.retain(|(event, _)| {
                DateTimeUtc::parse(&event.occurred_at).is_some_and(|at| at.millis() >= floor)
            });
            truncated |= entries.len() < before;
        }
        let limit = limit.max(1);
        let has_more = limit < entries.len();
        entries.truncate(limit);
        let last = match entries.last() {
            Some((_, seq)) if has_more => *seq,
            _ => self.seq,
        };
        let cursor = self.cursor_at(env, last);
        let events = entries
            .into_iter()
            .map(|(event, seq)| Positioned {
                event,
                cursor: self.cursor_at(env, seq),
            })
            .collect();
        Page {
            events,
            cursor,
            truncated,
            has_more,
        }
    }
}

/// What a live milestone is to a follower that has read up to `last`.
fn told(
    filter: &Filter,
    epoch: &str,
    last: &mut u64,
    event: Arc<Milestone>,
    seq: u64,
) -> Vec<Item> {
    if seq <= *last {
        return Vec::new();
    }
    // It fell behind the backlog and lost what was in between.
    let gap = seq > *last + 1;
    *last = seq;
    let cursor = format!("{epoch}.{seq}");
    let item = match filter.matches(&event) {
        true => Item::Milestone(Positioned { event, cursor }),
        false => Item::Position(cursor),
    };
    match gap {
        true => vec![Item::Gap(format!("{epoch}.{}", seq - 1)), item],
        false => vec![item],
    }
}

impl Hub {
    pub fn new(env: Need<Env>) -> Self {
        Self {
            env,
            state: Mutex::default(),
            live: broadcast::Sender::new(SUBSCRIBER_BACKLOG),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Publishing an id seen before does nothing, so a feeder may repeat itself.
    pub fn publish(&self, event: Milestone) {
        let mut state = self.state();
        if !state.seen.insert(event.id.clone()) {
            return;
        }
        state.order.push_back(event.id.clone());
        if state.order.len() > IDS_KEPT
            && let Some(oldest) = state.order.pop_front()
        {
            state.seen.remove(&oldest);
        }
        state.seq += 1;
        let (event, seq) = (Arc::new(event), state.seq);
        state.kept.push_back(Kept {
            event: Arc::clone(&event),
            seq,
        });
        if state.kept.len() > KEPT {
            state.kept.pop_front();
        }
        // Sent under the lock, so followers see them in the order of `seq`.
        // Nobody listening is no error.
        let _ = self.live.send((event, seq));
    }

    /// The matching milestones after a cursor, at most `limit`.
    pub fn read(&self, from: &From, limit: usize) -> Page {
        self.state().read(&self.env, from, limit)
    }

    /// The milestones `read` would return, then live ones, each once.
    pub fn follow(&self, from: From) -> Followed {
        let mut state = self.state();
        // Subscribed and read under one lock: nothing is lost in between.
        let live = self.live.subscribe();
        let caught = state.read(&self.env, &from, KEPT);
        let epoch = state.epoch(&self.env);
        let last = state.seq_of(&self.env, &caught.cursor).unwrap_or(state.seq);
        // The position before the first replayed milestone, which each one
        // then advances.
        let cursor = match caught.events.first() {
            None => caught.cursor.clone(),
            Some(first) => {
                let first = state.seq_of(&self.env, &first.cursor).unwrap_or(1);
                state.cursor_at(&self.env, first.saturating_sub(1))
            }
        };
        drop(state);
        // Replay checked past its last match; told after it, so no client
        // skips a replayed one.
        let passed = caught
            .events
            .last()
            .is_some_and(|event| event.cursor != caught.cursor)
            .then(|| Item::Position(caught.cursor.clone()));
        let replayed: Vec<Item> = caught
            .events
            .into_iter()
            .map(Item::Milestone)
            .chain(passed)
            .collect();
        let filter = from.filter;
        let followed = stream::unfold(
            (live, last, filter, epoch),
            |(mut live, mut last, filter, epoch)| async move {
                loop {
                    match live.recv().await {
                        Ok((event, seq)) => {
                            let items = told(&filter, &epoch, &mut last, event, seq);
                            if !items.is_empty() {
                                return Some((stream::iter(items), (live, last, filter, epoch)));
                            }
                        }
                        // The next one received shows the gap.
                        Err(RecvError::Lagged(_)) => {}
                        Err(RecvError::Closed) => return None,
                    }
                }
            },
        );
        Followed {
            cursor,
            truncated: caught.truncated,
            items: stream::iter(replayed).chain(followed.flatten()).boxed(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::base36;

    #[test]
    fn times_in_base_36() {
        assert_eq!(base36(0), "0");
        assert_eq!(base36(35), "z");
        assert_eq!(base36(36), "10");
        assert_eq!(base36(1_700_000_000_000), "loyw3v28");
    }
}

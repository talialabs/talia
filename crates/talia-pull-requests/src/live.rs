//! What the server says by itself about pull requests: that reads are to be
//! made again (`pullRequests.subscribeRefreshes`), and that the threads linked
//! to pull requests or issues changed
//! (`pullRequests.subscribeLinkedThreadRefreshes`, `linkedThreads.ts`).

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use indexmap::IndexMap;
use serde_json::{Map, Value, json};
use talia_app::{RpcError, RpcRequest, RpcSink};
use talia_prims::{Clock, DateTimeUtc};
use tokio::sync::{broadcast, watch};

use crate::list::lock;

/// A running linked thread can reorder its answers on every event, so reorders
/// refresh readers at most once in this long.
const REORDER_WINDOW: Duration = Duration::from_secs(10);
/// How many events a slow reader may fall behind.
const EVENTS: usize = 64;
/// `REPORTED_STATE_DEDUPE_MS`: every open client reports what it sees.
const REPORTED_STATE_DEDUPE_MS: i64 = 5 * 60_000;
const REPORTED_CAPACITY: usize = 2_048;
/// Ended runs remembered, so that a run's later updates are not news.
const RUNS: usize = 512;

/// What a linked thread looks like to `pullRequests.linkedThreads`, to tell
/// when its answers changed (`makeLinkedThreadsChangeDetector`).
#[derive(Default)]
struct LinkedViews {
    views: HashMap<String, Option<String>>,
    /// The last activity of each thread with visible links.
    active_at: HashMap<String, i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Change {
    Changed,
    /// Activity on a linked thread, or on one whose links are unknown since a
    /// restart, which can reorder answers.
    Reordered,
}

impl LinkedViews {
    fn active(&mut self, thread: &str, at: i64) -> bool {
        match self.active_at.get_mut(thread) {
            Some(previous) if at > *previous => {
                *previous = at;
                true
            }
            _ => false,
        }
    }

    /// `payload` is the stored payload of a `thread.` event.
    fn detect(
        &mut self,
        kind: &str,
        thread: &str,
        at: i64,
        payload: Option<&Value>,
    ) -> Option<Change> {
        // The projection stamps every other event as the thread's activity. A
        // thread not seen since startup may be linked already, since history
        // is not replayed.
        if !kind.starts_with("thread.") {
            let news = !self.views.contains_key(thread) || self.active(thread, at);
            return news.then_some(Change::Reordered);
        }
        let payload = payload.filter(|payload| payload.get("lineage").is_some())?;
        let view = linked_view(payload);
        let known = self.views.contains_key(thread) || kind == "thread.created";
        let previous = self.views.get(thread).cloned().flatten();
        if kind == "thread.deleted" {
            self.views.remove(thread);
        } else {
            self.views.insert(thread.to_owned(), view.clone());
        }
        let updated = payload["updatedAt"]
            .as_str()
            .and_then(DateTimeUtc::parse)
            .map(DateTimeUtc::millis);
        if view.is_none() {
            self.active_at.remove(thread);
        }
        if !known || view != previous {
            if view.is_some()
                && let Some(updated) = updated
            {
                self.active_at.insert(thread.to_owned(), updated);
            }
            return Some(Change::Changed);
        }
        updated
            .is_some_and(|updated| self.active(thread, updated))
            .then_some(Change::Reordered)
    }
}

fn linked_view(thread: &Value) -> Option<String> {
    if !thread["deletedAt"].is_null() || thread["lineage"]["sideChat"] == true {
        return None;
    }
    let folded =
        |value: &Value| talia_prims::js::trim(value.as_str().unwrap_or_default()).to_lowercase();
    let pull_requests = thread["pullRequests"].as_array().into_iter().flatten();
    let mut keys: Vec<String> = pull_requests
        .filter(|link| link["source"] != "stack-dismissed")
        .map(|link| {
            let (host, repository) = (folded(&link["host"]), folded(&link["repository"]));
            format!("{host}/{repository}#{}", link["number"])
        })
        .collect();
    keys.extend(
        thread["issues"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|issue| {
                format!(
                    "{}\0{}\0{}\0{}",
                    issue["tracker"].as_str().unwrap_or_default(),
                    folded(&issue["host"]),
                    folded(&issue["scope"]),
                    folded(&issue["key"]),
                )
            }),
    );
    if keys.is_empty() {
        return None;
    }
    keys.sort();
    let settled = !thread["settledAt"].is_null() || thread["settledOverride"] == "settled";
    let archived = !thread["archivedAt"].is_null();
    Some(
        json!([
            keys,
            thread["title"],
            thread["projectId"],
            archived,
            settled
        ])
        .to_string(),
    )
}

/// What a reader last reported of a pull request: its state, whether it is a
/// draft, and when.
type Report = (String, Option<bool>, i64);

/// Reorders are told at once and then at most once a window.
#[derive(Default)]
struct Window {
    open: bool,
    waiting: bool,
}

/// What readers of pull requests are told.
pub(crate) struct Live {
    clock: Arc<dyn Clock>,
    /// One server's events: a reader that sees another id has missed some.
    stream_id: String,
    latest: Mutex<(u64, Option<Value>)>,
    events: broadcast::Sender<Value>,
    views: Mutex<LinkedViews>,
    linked: watch::Sender<u64>,
    window: Mutex<Window>,
    reported: Mutex<IndexMap<String, Report>>,
    ended: Mutex<VecDeque<String>>,
}

impl Live {
    pub(crate) fn new(clock: Arc<dyn Clock>, stream_id: String) -> Self {
        Self {
            clock,
            stream_id,
            latest: Mutex::default(),
            events: broadcast::channel(EVENTS).0,
            views: Mutex::default(),
            linked: watch::channel(0).0,
            window: Mutex::default(),
            reported: Mutex::default(),
            ended: Mutex::default(),
        }
    }

    /// Tells readers to read again what `scope` covers, or everything.
    pub(crate) fn refresh(&self, scope: Option<Value>, reason: &str) {
        let mut latest = lock(&self.latest);
        latest.0 += 1;
        let mut event = Map::new();
        event.insert("revision".to_owned(), json!(latest.0));
        event.insert("streamId".to_owned(), json!(self.stream_id));
        if let Some(scope) = scope {
            event.insert("scope".to_owned(), scope);
        }
        event.insert("reason".to_owned(), json!(reason));
        let event = Value::Object(event);
        latest.1 = Some(event.clone());
        // Nobody may be listening.
        let _ = self.events.send(event);
    }

    /// `pullRequests.subscribeRefreshes`: the last event, then each one. A
    /// scoped reader takes events; an older one takes the bare number.
    pub(crate) async fn stream_refreshes(
        &self,
        request: RpcRequest,
        sink: &mut dyn RpcSink,
    ) -> Result<(), RpcError> {
        let scoped = request.payload["scoped"] == true;
        let shaped = |event: Value| match scoped {
            true => event,
            false => event["revision"].clone(),
        };
        let (first, mut events) = {
            let latest = lock(&self.latest);
            (latest.1.clone(), self.events.subscribe())
        };
        let mut last = 0;
        if let Some(first) = first {
            last = first["revision"].as_u64().unwrap_or_default();
            sink.send(vec![shaped(first)]).await?;
        }
        loop {
            let event = tokio::select! {
                () = request.cancelled.cancelled() => return Ok(()),
                event = events.recv() => event,
            };
            let event = match event {
                Ok(event) => event,
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => return Ok(()),
            };
            let revision = event["revision"].as_u64().unwrap_or_default();
            if revision <= last {
                continue;
            }
            // A reader that missed one cannot know what it covered.
            let missed = revision > last + 1;
            last = revision;
            let event = match missed {
                true => json!({ "revision": revision, "streamId": self.stream_id }),
                false => event,
            };
            sink.send(vec![shaped(event)]).await?;
        }
    }

    /// Follows one committed event for the threads linked to pull requests.
    pub(crate) fn follow(
        self: &Arc<Self>,
        kind: &str,
        thread: &str,
        at: i64,
        payload: Option<&Value>,
    ) {
        let change = lock(&self.views).detect(kind, thread, at, payload);
        match change {
            Some(Change::Changed) => self.links_changed(),
            Some(Change::Reordered) => self.reordered(),
            None => {}
        }
    }

    fn links_changed(&self) {
        self.linked.send_modify(|revision| *revision += 1);
    }

    fn reordered(self: &Arc<Self>) {
        let mut window = lock(&self.window);
        if window.open {
            window.waiting = true;
            return;
        }
        window.open = true;
        drop(window);
        self.links_changed();
        let live = Arc::clone(self);
        tokio::spawn(async move {
            loop {
                live.clock.sleep(REORDER_WINDOW).await;
                let mut window = lock(&live.window);
                if !std::mem::take(&mut window.waiting) {
                    window.open = false;
                    return;
                }
                drop(window);
                live.links_changed();
            }
        });
    }

    /// `pullRequests.subscribeLinkedThreadRefreshes`: a number for each change.
    pub(crate) async fn stream_linked(
        &self,
        request: RpcRequest,
        sink: &mut dyn RpcSink,
    ) -> Result<(), RpcError> {
        let mut linked = self.linked.subscribe();
        loop {
            let revision = *linked.borrow_and_update();
            if revision > 0 {
                sink.send(vec![json!(revision)]).await?;
            }
            tokio::select! {
                () = request.cancelled.cancelled() => return Ok(()),
                changed = linked.changed() => {
                    if changed.is_err() {
                        return Ok(());
                    }
                }
            }
        }
    }

    /// Whether this is the first time the run is seen to have ended.
    pub(crate) fn ends(&self, run: &str) -> bool {
        let mut ended = lock(&self.ended);
        if ended.iter().any(|held| held == run) {
            return false;
        }
        if ended.len() >= RUNS {
            ended.pop_front();
        }
        ended.push_back(run.to_owned());
        true
    }

    /// Whether a state a reader saw of a pull request is news
    /// (`reportState`).
    pub(crate) fn reported(&self, key: String, state: &str, draft: Option<bool>) -> bool {
        let now = self.clock.now_millis();
        let mut reported = lock(&self.reported);
        if let Some((held, held_draft, at)) = reported.get(&key)
            && held == state
            && *held_draft == draft
            && now - at < REPORTED_STATE_DEDUPE_MS
        {
            return false;
        }
        reported.shift_remove(&key);
        if reported.len() >= REPORTED_CAPACITY {
            reported.shift_remove_index(0);
        }
        reported.insert(key, (state.to_owned(), draft, now));
        true
    }
}

#[cfg(test)]
mod tests {
    use talia_prims::ManualClock;

    use super::*;

    /// The events and upstream's answers to them (`record.sh changes`).
    const RECORDED: &str = include_str!("../tests/upstream/expected/changes.json");

    #[test]
    fn linked_threads_change_as_upstream_tells_it() -> Result<(), serde_json::Error> {
        let recorded: Value = serde_json::from_str(RECORDED)?;
        let mut views = LinkedViews::default();
        for (at, step) in recorded.as_array().into_iter().flatten().enumerate() {
            let event = &step["event"];
            let occurred = event["occurredAt"].as_str().and_then(DateTimeUtc::parse);
            let change = views.detect(
                event["type"].as_str().unwrap_or_default(),
                event["threadId"].as_str().unwrap_or_default(),
                occurred.map_or(0, DateTimeUtc::millis),
                event.get("payload"),
            );
            let change = match change {
                Some(Change::Changed) => json!("changed"),
                Some(Change::Reordered) => json!("reordered"),
                None => Value::Null,
            };
            assert_eq!(change, step["change"], "event {at}: {event}");
        }
        Ok(())
    }

    #[tokio::test]
    async fn reorders_are_told_at_most_once_in_ten_seconds() {
        let clock = ManualClock::at(0);
        let live = Arc::new(Live::new(Arc::new(clock.clone()), "stream".to_owned()));
        let told = live.linked.subscribe();
        let reorder = |live: &Arc<Live>| live.follow("run.updated", "unseen", 1, None);

        reorder(&live);
        reorder(&live);
        reorder(&live);
        assert_eq!(*told.borrow(), 1, "the first at once, the rest wait");
        clock.advance(REORDER_WINDOW).await;
        assert_eq!(*told.borrow(), 2, "the two that waited are one");
        clock.advance(REORDER_WINDOW).await;
        assert_eq!(*told.borrow(), 2);
        reorder(&live);
        assert_eq!(
            *told.borrow(),
            3,
            "a quiet window over, the next is at once"
        );
    }

    #[test]
    fn a_reported_state_is_news_once_in_five_minutes() {
        let clock = ManualClock::at(0);
        let live = Live::new(Arc::new(clock), "stream".to_owned());
        assert!(live.reported("a".to_owned(), "open", None));
        assert!(!live.reported("a".to_owned(), "open", None));
        assert!(live.reported("a".to_owned(), "open", Some(true)));
        assert!(live.reported("a".to_owned(), "merged", None));
    }
}

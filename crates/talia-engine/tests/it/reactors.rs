use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::StreamExt;
use talia_app::Phase;
use talia_kernel::testing::{FakeSink, id};
use talia_kernel::*;
use talia_model::*;
use tokio::sync::Semaphore;

use crate::support::*;

/// Logs `begin <thread> <value>` and `end …`, with a wait between the two.
struct Follows {
    log: Log,
    permits: Arc<Semaphore>,
    filter: EventFilter,
}

fn value(event: &StoredEvent) -> i64 {
    let EventBody::RunOutputSubmitted(submitted) = &event.event.body else {
        panic!("only outputs are written");
    };
    let json = serde_json::to_value(submitted).expect("writes");
    json["output"]["value"].as_i64().expect("a number")
}

const SKIP: i64 = 100;
const PANIC_IN_WANTS: i64 = 101;
const PANIC: i64 = 102;
const FAIL: i64 = 103;

#[async_trait]
impl Reactor for Follows {
    fn name(&self) -> &'static str {
        "test"
    }
    fn filter(&self) -> EventFilter {
        self.filter
    }
    fn wants(&self, event: &StoredEvent) -> bool {
        assert!(value(event) != PANIC_IN_WANTS, "wants broke");
        value(event) != SKIP
    }
    async fn handle(&self, event: &StoredEvent) -> Result<(), Cause> {
        let name = format!("{} {}", event.event.thread_id, value(event));
        self.log.add(format!("begin {name}"));
        self.permits.acquire().await.expect("open").forget();
        match value(event) {
            PANIC => panic!("handle broke"),
            FAIL => return Err(cause("handle failed")),
            _ => {}
        }
        self.log.add(format!("end {name}"));
        Ok(())
    }
}

fn event(thread: &str, value: i64) -> Event {
    let at = Timestamp::from_epoch_millis(0).expect("a time");
    EventDraft::new(id(thread), at, output(value)).with_id(id("event:1"))
}

async fn write(sink: &dyn EventSink, thread: &str, value: i64) {
    let write = Write {
        events: vec![event(thread, value)],
        ..Write::default()
    };
    sink.write(write).await.expect("written");
}

fn follows(permits: usize) -> (Log, Arc<Semaphore>, Arc<Follows>) {
    let (log, permits) = (Log::default(), Arc::new(Semaphore::new(permits)));
    let reactor = Follows {
        log: log.clone(),
        permits: permits.clone(),
        filter: EventFilter::Lifecycle,
    };
    (log, permits, Arc::new(reactor))
}

#[tokio::test]
async fn one_threads_events_follow_each_other_and_threads_run_beside() {
    let (log, permits, reactor) = follows(0);
    let sink = FakeSink::default();
    let server = Build::sink(sink.clone()).with(move |app| app.reactor(reactor.clone()));
    server.start().await;
    for (thread, value) in [("a", 1), ("a", 2), ("b", 1), ("a", SKIP), ("a", 3)] {
        write(&sink, thread, value).await;
    }
    settle().await;
    assert_eq!(log.all(), ["begin a 1", "begin b 1"]);
    permits.add_permits(10);
    settle().await;
    let of_a: Vec<_> = log
        .all()
        .into_iter()
        .filter(|l| l.contains(" a "))
        .collect();
    assert_eq!(
        of_a,
        [
            "begin a 1",
            "end a 1",
            "begin a 2",
            "end a 2",
            "begin a 3",
            "end a 3"
        ]
    );
    // A thread whose queue ran empty goes on.
    write(&sink, "a", 4).await;
    log.wait_for("end a 4").await;
}

#[tokio::test]
async fn an_error_or_a_panic_costs_one_event() {
    let (log, _, reactor) = follows(100);
    let sink = FakeSink::default();
    let server = Build::sink(sink.clone()).with(move |app| app.reactor(reactor.clone()));
    server.start().await;
    for value in [1, PANIC, 2, FAIL, 3, PANIC_IN_WANTS, 4] {
        write(&sink, "a", value).await;
    }
    log.wait_for("end a 4").await;
    let ended: Vec<_> = log
        .all()
        .into_iter()
        .filter(|l| l.starts_with("end"))
        .collect();
    assert_eq!(ended, ["end a 1", "end a 2", "end a 3", "end a 4"]);
}

#[tokio::test]
async fn recoverys_events_are_seen_and_older_ones_are_not() {
    let (log, _, reactor) = follows(100);
    let sink = FakeSink::default();
    write(&sink, "a", 1).await;
    let recovery = sink.clone();
    let server = Build::sink(sink.clone()).with(move |app| {
        app.reactor(reactor.clone());
        let sink = recovery.clone();
        app.on_start(Phase::Recover, move |_| {
            let sink = sink.clone();
            async move {
                write(&sink, "a", 2).await;
                Ok(())
            }
        });
    });
    server.start().await;
    settle().await;
    assert_eq!(log.all(), ["begin a 2", "end a 2"]);
}

/// Its subscriptions break when the test says so.
struct Breaking {
    inner: FakeSink,
    from: Arc<Mutex<Vec<(i64, EventFilter)>>>,
    panics: Arc<AtomicBool>,
}

#[async_trait]
impl EventSink for Breaking {
    async fn commit_command(&self, commit: CommandCommit) -> Result<Committed, SinkError> {
        self.inner.commit_command(commit).await
    }
    async fn commit_rejected(&self, r: RejectedCommand) -> Result<CommandReceipt, SinkError> {
        self.inner.commit_rejected(r).await
    }
    async fn write(&self, write: Write) -> Result<Written, SinkError> {
        self.inner.write(write).await
    }
    async fn receipt(&self, id: &CommandId) -> Result<Option<CommandReceipt>, SinkError> {
        self.inner.receipt(id).await
    }
    async fn latest_sequence(&self, thread_id: Option<&ThreadId>) -> Result<i64, SinkError> {
        self.inner.latest_sequence(thread_id).await
    }
    /// Gives two events and then breaks, each time in another way.
    fn subscribe(&self, wanted: Subscription) -> EventStream {
        let mut from = self.from.lock().expect("from");
        from.push((wanted.after_sequence, wanted.filter));
        let (round, panics) = (from.len(), self.panics.clone());
        let events = self.inner.subscribe(wanted);
        match round {
            1 => events.take(2).boxed(),
            2 => {
                let error = SinkError::Stream {
                    thread_id: None,
                    cause: None,
                };
                let broken = futures_util::stream::iter([Err(error)]);
                events.take(2).chain(broken).boxed()
            }
            3 => events
                .take(2)
                .chain(futures_util::stream::once(async move {
                    panics.store(true, Ordering::SeqCst);
                    panic!("the stream broke")
                }))
                .boxed(),
            _ => events,
        }
    }
}

#[tokio::test]
async fn a_broken_subscription_goes_on_where_it_was() {
    let (log, _, reactor) = follows(100);
    let (from, panics) = (Arc::default(), Arc::<AtomicBool>::default());
    let inner = FakeSink::default();
    let sink = Breaking {
        inner: inner.clone(),
        from: Arc::clone(&from),
        panics: panics.clone(),
    };
    let server = Build::sink(sink).with(move |app| app.reactor(reactor.clone()));
    server.start().await;
    for value in 1..=8 {
        write(&inner, "a", value).await;
    }
    settle().await;
    assert_eq!(log.count("begin a 3"), 0);
    server.clock.advance(Duration::from_secs(3)).await;
    let begun: Vec<_> = log
        .all()
        .into_iter()
        .filter(|l| l.starts_with("begin"))
        .collect();
    let expected: Vec<_> = (1..=8).map(|value| format!("begin a {value}")).collect();
    assert_eq!(begun, expected);
    assert!(panics.load(Ordering::SeqCst));
    let filter = EventFilter::Lifecycle;
    assert_eq!(
        *from.lock().expect("from"),
        [(0, filter), (2, filter), (4, filter), (6, filter)]
    );
}

#[tokio::test]
async fn reactors_end_with_the_server() {
    let (log, permits, reactor) = follows(0);
    let sink = FakeSink::default();
    let server = Build::sink(sink.clone()).with(move |app| app.reactor(reactor.clone()));
    server.start().await;
    write(&sink, "a", 1).await;
    log.wait_for("begin a 1").await;
    server.shut_down().await;
    permits.add_permits(10);
    write(&sink, "b", 1).await;
    settle().await;
    assert_eq!(log.all(), ["begin a 1"]);
    assert_eq!(server.clock.sleepers(), 0);
}

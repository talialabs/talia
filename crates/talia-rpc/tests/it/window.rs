//! How far a terminal's output runs ahead of its client: against upstream's
//! recorded answers, and over a line with a delay and a rate.

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use serde_json::{Value, json};
use talia_rpc::{Chunk, ConnectionContext, Frame, Options, Router};

use crate::replay::{expand, fixture, list, text};
use crate::support::Session;

const WINDOW: &str = include_str!("../fixtures/window.json");

fn ack() -> Value {
    json!({ "_tag": "Ack", "requestId": 0 })
}

fn attach(method: &str) -> Value {
    json!({ "_tag": "Request", "id": 0, "tag": method, "payload": null, "headers": [] })
}

/// `method` sends `chunks` round and round, as fast as it may.
fn endless(method: &str, chunks: Vec<Vec<Value>>) -> Router {
    let mut router = Router::new();
    router.push(method, move |_, _, mut sink| {
        let chunks = chunks.clone();
        async move {
            for chunk in chunks.iter().cycle() {
                sink.send(Chunk(chunk.clone())).await?;
            }
            Ok(())
        }
    });
    router
}

#[tokio::test]
async fn a_terminals_window_grows_and_shrinks_as_upstreams() {
    let fixtures = fixture(WINDOW);
    let cases = list(&fixtures, "cases");
    assert!(cases.len() > 30);
    for case in cases {
        let chunks = list(case, "chunks")
            .iter()
            .map(|chunk| expand(chunk).as_array().cloned().unwrap_or_default())
            .collect();
        let tag = text(case, "tag");
        let options = Options::from_query(&format!("ackWindow={}", case["ackWindow"]));
        let mut session = Session::new(endless(tag, chunks), ConnectionContext::new(), options);
        session.send(&attach(tag));
        let mut sent = session.settle().await.len();
        let mut acked = 0;
        let mut released = vec![sent];
        for step in list(case, "steps") {
            let delay = step[0].as_f64().expect("a delay") / 1000.0;
            session.after(Duration::from_secs_f64(delay)).await;
            let acks = match step[1].as_u64() {
                Some(acks) => usize::try_from(acks).expect("a small count"),
                None => sent - acked,
            };
            let mut count = 0;
            for _ in 0..acks {
                session.send(&ack());
                acked = sent.min(acked + 1);
                let now = session.settle().await.len();
                sent += now;
                count += now;
            }
            released.push(count);
        }
        assert_eq!(json!(released), case["released"], "{}", text(case, "name"));
    }
}

/// A line between a server that always has output and a client that takes all
/// at once.
struct Line {
    round_trip: Duration,
    bytes_per_second: f64,
}

#[derive(Debug)]
struct Seen {
    /// Of the last second, in megabytes a second.
    rate: f64,
    /// The most bytes without an `Ack`.
    under_way: usize,
    /// From a press of Ctrl+C until the server has it, and until its answer is
    /// back, behind the output that was under way.
    heard: Duration,
    answered: Duration,
}

impl Line {
    async fn run(&self) -> Seen {
        const TICK: Duration = Duration::from_micros(250);
        const END: Duration = Duration::from_secs(4);
        const PRESS: Duration = Duration::from_secs(3);
        // What the terminal's queue gives when much waits.
        let output = json!({ "type": "output", "threadId": "t", "terminalId": "d",
            "data": "x".repeat(65_000) });
        let writes = Arc::new(AtomicUsize::new(0));
        let mut router = endless("terminal.attach", vec![vec![output]]);
        let heard_writes = Arc::clone(&writes);
        router.unary("terminal.interrupt", move |_, _| {
            heard_writes.fetch_add(1, Ordering::SeqCst);
            async { Ok(Value::Null) }
        });
        let options = Options::from_query("ackWindow=4");
        let mut session = Session::new(router, ConnectionContext::new(), options);

        let one_way = self.round_trip / 2;
        let (mut now, mut free) = (Duration::ZERO, Duration::ZERO);
        // What is on the line: when it is there, its size, whether it is output.
        let mut down: VecDeque<(Duration, usize, bool)> = VecDeque::new();
        let mut up: VecDeque<(Duration, Value)> =
            VecDeque::from([(one_way, attach("terminal.attach"))]);
        let mut seen = Seen {
            rate: 0.0,
            under_way: 0,
            heard: END,
            answered: END,
        };
        let (mut pressed, mut last_second, mut unacked) = (false, 0, VecDeque::new());
        while now < END {
            while down.front().is_some_and(|(at, ..)| *at <= now) {
                let Some((_, size, is_output)) = down.pop_front() else {
                    break;
                };
                if !is_output {
                    seen.answered = now - PRESS;
                    continue;
                }
                up.push_back((now + one_way, ack()));
                if now >= END - Duration::from_secs(1) {
                    last_second += size;
                }
            }
            if !pressed && now >= PRESS {
                pressed = true;
                let press = json!({ "_tag": "Request", "id": 1, "tag": "terminal.interrupt",
                    "payload": null, "headers": [] });
                up.push_back((now + one_way, press));
            }
            while up.front().is_some_and(|(at, _)| *at <= now) {
                let Some((_, message)) = up.pop_front() else {
                    break;
                };
                if message["_tag"] == "Ack" {
                    unacked.pop_front();
                }
                session.send(&message);
                if writes.swap(0, Ordering::SeqCst) > 0 {
                    seen.heard = now - PRESS;
                }
            }
            for frame in session.after(TICK).await {
                let Frame::Text(text) = frame else { continue };
                let size = text.len();
                let took = Duration::from_secs_f64(size as f64 / self.bytes_per_second);
                free = free.max(now) + took;
                let is_output = text.contains("Chunk");
                down.push_back((free + one_way, size, is_output));
                if is_output {
                    unacked.push_back(size);
                    seen.under_way = seen.under_way.max(unacked.iter().sum());
                }
            }
            now += TICK;
        }
        seen.rate = f64::from(u32::try_from(last_second).expect("a second's bytes")) / 1e6;
        seen
    }
}

/// 100 Mbit/s, and one of 8.
const FAST: f64 = 12.5e6;
const SLOW: f64 = 1e6;

#[tokio::test]
async fn a_distant_terminal_uses_its_line_and_ctrl_c_does_not_wait_behind_it() {
    for (delay, bytes_per_second, least) in [
        (0, FAST, 11.0),
        (50, FAST, 11.0),
        (150, FAST, 6.5),
        (0, SLOW, 0.9),
        (50, SLOW, 0.9),
        (150, SLOW, 0.9),
    ] {
        let round_trip = Duration::from_millis(delay);
        let seen = Line {
            round_trip,
            bytes_per_second,
        }
        .run()
        .await;
        println!("{delay} ms, {} MB/s: {seen:?}", bytes_per_second / 1e6);
        let at = format!("{delay} ms, {bytes_per_second} bytes/s: {seen:?}");
        assert!(seen.rate >= least, "{at}");
        assert!(seen.under_way <= 1024 * 1024 + 66_000, "{at}");
        // The server hears it as soon as the line can bring it.
        assert!(
            seen.heard <= round_trip / 2 + Duration::from_millis(1),
            "{at}"
        );
        assert!(
            seen.answered <= round_trip + Duration::from_millis(210),
            "{at}"
        );
    }
}

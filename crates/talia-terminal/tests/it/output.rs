use std::sync::Arc;
use std::time::Duration;

use talia_contracts::lit;
use talia_contracts_rpc::{TerminalAttachStreamEvent as Event, TerminalAttachStreamEventOutput};
use talia_prims::ManualClock;
use talia_terminal::output::{OutputQueue, Pulled};

fn output(data: &str, sequence: u64) -> Event {
    Event::Output(TerminalAttachStreamEventOutput {
        thread_id: "t".into(),
        terminal_id: "term-1".into(),
        sequence: Some(Some(sequence)),
        r#type: lit::Output,
        data: data.into(),
    })
}

#[tokio::test]
async fn a_reader_that_falls_behind_loses_its_queue_and_hears_of_it() {
    let queue = OutputQueue::new(Arc::new(ManualClock::default()), 1024);
    assert!(
        queue.push(output(&"a".repeat(2000), 1)),
        "one event always fits"
    );
    assert!(queue.push(output("b", 2)));
    assert!(!queue.push(output(&"c".repeat(2000), 3)));
    assert!(!queue.push(output("d", 4)));
    assert_eq!(queue.pull().await, Pulled::Overflowed);
    assert!(queue.push(output("e", 5)));
    assert_eq!(queue.pull().await, Pulled::Batch(vec![output("e", 5)]));
}

#[tokio::test]
async fn output_close_together_becomes_one_event() {
    let clock = ManualClock::default();
    let queue = Arc::new(OutputQueue::new(Arc::new(clock.clone()), 1 << 20));
    queue.push(output("a", 1));
    assert_eq!(queue.pull().await, Pulled::Batch(vec![output("a", 1)]));
    queue.push(output("b", 2));
    let reader = Arc::clone(&queue);
    let pulled = tokio::spawn(async move { reader.pull().await });
    clock.advance(Duration::from_millis(9)).await;
    queue.push(output("c", 3));
    assert!(!pulled.is_finished());
    clock.advance(Duration::from_millis(1)).await;
    assert_eq!(
        pulled.await.ok(),
        Some(Pulled::Batch(vec![output("bc", 3)]))
    );
}

use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt as _;
use talia_contracts::lit;
use talia_contracts_rpc::{TerminalAttachStreamEvent as Event, TerminalAttachStreamEventOutput};
use talia_kernel::ShellEvent;
use talia_prims::ManualClock;
use talia_terminal::output::{OutputQueue, Pulled};
use talia_terminal::{ObserveRequest, WriteRequest};

use crate::support::{Follow, PATIENCE, server};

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

#[tokio::test]
async fn a_queue_is_skipped_only_when_a_snapshot_is_much_shorter() {
    let queue = OutputQueue::new(Arc::new(ManualClock::default()), 1 << 23);
    queue.push(output(&"a".repeat(200_000), 1));
    assert!(!queue.skip(0), "it is soon there");
    queue.push(output(&"b".repeat(200_000), 2));
    assert!(!queue.skip(300_000));
    assert!(queue.skip(100_000));
    assert!(!queue.skip(100_000));
    assert_eq!(queue.pull().await, Pulled::Overflowed);
}

#[tokio::test]
async fn ctrl_c_shows_at_once_with_much_output_waiting() -> anyhow::Result<()> {
    let server = server()?;
    let script = "trap 'stop=1' INT; read go; yes | head -c 1000000; echo WRITTEN; \
                  while [ -z \"$stop\" ]; do sleep 1; done; echo AFTER; exec cat";
    let open = server.open_script("t1", script)?;
    let mut shell = Box::pin(server.terminals.watch("t1", "term-1"));
    server.terminals.open(open).await?;
    let request = ObserveRequest {
        thread_id: "t1".into(),
        terminal_id: "term-1".into(),
        ..ObserveRequest::default()
    };
    // One that types and one that only looks on. Neither reads yet.
    let mut typing = Follow::new(server.terminals.observe(request.clone(), "typing").await?);
    let mut looking = Follow::new(server.terminals.observe(request, "looking").await?);

    server.type_line("t1", "go\n").await?;
    let mut said = String::new();
    while !said.contains("WRITTEN") {
        let event = tokio::time::timeout(PATIENCE, shell.next()).await?;
        if let Some(ShellEvent::Output(data)) = event {
            said.push_str(&data);
        }
    }
    let interrupt = WriteRequest {
        thread_id: "t1".into(),
        terminal_id: "term-1".into(),
        data: "\u{3}".into(),
        ..WriteRequest::default()
    };
    server
        .terminals
        .write(interrupt, Some("typing"), None)
        .await?;

    typing.expect("AFTER").await?;
    assert!(typing.text.len() < 100_000, "{} bytes", typing.text.len());
    assert_eq!(typing.text.matches("AFTER").count(), 1);
    looking.expect("AFTER").await?;
    assert!(looking.text.len() > 1_000_000, "{}", looking.text.len());

    // Followed once, not twice: what is typed next comes one time.
    server.type_line("t1", "again\n").await?;
    let echoed = "again\r\nagain\r\n";
    typing.expect(echoed).await?;
    assert_eq!(typing.text.matches("again").count(), 2);
    Ok(())
}

#[tokio::test]
async fn ctrl_c_in_a_program_that_reads_keys_keeps_the_modes_it_set() -> anyhow::Result<()> {
    // One gets Ctrl+C as a key, as an agent's CLI; the other a signal, as `less`.
    for (modes, rest) in [
        ("raw", "dd bs=1 count=1 2>/dev/null"),
        ("-icanon", "while [ -z \"$stop\" ]; do sleep 1; done"),
    ] {
        let server = server()?;
        // More lines than are kept, and enough of them that a snapshot is short.
        let script = format!(
            "trap 'stop=1' INT; read go; stty {modes} -echo; printf '\\033[?2004h'; \
             yes a-line-of-some-forty-characters-to-fill-it | head -n 20000; echo WRITTEN; \
             {rest}; echo AFTER; exec cat"
        );
        let open = server.open_script("t1", &script)?;
        let mut shell = Box::pin(server.terminals.watch("t1", "term-1"));
        server.terminals.open(open).await?;
        let request = ObserveRequest {
            thread_id: "t1".into(),
            terminal_id: "term-1".into(),
            ..ObserveRequest::default()
        };
        let mut typing = Follow::new(server.terminals.observe(request, "typing").await?);
        server.type_line("t1", "go\n").await?;
        let mut said = String::new();
        while !said.contains("WRITTEN") {
            let event = tokio::time::timeout(PATIENCE, shell.next()).await?;
            if let Some(ShellEvent::Output(data)) = event {
                said.push_str(&data);
            }
        }
        let interrupt = WriteRequest {
            thread_id: "t1".into(),
            terminal_id: "term-1".into(),
            data: "\u{3}".into(),
            ..WriteRequest::default()
        };
        server
            .terminals
            .write(interrupt, Some("typing"), None)
            .await?;
        typing.expect("AFTER").await?;
        assert!(typing.text.contains("\u{1b}[?2004h"), "{modes}");
        assert!(
            typing.text.len() > 800_000,
            "{modes}: {}",
            typing.text.len()
        );
    }
    Ok(())
}

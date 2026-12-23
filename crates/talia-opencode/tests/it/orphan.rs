//! A turn nobody ended, as one whose run was stopped while it began, does not
//! refuse the thread's next message.

use talia_provider::{AdapterEvent, TerminalStatus};

use super::fake::Opened;
use super::second::Second;

#[tokio::test]
async fn the_next_turn_stops_it_on_opencode_1() {
    let mut opened = Opened::new(false).await;
    opened.start("one").await;
    for round in 0..3 {
        opened.start(&format!("again {round}")).await;
        let status = opened
            .event(|event| match event {
                AdapterEvent::TurnTerminal { status, .. } => Some(status),
                _ => None,
            })
            .await;
        assert!(matches!(status, TerminalStatus::Interrupted { .. }));
    }
    let abort = format!("POST /session/{}/abort", opened.native());
    assert_eq!(opened.fake.world().requests(&abort).len(), 3);
    assert_eq!(opened.prompted().len(), 4);
}

/// The stopped execution says that it ended only later: that is not the end of
/// the turn that stopped it.
#[tokio::test]
async fn the_next_turn_stops_it_on_opencode_2() {
    let mut second = Second::open().await;
    second.start("one").await;
    second.execution("session.execution.started");
    second.said("first").await;

    second.start("two").await;
    assert!(matches!(
        second.ended().await,
        TerminalStatus::Interrupted { .. }
    ));
    second.execution("session.execution.interrupted");
    second.execution("session.execution.started");
    second.said("second").await;
    second.execution("session.execution.succeeded");
    assert!(matches!(
        second.ended().await,
        TerminalStatus::Completed { .. }
    ));
    assert_eq!(second.requests("/interrupt"), 1);
    assert_eq!(second.requests("/prompt"), 2);
}

//! A Stop of the parent: what becomes of the results it waits for.

use crate::compare::{commands, stop_matches};

commands! {
    parent_stop: "parent-stop",
    parent_stop_two: "parent-stop-two",
    parent_stop_queued_wake: "parent-stop-queued-wake",
    parent_stop_told: "parent-stop-told",
    parent_stop_woken: "parent-stop-woken",
    parent_interrupt: "parent-interrupt",
    parent_interrupt_hold: "parent-interrupt-hold",
    parent_interrupt_alone: "parent-interrupt-alone",
    parent_interrupt_other: "parent-interrupt-other",
    parent_interrupt_wake: "parent-interrupt-wake",
    parent_interrupt_wake_of_two: "parent-interrupt-wake-of-two",
    parent_interrupt_wake_hold: "parent-interrupt-wake-hold",
}

#[tokio::test]
async fn stop_ends_the_children_that_work() {
    stop_matches("stop-children").await;
}

#[tokio::test]
async fn stop_ends_the_children_of_children() {
    stop_matches("stop-grandchild").await;
}

#[tokio::test]
async fn stop_ends_follow_ups_and_holds_the_rest() {
    stop_matches("stop-followups").await;
}

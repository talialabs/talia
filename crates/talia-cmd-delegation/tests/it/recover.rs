//! The server stopped before a result had reached its parent.

use crate::compare::recovery_matches;

macro_rules! recovered {
    ($($test:ident: $case:literal,)*) => {$(
        #[tokio::test]
        async fn $test() {
            recovery_matches($case).await;
        }
    )*};
}

recovered! {
    child_cut: "recover-child-cut",
    children_cut: "recover-children-cut",
    child_continues: "recover-child-continues",
    child_not_continued: "recover-child-not-continued",
    child_ended: "recover-child-ended",
    child_failed: "recover-child-failed",
    children_ended: "recover-children-ended",
    child_captured: "recover-child-captured",
    child_told: "recover-child-told",
    parent_busy: "recover-parent-busy",
    parent_cut: "recover-parent-cut",
    parent_continues: "recover-parent-continues",
    wake_unsent: "recover-wake-unsent",
    wake_sent: "recover-wake-sent",
    wake_queued: "recover-wake-queued",
    wake_cut: "recover-wake-cut",
    wake_cut_next: "recover-wake-cut-next",
    wake_continues: "recover-wake-continues",
    wake_answered: "recover-wake-answered",
    wake_cancelled: "recover-wake-cancelled",
    wake_captured: "recover-wake-captured",
    followup_cut: "recover-followup-cut",
}

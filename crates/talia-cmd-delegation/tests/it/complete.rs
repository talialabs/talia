//! A child's run ends.

use crate::compare::reaction_matches;

macro_rules! reactions {
    ($($test:ident: $case:literal after $reported:literal,)*) => {$(
        #[tokio::test]
        async fn $test() {
            reaction_matches($case, $reported).await;
        }
    )*};
}

reactions! {
    parent_running: "complete-parent-running" after 2,
    always: "complete-always" after 2,
    parent_ended: "complete-parent-ended" after 2,
    silent: "complete-silent" after 2,
    with_a_copy: "complete-with-a-copy" after 2,
    failed: "complete-failed" after 2,
    second: "complete-second" after 2,
    behind_run: "complete-behind-run" after 2,
    joins_wake: "complete-joins-wake" after 2,
    working_child: "complete-working-child" after 2,
    child_worker_ends: "complete-child-worker-ends" after 1,
    followup: "followup-answered" after 4,
    archived_parent: "complete-archived-parent" after 2,
}

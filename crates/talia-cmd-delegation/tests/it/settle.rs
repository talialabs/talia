//! The turn that answers a wake ends, or never starts, or drops the wake unread.

use crate::compare::{commands, settled_matches};

macro_rules! settled {
    ($($test:ident: $case:literal,)*) => {$(
        #[tokio::test]
        async fn $test() {
            settled_matches($case).await;
        }
    )*};
}

settled! {
    delivered: "settle-delivered",
    next: "settle-next",
    next_of_two: "settle-next-of-two",
    failed: "settle-failed",
    failed_next: "settle-failed-next",
    dropped: "settle-dropped",
    dropped_again: "settle-dropped-again",
    dropped_twice: "settle-dropped-twice",
    dropped_thrice: "settle-dropped-thrice",
    dropped_next: "settle-dropped-next",
    refused: "settle-refused",
    refused_limit: "settle-refused-limit",
    cancelled: "settle-cancelled",
    dropped_stopped: "settle-dropped-stopped",
    unread_accepted: "unread-accepted",
    unread_pending: "unread-pending",
    unread_read: "unread-read",
    unread_of_two: "unread-of-two",
    unread_stopped: "unread-stopped",
}

commands! {
    restart_woken: "restart-woken",
    restart_woken_next: "restart-woken-next",
    restart_other: "restart-other",
}

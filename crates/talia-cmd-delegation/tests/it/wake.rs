//! The commands on a task's wake.

use crate::compare::commands;

commands! {
    wake_always: "wake-always",
    wake_always_late: "wake-always-late",
    wake_always_after: "wake-always-after",
    wake_settled_only: "wake-settled-only",
    wake_same: "wake-same",
    wake_unknown_task: "wake-unknown-task",
    acknowledge_pending: "acknowledge-pending",
    acknowledge_twice: "acknowledge-twice",
    acknowledge_disposed: "acknowledge-disposed",
    acknowledge_unobserved: "acknowledge-unobserved",
    acknowledge_unobserved_late: "acknowledge-unobserved-late",
    acknowledge_queued_wake: "acknowledge-queued-wake",
    acknowledge_one_of_two: "acknowledge-one-of-two",
    acknowledge_started_wake: "acknowledge-started-wake",
    dispose_running: "dispose-running",
    dispose_pending: "dispose-pending",
    dispose_unknown_task: "dispose-unknown-task",
    accept_wake: "accept-wake",
    accept_wake_next: "accept-wake-next",
    accept_other_message: "accept-other-message",
}

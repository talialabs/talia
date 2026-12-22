//! A message to a child that has given its result.

use crate::compare::commands;

commands! {
    followup: "followup",
    followup_user: "followup-user",
    followup_parent_ended: "followup-parent-ended",
    followup_own: "followup-own",
    followup_server: "followup-server",
    followup_compact: "followup-compact",
    followup_early: "followup-early",
    followup_queued: "followup-queued",
    followup_steer: "followup-steer",
    followup_second: "followup-second",
    followup_after_stop: "followup-after-stop",
}

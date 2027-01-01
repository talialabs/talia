//! `OrchestrationV2SubscribeThreadInput`.

use serde::Deserialize;
use talia_model::ThreadId;
use talia_timeline::{Fold, SnapshotOptions, WireOptions, policy};

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Input {
    pub thread_id: ThreadId,
    /// The client has every event up to here.
    #[serde(default)]
    pub after_sequence: Option<i64>,
    /// The run of the server that told it so ([`talia_kernel::LogRuns`]).
    #[serde(default)]
    pub event_log_id: Option<String>,
    /// Send `synchronized` once the client is caught up.
    #[serde(default)]
    pub request_completion_marker: bool,
    #[serde(default)]
    pub accept_bounded_snapshot: bool,
    #[serde(default)]
    pub accept_compact_turn_items: bool,
    #[serde(default)]
    pub accept_deduped_bodies: bool,
    #[serde(default)]
    pub accept_compact_ids: bool,
    #[serde(default)]
    pub accept_compact_item_bodies: bool,
    #[serde(default)]
    pub accept_text_deltas: bool,
    #[serde(default)]
    pub accept_pruned_off_window_messages: bool,
    #[serde(default)]
    pub accept_history_gap: bool,
    #[serde(default)]
    pub accept_deferred_work: bool,
    #[serde(default)]
    pub accept_deferred_turns: bool,
}

impl Input {
    fn prune(&self) -> bool {
        self.accept_bounded_snapshot && self.accept_pruned_off_window_messages
    }

    pub fn snapshot_options(&self) -> SnapshotOptions {
        SnapshotOptions {
            row_limit: policy::SNAPSHOT_ROW_LIMIT,
            user_turn_limit: Some(policy::PAGE.max_user_turns),
            prune_off_window_messages: self.prune(),
            detach_prompt: self.accept_history_gap,
            fold: Fold::asked(self.accept_deferred_work, self.accept_deferred_turns),
        }
    }

    pub fn wire_options(&self) -> WireOptions {
        WireOptions {
            compact_turn_items: self.accept_compact_turn_items,
            dedupe_bodies: self.accept_deduped_bodies,
            compact_ids: self.accept_compact_ids,
            compact_item_bodies: self.accept_compact_item_bodies,
            prune_off_window_messages: self.prune(),
        }
    }
}

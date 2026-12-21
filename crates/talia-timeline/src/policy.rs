//! The sizes upstream bounds a timeline by (`threadHistoryPaging.ts:30-90`).

/// How much one history page may hold.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PagePolicy {
    pub max_user_turns: i64,
    pub max_items: i64,
    /// The row limit of a page that holds whole user turns.
    pub max_turn_items: i64,
    pub max_raw_turns: i64,
    pub max_encoded_bytes: usize,
    pub trim_unmatched_turn: bool,
}

/// Turn starts looked at, whoever wrote them.
pub const MAX_RAW_TURNS: i64 = 150;

pub const PAGE: PagePolicy = PagePolicy {
    max_user_turns: 10,
    max_items: 75,
    max_turn_items: 500,
    max_raw_turns: MAX_RAW_TURNS,
    max_encoded_bytes: 1024 * 1024,
    trim_unmatched_turn: true,
};

/// Pages older than the first.
pub const OLDER_PAGE: PagePolicy = PagePolicy {
    max_user_turns: 40,
    max_items: 150,
    max_turn_items: 1_000,
    max_raw_turns: 300,
    max_encoded_bytes: 2 * 1024 * 1024,
    trim_unmatched_turn: false,
};

/// Work items a turn may keep inline.
pub const INLINE_WORK_ITEM_LIMIT: i64 = 150;

/// The largest prompt a window is given from outside itself.
pub const DETACHED_PROMPT_MAX_BYTES: i64 = 256 * 1024;

/// Rows the snapshot window reads inside a long turn.
pub const SNAPSHOT_ROW_LIMIT: i64 = PAGE.max_items + 2;

/// Rows the snapshot window reads when the newest user turn fits.
pub const TURN_SNAPSHOT_ROW_LIMIT: i64 = PAGE.max_turn_items + 2;

//! One thread as a client reads it: the snapshot window, what is cut before it
//! goes on the wire, and the history pages before the window.

pub mod bounded;
mod counts;
pub mod dedupe;
mod detail;
mod error;
mod expire;
mod fold;
pub mod history;
pub mod item;
pub mod paging;
pub mod policy;
pub mod projection;
pub mod read;
mod records;
pub mod response;
mod rows;
mod text;
mod tool_output;
pub mod transcript;
pub mod visibility;
mod window;
pub mod wire;

pub use detail::{detail, turn_item};
pub use error::{Error, Result};
pub use expire::{is_expired, without_output};
pub use fold::{DeferredWork, FOLDING, Fold, Work};
pub use history::DELETED_STEPS;
pub use item::Item;
pub use projection::{Projection, VisibleItem};
pub use read::{
    DetachedPrompt, Snapshot, SnapshotOptions, snapshot, snapshot_window, thread_records,
};
pub use records::{hydrate, thread as thread_record};
pub use response::{Response, WireOptions, bounded_snapshot, full_snapshot};
pub use text::grapheme_prefix;
pub use tool_output::{
    claude_tool_name, compact_dynamic_output, compact_own_output, html_page_of_tool,
    mcp_app_of_tool, tool_attachment_id,
};

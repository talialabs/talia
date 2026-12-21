//! One thread as a client reads it: the snapshot window, what is cut before it
//! goes on the wire, and the history pages before the window.

pub mod dedupe;
mod error;
pub mod item;
pub mod policy;
pub mod projection;
pub mod read;
mod records;
mod rows;
mod text;
mod tool_output;
pub mod visibility;
mod window;
pub mod wire;

pub use error::{Error, Result};
pub use item::Item;
pub use projection::{Projection, VisibleItem};
pub use read::{DetachedPrompt, Snapshot, SnapshotOptions, snapshot, snapshot_window};

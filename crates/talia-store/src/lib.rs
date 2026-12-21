//! talia's access to the SQLite database that upstream's server also uses.
//! Either server can open what the other wrote.

mod checkpoint;
mod connection;
mod error;
mod files;
mod json;
mod migrations;
mod ownership;
mod row;
mod store;
mod text;

pub use checkpoint::{CheckpointPolicy, Clock};
pub use error::{Error, Result};
pub use files::StateDir;
pub use migrations::{Applied, HEAD, History, MigrationProgress, check, manifest};
pub use ownership::{OWNER_WATCH_INTERVAL, OwnerLock, is_owner_lock_held};
pub use row::{FromRow, Json, JsonWriter, Query, json_text};
pub use rusqlite;
pub use store::{Options, Pending, RECLAIM_INTERVAL, Store, WriteTx};
pub use text::{cjk_search_pairs, readable_search_text};

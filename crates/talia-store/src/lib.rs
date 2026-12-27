//! talia's access to the SQLite database that upstream's server also uses.
//! Either server can open what the other wrote.

mod backup;
mod checkpoint;
mod connection;
mod doctor;
mod error;
mod files;
mod migrations;
mod ownership;
mod reclaim;
mod row;
mod store;
mod text;

pub use backup::{
    Kept, can_share_blocks, check_room_for_copy, database_bytes, kept, last_migration, put_back,
    share_blocks,
};
pub use checkpoint::{CheckpointPolicy, Clock};
pub use doctor::{
    DoctorError, Inspection, LegacyOnly, Unchecked, compact, inspect, remove_legacy_database,
};
pub use error::{Error, Result};
pub use files::{StateDir, refuse_if_missing};
pub use migrations::{Applied, HEAD, History, MigrationProgress, check, empty_at_head, manifest};
pub use ownership::{OWNER_WATCH_INTERVAL, OwnerLock, is_owner_lock_held};
pub use reclaim::{
    DatabaseSize, RewriteError, format_bytes, shrink_copy, temporary_directory, write_into,
};
pub use row::{FromRow, Json, Query};
pub use rusqlite;
pub use store::{Options, Pending, RECLAIM_INTERVAL, Store, WriteTx};
pub use text::{cjk_search_pairs, plain_search_text, readable_search_text};

//! Upstream folds events twice, and this crate has both folds:
//!
//! - [`apply`] writes what events change in the read tables, inside the
//!   caller's transaction (`ProjectionStore.ts`, `apply`).
//! - [`MemoryOverlay`] applies them to records in memory, for decisions that
//!   read their own pending events (`ProjectionStore.ts`, `applyToProjection`).
//!
//! The two differ in places, as upstream's do. [`place`] gives turn items their
//! positions before they are stored (`TurnItemPositionStore.ts`).
//!
//! A commit calls [`place`], then appends the events to the log, then [`apply`].

mod apply;
mod error;
mod inline;
mod memory;
mod position;
mod pull_request;
mod rules;
mod turn_item;

use std::sync::Arc;

use talia_app::{Feature, Registry};
use talia_kernel::Overlay;

pub use apply::apply;
pub use error::{Cause, FoldError};
pub use memory::{MemoryOverlay, apply_to_records};
pub use position::{Allocation, Placement, allocate, place};
pub use pull_request::{
    ChangeRequestForge, PullRequestKey, azure_key, change_request_forge, change_request_key,
    legacy_pull_request_key, pull_request_key, pull_request_links, relinked,
};

/// Provides the in-memory fold to the crates that decide.
pub struct Fold;

impl Feature for Fold {
    fn name(&self) -> &'static str {
        "fold"
    }

    fn register(&self, app: &mut Registry) {
        app.provides::<dyn Overlay>(Arc::new(MemoryOverlay));
    }
}

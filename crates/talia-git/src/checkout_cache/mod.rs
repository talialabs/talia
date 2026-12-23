//! Upstream's cache of checkouts, from which a new worktree is cloned
//! (`vcs/worktreeCheckoutCache.ts`).

mod cloner;

pub use cloner::{CheckoutCloner, native_cloner};

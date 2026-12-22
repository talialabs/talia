//! Upstream's `packages/shared/src/paletteSearch.ts`, as far as the server
//! uses it: how a query matches a message and a thread, and which result comes
//! first.

pub(crate) mod field;
pub(crate) mod fold;
pub(crate) mod message;
pub(crate) mod thread;

//! Tasks started from outside: the URL of a webhook task, who may call it and
//! what becomes of each request (`scheduledTasks/` upstream). What a request says
//! of the account service counts only as far as `talia-connect` vouches for it
//! (`HookRequest::relayed`).
//!
//! SECURITY: the URL is open to anyone who reaches the server. `verify` holds
//! the token and signature checks, `trigger` the order they are made in.

mod dedupe;
mod filter;
pub(crate) mod limits;
pub(crate) mod log;
mod pending;
mod route;
mod template;
mod trigger;
pub(crate) mod verify;

#[cfg(test)]
mod tests;

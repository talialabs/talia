//! OpenCode 2 (`server/v2/` of upstream's `provider-opencode`): another
//! protocol, on the server and the processes both generations share.

pub(crate) mod api;
pub(crate) mod catalog;
pub(crate) mod rules;
pub(crate) mod server;
pub(crate) mod service;
pub(crate) mod session;
pub(crate) mod status;
pub(crate) mod text;
pub(crate) mod usage;
pub(crate) mod watch;

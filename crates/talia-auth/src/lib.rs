//! Who may talk to the server: pairing codes, sessions, cookies, socket
//! tickets and scopes. Upstream: `apps/server/src/auth/`.
//!
//! [`SessionCheck`] is what the rest of the server uses.

mod check;

pub use check::{Connection, SessionCheck, TicketUse};

//! The server's own way out to the internet: a Cloudflare tunnel of the user,
//! held open by a `cloudflared` that talia starts, watches and ends.
//!
//! Upstream's tunnel belongs to T3 Connect; this one to the user, so nothing of
//! a relay, an account or a sign-in elsewhere is here. The user makes the tunnel
//! at Cloudflare and gives talia its run token ([`command`]); the server holds
//! it open from then on ([`TunnelFeature`]). It may lead to this server and to
//! nothing else ([`Connector`]). Who gets in through it is decided by
//! `talia-server`.

mod calls;
pub mod cloudflare;
pub mod command;
mod connector;
mod feature;
mod files;
mod lent;
pub mod made;
mod relay_client;
mod setting;

pub use connector::{Connector, Failure, Program, State};
pub use feature::{TunnelFeature, end_leftover};
pub use files::{FOLDER, FileError, Files};
pub use lent::{Held, Lent, Loan};
pub use relay_client::{
    Asset, Found, InstallError, OVERRIDE, RelayClient, Stage, Status, Variables, platform,
};
pub use setting::{HostName, InvalidHost, Setting, TokenProblem, check_token, read_token};

//! Who may talk to the server: pairing codes, sessions, cookies, socket
//! tickets and scopes. Upstream: `apps/server/src/auth/`.
//!
//! [`SessionCheck`] is what the rest of the server uses; [`AuthFeature`]
//! provides it.

mod access;
mod answer;
mod changes;
mod check;
mod command_sessions;
mod connect;
mod connect_right;
mod control;
mod core;
mod desktop;
mod dpop;
mod error;
mod feature;
mod files;
mod given;
mod http;
mod links;
mod outage;
mod owners;
mod request;
mod rows;
mod scopes;
mod service;
mod token;

pub use access::{DeviceRequest, TrustedDevice};
pub use check::{Connection, SessionCheck, TicketUse};
pub use command_sessions::{
    CommandError, CommandSession, CommandSessions, administrative_client_scopes,
    standard_client_scopes,
};
pub use connect::{ConnectCode, ConnectCodes, ConnectDevice, NoConnectCode};
pub use connect_right::{ConnectRight, ConnectRights};
pub use control::{ConnectDevices, ListedSession, NewPairingLink, NewSession, PairingLink};
pub use dpop::checked_twice;
pub use feature::AuthFeature;
pub use files::{FileError, environment_id};
pub use links::{
    Approver, CodeRefused, LinkCode, LinkRefused, LinkSession, LinkSessions, LinkedCaller,
    McpClient,
};
pub use outage::ConnectOutage;
pub use owners::{NoOwners, Owner, SessionOwners};
pub use request::local_origin;
pub use rows::{Client as ClientMetadata, DeviceType};
pub use service::StartupPairing;

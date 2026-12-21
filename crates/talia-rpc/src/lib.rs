//! The server side of Effect RPC (effect 4.2.0) over WebSocket, as upstream's
//! clients speak it.
//!
//! - [`Router`] maps method names to one-shot and streaming handlers.
//! - [`Connection`] is the protocol engine for one client: it takes the text
//!   of each message and hands back the [`Frame`]s to send. It does no I/O.
//! - [`RpcUpgrade`] puts the engine behind an `axum` route, over a WebSocket
//!   with `permessage-deflate`.
//!
//! ```no_run
//! use std::sync::Arc;
//! use axum::{Router, response::Response, routing::get};
//! use serde_json::{Value, json};
//! use talia_prims::SystemClock;
//! use talia_rpc::{ConnectionContext, RpcUpgrade};
//!
//! let mut methods = talia_rpc::Router::new();
//! methods.unary("server.probe", |_payload: Value, _request| async {
//!     Ok(json!({ "serverTime": "2026-01-01T00:00:00.000Z" }))
//! });
//! let methods = Arc::new(methods);
//! let clock = Arc::new(SystemClock::new());
//!
//! let app: Router = Router::new().route(
//!     "/ws",
//!     get(move |upgrade: RpcUpgrade| async move {
//!         // Authenticate here, from `upgrade.headers()` and `upgrade.query()`.
//!         let response: Response = upgrade.on_upgrade(move |socket| async move {
//!             let close = std::future::pending();
//!             socket
//!                 .serve(methods, ConnectionContext::new(), clock, close)
//!                 .await;
//!         });
//!         response
//!     }),
//! );
//! ```

mod connection;
mod envelope;
mod frame_parts;
mod route;
mod router;
mod websocket;
mod window;

pub use connection::{
    Closed, Connection, ConnectionHandle, Frame, HEARTBEAT_INTERVAL, Options, Outbound, Sink,
    close_code,
};
pub use envelope::RequestId;
pub use frame_parts::{PART_BYTES, PART_PREFIX, split_frame};
pub use route::{RpcSocket, RpcUpgrade, UpgradeRejection};
pub use router::{Chunk, ConnectionContext, Failure, RequestContext, Router, Trace};
pub use websocket::{Deflate, MAX_MESSAGE_BYTES, serve_socket};

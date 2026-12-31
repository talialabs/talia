//! How a feature crate plugs into the server.
//!
//! A feature implements [`Feature`] and, in `register`, says what it offers and
//! what it needs. `talia-server` holds one list of features and nothing else, so
//! a new feature crate is one line there.
//!
//! ```
//! use std::sync::Arc;
//! use serde_json::json;
//! use talia_app::{Feature, Registry};
//!
//! trait Greeting: Send + Sync {
//!     fn text(&self) -> String;
//! }
//! struct Hello;
//! impl Greeting for Hello {
//!     fn text(&self) -> String {
//!         "hello".into()
//!     }
//! }
//!
//! struct GreetingFeature;
//! impl Feature for GreetingFeature {
//!     fn name(&self) -> &'static str {
//!         "greeting"
//!     }
//!     fn register(&self, app: &mut Registry) {
//!         app.provides::<dyn Greeting>(Arc::new(Hello));
//!     }
//! }
//!
//! struct ProbeFeature;
//! impl Feature for ProbeFeature {
//!     fn name(&self) -> &'static str {
//!         "probe"
//!     }
//!     fn register(&self, app: &mut Registry) {
//!         // Resolved when every feature has registered, so order does not matter.
//!         let greeting = app.needs::<dyn Greeting>();
//!         app.unary("server.probe", move |_request| {
//!             let greeting = greeting.clone();
//!             async move { Ok(json!({ "text": greeting.get().text() })) }
//!         });
//!     }
//! }
//!
//! let app = talia_app::assemble(&[&ProbeFeature, &GreetingFeature]).expect("features fit");
//! assert!(app.rpc.is_built("server.probe"));
//! ```

mod body_deadline;
mod invocation;
mod lifecycle;
mod refusals;
mod registry;
mod route;
mod rpc;
mod server;

pub use body_deadline::{BodyDeadline, GuestPass};
pub use invocation::{browser_setup_command, shell_word};
pub use lifecycle::{HookError, HookFuture, Phase, StartHook, StopHook};
pub use refusals::{Refusals, Sender};
pub use registry::{
    App, Feature, HttpRoute, Need, Problem, Problems, Registry, SocketClosedHook, Want, assemble,
};
pub use route::{Route, route_of};
pub use rpc::{
    Answer, BoxFuture, ClientSession, Items, MethodKind, Placeholder, RpcError, RpcRequest,
    RpcSink, RpcTable, SinkClosed, Streaming, Unary,
};
pub use server::{
    ACCOUNT_ONLY, AlwaysOn, ConfigCompactor, ConfigPart, ConfigParts, Desktop, DevWeb, Environment,
    EnvironmentCapabilities, FixedConfig, HomeDoor, HomeWish, LimitSources, LoginPath, PublicHost,
    Reason, Rescan, ServedAddress, ServerOptions, ServerUpdates, UpdateOffer, ViaHome, ViaTunnel,
    WelcomeTargets,
};

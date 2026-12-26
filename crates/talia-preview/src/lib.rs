//! The preview: the browser tab beside a conversation that the person and the
//! agent share. Upstream: `apps/server/src/preview`.

pub mod address;
mod app_socket;
pub mod browser;
pub mod cdp;
pub mod chrome;
pub mod desktop;
mod feature;
pub mod model;
mod open_route;
mod render;
mod rpc;
pub mod sessions;
pub mod stream;
pub mod tools;
mod tunnel;

pub use feature::PreviewFeature;

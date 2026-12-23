//! The preview: the browser tab beside a conversation that the person and the
//! agent share. Upstream: `apps/server/src/preview`.

pub mod address;
pub mod browser;
pub mod cdp;
pub mod chrome;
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

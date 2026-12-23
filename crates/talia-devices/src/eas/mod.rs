//! Cloud simulators from Expo Simulators as a host of devices
//! (`EasDeviceHost.ts`). A device exists only while a session runs, and every
//! session bills the Expo account until it stops.

mod host;
mod ledger;
mod project;
mod sessions;
#[cfg(test)]
mod tests;

pub(crate) use host::EasHost;
pub(crate) use sessions::EasContext;

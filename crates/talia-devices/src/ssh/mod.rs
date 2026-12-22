//! Another machine as the host of devices, over `ssh`. Everything that leaves
//! this machine that way is built in this folder.

mod command;
mod forward;
mod host;
pub(crate) mod hosts;
mod local;
mod probe;

pub(crate) use host::SshContext;
pub(crate) use local::assigned_here;

//! Another machine as the host of devices, over `ssh`. Everything that leaves
//! this machine that way is built in this folder.

mod command;
mod forward;
mod host;
mod local;
mod probe;

pub(crate) use host::{OnStatus, SshContext, SshHost};
pub(crate) use local::{LocalAddresses, assigned_here, is_this_machine, other_machines};
pub(crate) use probe::probe;

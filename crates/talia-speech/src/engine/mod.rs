//! What runs a model on this machine: Node.js, and the packages upstream ships
//! with its app (`install.rs`). Nothing of them is linked into this server.

pub(crate) mod child;
pub(crate) mod install;
pub(crate) mod node;

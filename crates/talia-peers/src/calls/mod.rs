//! What agents here do over the links: `client` is the MCP client, `forward`
//! runs a tool there instead of here.

pub(crate) mod client;
mod forward;
mod upload;

pub(crate) use forward::Forward;

//! The server's own MCP server ("t3-code"), which every agent of a thread is
//! connected to: the agents' credentials, the `/mcp` endpoint and its tools.
//!
//! Any feature adds a tool with [`add_tool`]. The definitions agents read are
//! upstream's, in `data/tools.json`; `docs/design/as-built/talia-mcp.md` lists
//! which tools are missing.

mod agent_tools;
mod arguments;
mod caller;
mod catalogue;
mod credentials;
mod exposure;
mod feature;
mod http;
mod linked;
mod methods;
mod page;
mod registry;
mod rpc;
mod secrets;
mod sessions;
mod thread_group;
mod tool;
mod tools;

pub use agent_tools::{expand_references, resolve as resolve_agent_tools};
pub use caller::{Caller, LinkClient, Who};
pub use catalogue::{DEFINITIONS, Definition, ListedTo};
pub use feature::McpFeature;
pub use registry::{Grant, Registry as Credentials};
pub use secrets::{SecretError, Secrets};
pub use tool::{Tool, ToolCall, ToolError, ToolOutput, Tools, add_tool};
pub use tools::AgentToolsFeature;

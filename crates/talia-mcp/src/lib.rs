//! The server's own MCP server (`talia` to agents, `t3-code` on
//! the wire), which every agent of a thread is
//! connected to: the agents' credentials, the `/mcp` endpoint and its tools.
//!
//! Any feature adds a tool with [`add_tool`]. The definitions agents read are
//! upstream's, in `data/tools.json`; `docs/design/as-built/talia-mcp.md` lists
//! which tools are missing.

mod agent_tools;
mod apps;
mod arguments;
mod caller;
mod catalogue;
mod client_input;
mod credentials;
mod events;
mod exposure;
mod feature;
mod gateway;
mod gateway_list;
mod http;
mod icons;
mod kept;
mod linked;
mod login_shell;
mod methods;
mod notices;
mod oauth;
mod outbound;
mod page;
mod preview_themes;
mod registry;
mod relay;
mod rpc;
mod secrets;
mod sessions;
mod sign_ins;
mod signin;
mod thread_group;
mod tool;
mod tool_list;
mod tools;
mod webhooks;
mod words;

pub use agent_tools::{expand_references, resolve as resolve_agent_tools};
pub use caller::{Caller, OutsideClient, Who};
pub use catalogue::{DEFINITIONS, Definition, ListedTo, OWN};
pub use feature::McpFeature;
pub use gateway::McpGatewayRoutes;
pub use login_shell::{account_shell, read_variables_within};
pub use preview_themes::{PreviewThemes, Viewer};
pub use registry::{Grant, Registry as Credentials};
pub use secrets::{SecretError, Secrets};
pub use sign_ins::McpSignIns;
pub use signin::McpSignInFeature;
pub use tool::{Tool, ToolCall, ToolError, ToolOutput, Tools, add_tool};
pub use tools::{AgentToolsFeature, WidgetToolsFeature, add_acting_tool};

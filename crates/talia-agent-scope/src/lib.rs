//! Agents in scopes of the user's systemd (`process/agentScope.ts`): together
//! they have a limit of memory below that of the machine, so a runaway test
//! run ends the agent and not the server or sshd; everything an agent started
//! can be ended with it; and systemd says when one was killed for its memory.
//!
//! On, on Linux, unless `TALIA_AGENT_SCOPES` turns it off: see
//! [`AgentScopeFeature`]. Whoever starts
//! agents asks [`AgentScopes::wrap`] how, which without scopes is just as asked.
//!
//! All that stops, kills or resets a unit is in `end.rs`.

mod command;
mod end;
mod feature;
mod limits;
pub mod names;
mod owner;
mod scopes;
pub mod scripted;
mod systemd;

pub use feature::{AgentScopeFeature, SWITCH, is_passed_on};
pub use owner::not_spared;
pub use scopes::{AgentGroup, AgentGroups, AgentScopes, Host, Launch, Launched};
pub use systemd::Env;

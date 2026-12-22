//! What releases of `agy` differ in.

use serde_json::Value;

pub type Version = [u64; 3];

/// `agy acp` steers a running turn with the next prompt; before, it queued it.
pub const PROMPT_STEERING: Version = [1, 5, 0];
/// Every model is offered to every client.
pub const OPEN_MODEL_ACCESS: Version = [1, 5, 1];
/// Clients' MCP servers are found on demand unless named as eager.
pub const EAGER_MCP_SERVERS: Version = [1, 5, 26];
/// A leading `~` in the user's `skills.json` is the home directory.
pub const SKILLS_CONFIG_HOME: Version = [1, 5, 30];

/// `parseAntigravityVersion`
#[must_use]
pub fn parse(text: &str) -> Option<Version> {
    let text = talia_prims::js::trim(text);
    let text = text
        .strip_prefix('v')
        .or(text.strip_prefix("agy_acp_server_"))
        .unwrap_or(text);
    let mut parts = text.splitn(3, '.');
    let whole = |part: &str| part.parse::<u64>().ok().filter(|_| !part.starts_with('+'));
    let major = whole(parts.next()?)?;
    let minor = whole(parts.next()?)?;
    let last = parts.next()?;
    let digits = last.len() - last.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    Some([major, minor, whole(&last[..digits])?])
}

/// The version an agent gives in its answer to `initialize`.
#[must_use]
pub fn of_agent(initialized: &Value) -> Option<Version> {
    parse(initialized["agentInfo"]["version"].as_str()?)
}

#[must_use]
pub fn is_at_least(version: Option<Version>, release: Version) -> bool {
    version.is_some_and(|version| version >= release)
}

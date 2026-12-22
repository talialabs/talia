//! What talia calls its units in the user's systemd. The T3 Code server on the
//! same machine has units of its own (`t3code-…`, `app-t3code…`), so nothing
//! here may ever name one of those.

use sha2::{Digest, Sha256};

/// Holds every agent and terminal of every talia of this user. A dash in the
/// name of a slice makes it a child of the slice before the dash.
pub const AGENTS_SLICE: &str = "app-talia-agents.slice";
/// Owns [`AGENTS_SLICE`] and competes with the server under `app.slice`.
pub const PARENT_SLICE: &str = "app-talia.slice";

const OWNED: &str = "app-talia-agents-";
const UNIT: &str = "talia-";
/// The short-lived scopes that only find out whether a scope can be made.
pub const CHECK: &str = "check";

/// The slice for the agents of the server with this state directory
/// (`ownedAgentSlice`).
pub fn owned_slice(state_dir: &str) -> String {
    let mut hash = String::new();
    for byte in &Sha256::digest(state_dir)[..6] {
        hash.push_str(&format!("{byte:02x}"));
    }
    format!("{OWNED}{hash}.slice")
}

/// `unitName`: the scope of one process. `uuid` makes it unique.
pub fn scope(name: &str, uuid: &str) -> String {
    format!("{UNIT}{name}-{}.scope", uuid.get(..8).unwrap_or(uuid))
}

fn is_hex(text: &str, length: usize) -> bool {
    text.len() == length && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// What runs in a scope of talia's, `claude` for `talia-claude-0a1b2c3d.scope`.
/// None for every other name.
pub fn agent_of(unit: &str) -> Option<&str> {
    let rest = unit.strip_prefix(UNIT)?.strip_suffix(".scope")?;
    let (agent, id) = rest.rsplit_once('-')?;
    let plain = |b: u8| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'-');
    let named = !agent.is_empty() && agent.bytes().all(plain);
    (named && is_hex(id, 8)).then_some(agent)
}

/// What systemd is told about a scope, and writes into the journal. Without it
/// that is the whole command line, which can hold a key of the user's.
pub fn description(unit: &str) -> String {
    format!("{UNIT}{}", agent_of(unit).unwrap_or("agent"))
}

/// Whether talia may stop, kill or reset this unit: a scope that it named
/// itself, or the slice of one server's agents. Neither the slice that all
/// servers share nor anything with a pattern in its name.
pub fn may_end(unit: &str) -> bool {
    let owned = unit
        .strip_prefix(OWNED)
        .and_then(|rest| rest.strip_suffix(".slice"));
    agent_of(unit).is_some() || owned.is_some_and(|hash| is_hex(hash, 12))
}

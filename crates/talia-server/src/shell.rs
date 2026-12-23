//! The shell that talia is started from can be one of an agent that T3 Code
//! runs, or of a tmux that such an agent started.

use std::ffi::{OsStr, OsString};
use std::io;
use std::os::unix::process::CommandExt;
use std::process::Command;

use talia_claude_cli::process::PROCESS_MARKER;

/// What T3 Code's Claude adapter gives an agent besides `T3CODE_*`: the task
/// list of its thread, and that a turn is to be resumed.
const OF_ITS_AGENT: [&str; 3] = [
    "CLAUDE_CODE_TASK_LIST_ID",
    "CLAUDE_CODE_RESUME_INTERRUPTED_TURN",
    "CLAUDE_CODE_RESUME_REASON",
];

/// The variables that say something of T3 Code's agent and its server and
/// nothing of this one. None without the marker: then whoever starts talia has
/// set them on purpose. Except `T3_ACP_MCP_*`, the address and the bearer of an
/// ACP agent's thread: nobody sets those by hand, and T3 Code gives such an
/// agent no marker.
fn foreign(mut names: Vec<OsString>) -> Vec<OsString> {
    let marked = names.iter().any(|name| name == PROCESS_MARKER);
    let theirs = |name: &OsString| {
        let bytes = name.as_encoded_bytes();
        bytes.starts_with(b"T3_ACP_MCP_")
            || (marked
                && (bytes.starts_with(b"T3CODE_")
                    || OF_ITS_AGENT.iter().any(|known| name == OsStr::new(known))))
    };
    names.retain(theirs);
    names.sort();
    names
}

/// When an agent of T3 Code ends, T3 Code kills every process that has the
/// agent's marker in the environment it was started with. If this one has it,
/// the program runs again in its place without it, and this returns only when
/// that failed.
pub fn leave_agent() -> io::Result<()> {
    let names = foreign(std::env::vars_os().map(|(name, _)| name).collect());
    if names.is_empty() {
        return Ok(());
    }
    let mut arguments = std::env::args_os();
    let mut again = Command::new(std::env::current_exe()?);
    if let Some(name) = arguments.next() {
        again.arg0(name);
    }
    again.args(arguments);
    for name in &names {
        again.env_remove(name);
    }
    let names: Vec<_> = names.iter().map(|name| name.to_string_lossy()).collect();
    // The names only: a value can be a token.
    tracing::warn!(
        "started from the shell of a T3 Code agent, whose processes are stopped when it ends: \
         started again without {}. If the agent also started this terminal or tmux, talia still \
         ends with it; then start talia from a terminal of your own",
        names.join(", ")
    );
    Err(again.exec())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_an_agents_is_foreign() {
        let foreign = |names: &[&str]| foreign(names.iter().map(OsString::from).collect());
        let set = ["T3CODE_HOST", "CLAUDE_CODE_TASK_LIST_ID", "PATH"];
        assert!(foreign(&set).is_empty());
        let marked = [&set[..], &[PROCESS_MARKER, "CLAUDE_CONFIG_DIR"]].concat();
        assert_eq!(
            foreign(&marked),
            ["CLAUDE_CODE_TASK_LIST_ID", PROCESS_MARKER, "T3CODE_HOST"]
        );
        // With or without the marker.
        let acp = ["T3_ACP_MCP_ENDPOINT", "T3_ACP_MCP_AUTHORIZATION", "PATH"];
        assert_eq!(
            foreign(&acp),
            ["T3_ACP_MCP_AUTHORIZATION", "T3_ACP_MCP_ENDPOINT"]
        );
    }
}

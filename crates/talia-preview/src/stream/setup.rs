//! What a viewer of a machine that is not set up for the browser is told: the
//! whole command as a message, then close code 4503 with it as the reason.

use serde_json::{Value, json};

use super::LONGEST_REASON;

pub(super) const CLOSE_CODE: u16 = 4503;
/// The command of a reason that would be too long. It finds talia where the
/// person's own `PATH` has it, and leaves out a chosen home: the message has
/// the whole one.
const SHORT: &str = r#"sudo env "PATH=$PATH" talia browser setup"#;

/// `need` is `sandbox` or `libraries`.
pub(super) fn message(need: &str, command: &str) -> Value {
    json!({ "type": "hostSetup", "need": need, "command": command })
}

pub(super) fn reason(need: &str, command: &str) -> String {
    let told = |command| talia_json::stringify(&json!({ "need": need, "command": command }));
    let whole = told(command);
    if whole.len() <= LONGEST_REASON {
        whole
    } else {
        told(SHORT)
    }
}

#[cfg(test)]
mod tests;

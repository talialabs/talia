//! Devin has no way to ask before it runs a command. Upstream runs its commands
//! for it, each behind the thread's approval (`clientTerminals`); until talia
//! does, Devin works only in a thread that asks for nothing.

use std::path::Path;

use serde_json::Value;
use talia_model::RuntimeMode;
use talia_provider::RuntimePolicy;

use crate::settings::{Instance, Source};

const ONLY_FULL_ACCESS: &str = "Devin cannot ask before it runs commands, so it works only with Full access. Switch this thread to Full access, or choose another agent.";
const NOT_ALLOWED_HERE: &str = "Devin cannot ask before it runs commands, so it works only with Full access, which this server does not allow. Choose another agent.";

/// The modes a thread with Devin can be put into. `approval-required` is one
/// although such a thread is refused: the web app shows a mode that is not
/// listed as the first that is, so a supervised thread would seem to have full
/// access, and could not be given it either.
pub const MODES: [&str; 2] = ["approval-required", "full-access"];

/// Why Devin must not work under `policy`.
#[must_use]
pub fn refusal(policy: &RuntimePolicy) -> Option<String> {
    if (policy.max_runtime_mode).is_some_and(|ceiling| ceiling != RuntimeMode::FullAccess) {
        return Some(NOT_ALLOWED_HERE.to_owned());
    }
    let asks = policy.approval_policy.as_ref();
    let asks = asks.is_some_and(|policy| policy != "never");
    let sandbox = policy.sandbox_policy.as_ref();
    let held = sandbox.is_some_and(|sandbox| sandbox["type"] != "dangerFullAccess");
    let free = policy.runtime_mode == RuntimeMode::FullAccess && !asks && !held;
    (!free).then(|| ONLY_FULL_ACCESS.to_owned())
}

/// Whether a word of a command line names Devin: a file, a package or a
/// wrapper's (`/opt/devin`, `devin.exe`, `@cognition/devin@2`, `run-devin.sh`).
fn names_devin(word: &str) -> bool {
    let name = word.trim_end_matches(['/', '\\']);
    let name = name.rsplit(['/', '\\']).next().unwrap_or(name);
    name.split(|c: char| !c.is_ascii_alphanumeric())
        .any(|part| part.eq_ignore_ascii_case("devin"))
}

/// Whether the settings say so. Upstream goes by the registry id alone; a
/// command of the user's own asks as little.
#[must_use]
pub fn is_started(instance: &Instance) -> bool {
    let named = matches!(&instance.source, Source::Registry(id) if id == "devin");
    named || is_command(&instance.command_path, &instance.command_args)
}

/// Whether the command starts Devin, by its name or, through a runner or a
/// shell, by its arguments.
#[must_use]
pub fn is_command(program: &str, args: &[String]) -> bool {
    let apart = |c: char| c.is_whitespace() || "'\"`=;&|()<>".contains(c);
    names_devin(program) || args.iter().any(|it| it.split(apart).any(names_devin))
}

/// Whether the program is a link to Devin's. Looks at files.
#[must_use]
pub fn is_link(program: &Path) -> bool {
    let real = std::fs::canonicalize(program);
    real.is_ok_and(|real| names_devin(&real.to_string_lossy()))
}

/// Whether the agent that greeted is Devin, whatever it was started as.
#[must_use]
pub fn greets(initialized: &Value) -> bool {
    let info = &initialized["agentInfo"];
    let said = |key: &str| info[key].as_str().unwrap_or_default().to_ascii_lowercase();
    said("name").contains("devin")
        || said("title").contains("devin")
        // The prefix of its own extensions.
        || initialized.to_string().contains("\"cognition.ai/")
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn devin_is_known_by_its_command_and_its_greeting() {
        let command = |program: &str, args: &[&str]| {
            let args: Vec<String> = args.iter().map(|it| (*it).to_owned()).collect();
            is_command(program, &args)
        };
        assert!(command("devin", &["--acp"]));
        assert!(command("/opt/agents/Devin.exe", &[]));
        assert!(command("C:\\tools\\devin.cmd", &[]));
        assert!(command("/home/me/bin/run-devin.sh", &[]));
        assert!(command("npx", &["-y", "@cognition/devin@2.1"]));
        assert!(command(
            "bash",
            &["-lc", "FORCE_TTY=1 exec '/opt/devin' --acp"]
        ));
        assert!(!command("goose", &["acp"]));
        // Somebody of that name.
        assert!(!command("/home/devin/bin/goose", &["/home/devin/agent.js"]));

        assert!(greets(&json!({"agentInfo": {"name": "Devin CLI"}})));
        assert!(greets(
            &json!({"agentCapabilities": {"_meta": {"cognition.ai/x": true}}})
        ));
        assert!(!greets(&json!({"agentInfo": {"name": "goose"}})));
        assert!(!greets(&Value::Null));
    }
}

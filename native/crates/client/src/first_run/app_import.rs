//! "Import from T3 Code": what the server finds of the other app on its computer is brought by an
//! agent, in a thread that starts with the words below. The work is a tool of the server's
//! (`talia_import`), which asks the person before it writes.

use serde_json::{Value, json};

use crate::Call;
use crate::outside::link::{Choice, choice};

/// What a server says of itself that has the import and finds the other app.
pub const CAPABILITY: &str = "appImport";
/// The same of one that can copy the API keys along.
pub const KEYS: &str = "appImportKeys";

/// The person lets the API keys come with the import of one thread. Only the app says so, on a
/// press of theirs: the agent that imports has no way to.
pub const ALLOW_KEYS: &str = "appImport.allowKeys";

/// The first message of the thread.
pub const PROMPT: &str = "Help me bring everything from T3 Code, the app on this computer, into \
talia. Use the tool `import_from_t3_code` (an older talia calls it `talia_import`): look first, and tell me in a few sentences what would come. \
Then start the import, which asks me for a yes. Afterwards tell me what came, what did not and \
why, and go with me through what is left to do, one thing at a time. At the end ask me whether I \
go on using T3 Code beside talia or move over. Do not touch the databases of T3 Code or talia \
yourself.";

/// The agents whose questions for a yes the server shows to the person. The tool imports with no
/// other.
const AGENTS: [&str; 2] = ["claude", "codex"];

#[must_use]
pub fn offered(config: &Value) -> bool {
    config["environment"]["capabilities"][CAPABILITY] == true
}

#[must_use]
pub fn offers_keys(config: &Value) -> bool {
    config["environment"]["capabilities"][KEYS] == true
}

#[must_use]
pub fn allow_keys(thread: &str, allow: bool) -> Call {
    Call::change(ALLOW_KEYS, json!({ "threadId": thread, "allow": allow }))
}

/// The account to import with, where `instance`, which a new thread has, cannot: `None` when it
/// can, and an error when none here can.
///
/// # Errors
///
/// When neither Claude Code nor Codex is ready.
pub fn agent(config: &Value, instance: &str) -> Result<Option<Choice>, &'static str> {
    let can: Vec<Choice> = { AGENTS.iter() }
        .filter_map(|name| choice(config, name, None))
        .collect();
    let mut listed = config["providers"].as_array().into_iter().flatten();
    let own = listed.find(|one| one["instanceId"] == instance);
    let is_one = own.is_some_and(|one| {
        let driver = one["driver"].as_str().unwrap_or_default().to_lowercase();
        ["claudeagent", "codex"].contains(&driver.as_str())
            && one["enabled"] == true
            && one["status"] == "ready"
    });
    match can.into_iter().next() {
        _ if is_one => Ok(None),
        Some(other) => Ok(Some(other)),
        None => Err("Claude Code or Codex does this. Sign in to one of them first."),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn an_agent_that_can_ask_the_person_imports() {
        let one = |driver: &str, status: &str| {
            json!({"instanceId": format!("my-{driver}"), "driver": driver, "enabled": true,
                "status": status, "models": [{"slug": format!("{driver}-model")}]})
        };
        let config = |claude: &str, codex: &str| {
            json!({"providers": [one("cursor", "ready"), one("claudeAgent", claude),
                one("codex", codex)]})
        };
        let with = |config: &Value, instance: &str| {
            agent(config, instance).map(|other| other.map(|one| (one.instance, one.model)))
        };
        let both = config("ready", "ready");
        assert_eq!(with(&both, "my-codex"), Ok(None));
        let claude = ("my-claudeAgent".to_owned(), "claudeAgent-model".to_owned());
        assert_eq!(with(&both, "my-cursor"), Ok(Some(claude)));
        let codex = ("my-codex".to_owned(), "codex-model".to_owned());
        let one = config("error", "ready");
        assert_eq!(with(&one, "my-claudeAgent"), Ok(Some(codex)));
        assert!(with(&config("error", "error"), "my-cursor").is_err());
    }
}

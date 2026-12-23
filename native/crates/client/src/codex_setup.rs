//! A Codex that the server installs and runs for a ChatGPT account ("managed"), as against the
//! Codex command line tool that is already on its machine ("existing"). Upstream's
//! `CodexSetupSection` and `AddCodexAccountDialog`.

use serde_json::{Map, Value, json};

pub const SUBSCRIBE: &str = "provider.install.subscribe";
pub const START: &str = "provider.install.start";
pub const CANCEL: &str = "provider.install.cancel";

/// What a failed call says when the server gave no words of its own.
pub const FAILED: &str = "Codex setup failed. Try again.";
/// The server's state of the install cannot be read.
pub const UNREAD: &str = "Could not read Codex setup status. Reconnect and try again.";

/// `readCodexSetupMode`: only `"managed"` is managed.
#[must_use]
pub fn is_managed(entry: &Map<String, Value>) -> bool {
    entry
        .get("config")
        .and_then(|config| config["setupMode"].as_str())
        == Some("managed")
}

/// The entry with the other way of having Codex. It is switched on by it.
#[must_use]
pub fn with_mode(entry: &Map<String, Value>, managed: bool) -> Map<String, Value> {
    let mut config = match entry.get("config") {
        Some(Value::Object(config)) => config.clone(),
        _ => Map::new(),
    };
    config.insert("enabled".to_owned(), true.into());
    let mode = if managed { "managed" } else { "existing" };
    config.insert("setupMode".to_owned(), mode.into());
    let mut entry = entry.clone();
    entry.insert("enabled".to_owned(), true.into());
    entry.insert("config".to_owned(), Value::Object(config));
    entry
}

/// The name an added ChatGPT account gets.
#[must_use]
pub fn account_name(typed: &str) -> String {
    format!("ChatGPT - {}", typed.trim())
}

/// A new Codex instance for another ChatGPT account.
#[must_use]
pub fn account_entry(typed: &str) -> Map<String, Value> {
    let entry = json!({
        "driver": "codex",
        "displayName": account_name(typed),
        "enabled": true,
        "config": {"enabled": true, "setupMode": "managed"},
    });
    match entry {
        Value::Object(entry) => entry,
        _ => Map::new(),
    }
}

/// `usesChatGptSharing` of the server's snapshot of this instance: the account is connected.
#[must_use]
pub fn connected(provider: &Value) -> bool {
    provider["auth"]["status"] == "authenticated" && provider["auth"]["subscriptionSharing"] == true
}

/// The server's state of one instance's install.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Install {
    pub phase: String,
    pub operation: Option<String>,
    pub downloaded: u64,
    pub total: Option<u64>,
    /// The newest version the server knows of.
    pub version: Option<String>,
    pub installed: Option<String>,
    pub path: Option<String>,
    /// `"local"` is a Codex of the server's machine, which the server does not update.
    pub source: Option<String>,
    pub message: Option<String>,
    /// The server downloaded this runtime and can take it away.
    pub can_remove: bool,
}

impl Install {
    #[must_use]
    pub fn read(state: &Value) -> Self {
        let text = |name: &str| state[name].as_str().map(str::to_owned);
        Self {
            phase: text("phase").unwrap_or_default(),
            operation: text("operationId"),
            downloaded: state["downloadedBytes"].as_u64().unwrap_or_default(),
            total: state["totalBytes"].as_u64(),
            version: text("version"),
            installed: text("installedVersion"),
            path: text("executablePath"),
            source: text("source"),
            message: text("message"),
            can_remove: state["canRemove"] == true,
        }
    }

    /// Whether an install runs now.
    #[must_use]
    pub fn active(&self) -> bool {
        matches!(
            self.phase.as_str(),
            "downloading" | "extracting" | "verifying"
        )
    }

    #[must_use]
    pub fn update_available(&self) -> bool {
        self.installed.is_some()
            && self.source.as_deref() != Some("local")
            && self.version.is_some()
            && self.version != self.installed
    }

    /// Whether signing in has to install first.
    #[must_use]
    pub fn needed(&self) -> bool {
        self.installed.is_none() || self.update_available()
    }

    /// What the running install is doing; none when none runs.
    #[must_use]
    pub fn progress_words(&self) -> Option<String> {
        match self.phase.as_str() {
            "downloading" => Some(match self.total {
                None => format!("Downloading {} MB.", megabytes(self.downloaded)),
                Some(total) => format!(
                    "Downloading {} of {} MB.",
                    megabytes(self.downloaded),
                    megabytes(total)
                ),
            }),
            "extracting" => Some("Installing Codex.".to_owned()),
            "verifying" => Some("Checking Codex.".to_owned()),
            _ => None,
        }
    }
}

/// Bytes as `Intl.NumberFormat("en-US")` writes their millions with one decimal: halves go up.
fn megabytes(bytes: u64) -> String {
    let tenths = bytes.saturating_add(50_000) / 100_000;
    let whole = (tenths / 10).to_string();
    let mut grouped = String::new();
    for (place, digit) in whole.chars().enumerate() {
        if place > 0 && (whole.len() - place).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    format!("{grouped}.{}", tenths % 10)
}

/// `settleProviderInstall`: whether the install that started with `started` ended well; none
/// while it runs or nothing is known of it.
#[must_use]
pub fn settle(started: &Install, current: Option<&Install>) -> Option<bool> {
    let state = if started.active() {
        current.filter(|state| state.operation == started.operation)?
    } else {
        started
    };
    if state.active() {
        return None;
    }
    Some(state.phase != "failed" && state.phase != "cancelled" && state.installed.is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    const UPSTREAM: &str = include_str!("../tests/upstream/expected/codex_setup.json");

    fn expected() -> Value {
        serde_json::from_str(UPSTREAM).expect("upstream's answers")
    }

    fn entry(value: &Value) -> Map<String, Value> {
        value.as_object().cloned().unwrap_or_default()
    }

    #[test]
    fn the_way_of_having_codex_is_read_and_written_as_upstream_does() {
        let expected = expected();
        for case in expected["modes"].as_array().expect("cases") {
            let given = entry(&case["entry"]);
            assert_eq!(is_managed(&given), case["mode"] == "managed", "{case}");
            for (managed, name) in [(true, "managed"), (false, "existing")] {
                assert_eq!(
                    Value::Object(with_mode(&given, managed)),
                    case[name],
                    "{case}"
                );
            }
        }
    }

    #[test]
    fn a_new_account_and_its_connection_are_as_upstream_has_them() {
        let expected = expected();
        for case in expected["accounts"].as_array().expect("cases") {
            let typed = case["typed"].as_str().expect("a name");
            assert_eq!(Value::Object(account_entry(typed)), case["entry"]);
        }
        for case in expected["connected"].as_array().expect("cases") {
            assert_eq!(
                connected(&case["provider"]),
                case["connected"] == true,
                "{case}"
            );
        }
    }

    #[test]
    fn an_install_is_told_as_upstream_tells_it() {
        let expected = expected();
        for case in expected["installs"].as_array().expect("cases") {
            let install = Install::read(&case["state"]);
            assert_eq!(install.active(), case["active"] == true, "{case}");
            assert_eq!(install.update_available(), case["update"] == true, "{case}");
            assert_eq!(
                install.progress_words().as_deref(),
                case["words"].as_str(),
                "{case}"
            );
        }
    }

    #[test]
    fn an_install_ends_as_upstream_says_it_does() {
        let expected = expected();
        for case in expected["settles"].as_array().expect("cases") {
            let started = Install::read(&case["started"]);
            let current = case["current"]
                .is_object()
                .then(|| Install::read(&case["current"]));
            assert_eq!(
                settle(&started, current.as_ref()),
                case["ready"].as_bool(),
                "{case}"
            );
        }
    }
}

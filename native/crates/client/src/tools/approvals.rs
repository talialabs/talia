//! The tools of talia's that Codex was told to always allow, and taking that back.

use serde_json::{Value, json};

use super::update;
use crate::client::Call;

/// One tool Codex may call without asking, in one project, with one provider.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Approval {
    pub project: String,
    pub instance: String,
    pub tool: String,
    /// Which of the two servers of talia's has the tool.
    pub server: String,
    /// The entry as the settings have it, which is what takes it back.
    heard: Value,
}

#[must_use]
pub fn approvals(settings: &Value) -> Vec<Approval> {
    let list = settings["codexMcpToolApprovals"].as_array();
    list.into_iter()
        .flatten()
        .filter_map(|one| {
            let field = |name: &str| one[name].as_str().map(str::to_owned);
            Some(Approval {
                project: field("projectId")?,
                instance: field("instanceId")?,
                tool: field("tool")?,
                server: field("server")?,
                heard: one.clone(),
            })
        })
        .collect()
}

/// The name of a provider as the row says it.
#[must_use]
pub fn provider_name(settings: &Value, instance: &str) -> String {
    let named = settings["providerInstances"][instance]["displayName"].as_str();
    let other = if instance == "codex" {
        "Codex"
    } else {
        instance
    };
    named.unwrap_or(other).to_owned()
}

/// "Revoke" of one, "Reset all" of every one.
#[must_use]
pub fn revoke(approvals: &[Approval]) -> Call {
    let heard: Vec<&Value> = approvals.iter().map(|one| &one.heard).collect();
    update(json!({ "revokeCodexMcpToolApprovals": heard }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings() -> Value {
        json!({
            "codexMcpToolApprovals": [
                {"projectId": "p1", "instanceId": "codex", "server": "t3-code", "tool": "one"},
                {"projectId": "p2", "instanceId": "codex_work", "server": "t3-code-direct",
                    "tool": "two"},
                {"projectId": "p3", "instanceId": "codex"},
            ],
            "providerInstances": {"codex_work": {"driver": "codex", "displayName": "Work"}},
        })
    }

    #[test]
    fn approvals_are_read() {
        let read = approvals(&settings());
        let tools: Vec<&str> = read.iter().map(|one| one.tool.as_str()).collect();
        assert_eq!(tools, ["one", "two"]);
        assert_eq!(read[1].project, "p2");
        assert_eq!(read[1].instance, "codex_work");
        assert!(approvals(&json!({})).is_empty());
    }

    #[test]
    fn a_provider_is_called_by_its_name() {
        let settings = settings();
        assert_eq!(provider_name(&settings, "codex"), "Codex");
        assert_eq!(provider_name(&settings, "codex_work"), "Work");
        assert_eq!(provider_name(&settings, "codex_other"), "codex_other");
    }

    #[test]
    fn revoking_sends_the_entries_as_heard() {
        let settings = settings();
        let call = revoke(&approvals(&settings)[1..]);
        assert_eq!(call.method, "server.updateSettings");
        assert_eq!(
            call.payload,
            json!({"patch": {"revokeCodexMcpToolApprovals": [
                {"projectId": "p2", "instanceId": "codex_work", "server": "t3-code-direct",
                    "tool": "two"},
            ]}})
        );
    }
}

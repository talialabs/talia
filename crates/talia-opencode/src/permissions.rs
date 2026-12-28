//! What a session may do without asking. OpenCode has no sandbox of its own,
//! so the runtime mode becomes permission rules (`openCodePermissionRules`,
//! `adapter.ts`).

use std::path::Path;

use serde_json::{Value, json};
use talia_contracts::ProviderApprovalDecision;
use talia_provider::RuntimePolicy;

const ALWAYS_ALLOWED: [&str; 8] = [
    "question",
    "read",
    "glob",
    "grep",
    "lsp",
    "todowrite",
    "task",
    "skill",
];

const RESTRICTED: [&str; 7] = [
    "bash",
    "edit",
    "webfetch",
    "websearch",
    "codesearch",
    "external_directory",
    "doom_loop",
];

fn rule(permission: &str, pattern: &str, action: &str) -> Value {
    json!({"permission": permission, "pattern": pattern, "action": action})
}

fn text<'a>(value: Option<&'a Value>, key: &str) -> Option<&'a str> {
    value?
        .get(key)?
        .as_str()
        .filter(|text| !talia_prims::js::trim(text).is_empty())
}

/// The folder of the attachments as a rule names it. A glob character in it
/// would allow other folders, so it is left out then.
pub(crate) fn attachments_pattern(folder: &Path) -> Option<String> {
    let folder = folder.to_str()?;
    let folder = folder.strip_suffix('/').unwrap_or(folder);
    (folder.starts_with('/') && !folder.contains(['*', '?'])).then(|| format!("{folder}/*"))
}

/// The rules of a session: those of the policy, that it may read the
/// `attachments` its messages name, and then what the user switched off. The
/// last matching rule wins.
#[must_use]
pub fn rules(
    policy: &RuntimePolicy,
    attachments: Option<&Path>,
    disabled_skills: &[String],
) -> Vec<Value> {
    let mut rules = runtime_rules(policy);
    // Only a session that would ask: one that may not is left as it is.
    let outside = rules
        .iter()
        .rev()
        .find(|it| it["permission"] == "external_directory" && it["pattern"] == "*");
    if outside.is_some_and(|it| it["action"] == "ask")
        && let Some(pattern) = attachments.and_then(attachments_pattern)
    {
        rules.push(rule("external_directory", &pattern, "allow"));
        // Where edits need no question, the folder's still do. OpenCode names
        // an edited file from the project's folder, or without one from `/`.
        if rules
            .iter()
            .any(|it| it["permission"] == "edit" && it["action"] == "allow")
        {
            let name = pattern.rsplit('/').nth(1).unwrap_or_default();
            rules.push(rule("edit", &format!("../*{name}/*"), "ask"));
            rules.push(rule("edit", &format!("*{}", &pattern[1..]), "ask"));
        }
    }
    rules.extend(
        disabled_skills
            .iter()
            .map(|name| rule("skill", name, "deny")),
    );
    rules
}

fn runtime_rules(policy: &RuntimePolicy) -> Vec<Value> {
    let sandbox = policy.sandbox_policy.as_ref();
    let sandbox_type = text(sandbox, "type");
    let approval = policy.approval_policy.as_ref();
    let named = approval
        .and_then(Value::as_str)
        .filter(|text| !talia_prims::js::trim(text).is_empty());
    let mode = serde_json::to_value(policy.runtime_mode).unwrap_or_default();
    let full = mode == "full-access";
    let asks = match named {
        Some(named) => named != "never",
        None => approval.is_some_and(|value| value.is_object() || value.is_array()) || !full,
    };
    let implicit_full = sandbox_type.is_none() && full;
    if !asks
        && (matches!(sandbox_type, Some("externalSandbox" | "dangerFullAccess")) || implicit_full)
    {
        return vec![
            rule("*", "*", "allow"),
            rule("external_directory", "*", "allow"),
        ];
    }

    let mut rules = vec![rule("*", "*", "deny")];
    rules.extend(RESTRICTED.map(|permission| rule(permission, "*", "deny")));
    if asks {
        rules.push(rule("*", "*", "ask"));
        rules.extend(RESTRICTED.map(|permission| rule(permission, "*", "ask")));
    }
    rules.extend(ALWAYS_ALLOWED.map(|permission| rule(permission, "*", "allow")));
    let secret = if asks { "ask" } else { "deny" };
    rules.push(rule("read", "*.env", secret));
    rules.push(rule("read", "*.env.*", secret));
    rules.push(rule("read", "*.env.example", "allow"));
    let workspace_write = !asks && sandbox_type == Some("workspaceWrite");
    if mode == "auto-accept-edits" || workspace_write {
        rules.push(rule("edit", "*", "allow"));
    }
    if !asks && sandbox.and_then(|it| it.get("networkAccess")) == Some(&Value::Bool(true)) {
        for permission in ["webfetch", "websearch", "codesearch"] {
            rules.push(rule(permission, "*", "allow"));
        }
    }
    if !asks && sandbox_type == Some("readOnly") {
        let access = sandbox.and_then(|it| it.get("access"));
        if text(access, "type") == Some("fullAccess") {
            rules.push(rule("external_directory", "*", "allow"));
        }
    }
    let folder = |root: &str| format!("{}/*", root.strip_suffix('/').unwrap_or(root));
    if workspace_write
        && let Some(roots) = sandbox
            .and_then(|it| it.get("writableRoots"))
            .and_then(Value::as_array)
    {
        for root in roots.iter().filter_map(Value::as_str) {
            if !talia_prims::js::trim(root).is_empty() {
                rules.push(rule("external_directory", &folder(root), "allow"));
            }
        }
    }
    let extra = policy
        .workspace
        .as_ref()
        .map(|it| it.extra_roots.as_slice());
    for root in extra.unwrap_or_default() {
        // A glob character in the path would allow sibling folders.
        if !root.contains(['*', '?']) {
            rules.push(rule("external_directory", &folder(root), "allow"));
        }
    }
    rules
}

/// In a subagent's session: what follows it is the subagent's own.
fn child_marker() -> Value {
    rule("t3code/child-rules", "*", "ask")
}

fn same(a: &Value, b: &Value) -> bool {
    ["permission", "pattern", "action"]
        .iter()
        .all(|key| a[key] == b[key])
}

/// The denies of any policy below full access. In a subagent's session that
/// talia did not write they came from its parent.
pub(crate) fn policy_denies() -> Vec<Value> {
    std::iter::once("*")
        .chain(RESTRICTED)
        .map(|permission| rule(permission, "*", "deny"))
        .collect()
}

/// The rules of a subagent's session (`openCodeChildPermissionRules`): the
/// parent's as they are, and of its own only what it denies, as anything else
/// could widen them. `previous` are rules of the parent that a session without
/// the marker already holds.
#[must_use]
pub(crate) fn child_rules(parent: &[Value], child: &[Value], previous: &[Value]) -> Vec<Value> {
    let marker = child_marker();
    let at = child.iter().rposition(|it| same(it, &marker));
    let inherited: Vec<&Value> = parent
        .iter()
        .filter(|it| it["permission"] == "external_directory" || it["action"] == "deny")
        .chain(previous.iter().filter(|_| at.is_none()))
        .collect();
    let own = child[at.map_or(0, |at| at + 1)..].iter().filter(|rule| {
        rule["action"] == "deny" && !inherited.iter().any(|known| same(known, rule))
    });
    parent
        .iter()
        .cloned()
        .chain([marker])
        .chain(own.cloned())
        .collect()
}

/// Whether a session already ends with `rules`: a server may add what it is
/// given to what it has.
pub(crate) fn written(current: &[Value], rules: &[Value]) -> bool {
    current.len() >= rules.len()
        && current[current.len() - rules.len()..]
            .iter()
            .zip(rules)
            .all(|(a, b)| same(a, b))
}

/// What kind of approval a permission of OpenCode asks for
/// (`openCodePermissionRequestKind`).
#[must_use]
pub fn request_kind(permission: &str, tool: Option<&str>) -> &'static str {
    let permission = talia_prims::js::to_lower_case(permission);
    let tool = talia_prims::js::to_lower_case(tool.unwrap_or(""));
    let edits = ["edit", "write", "patch", "apply_patch"];
    if edits.contains(&permission.as_str()) || edits.contains(&tool.as_str()) {
        return "file-change";
    }
    let reads = ["read", "glob", "grep", "lsp", "external_directory"];
    if reads.contains(&permission.as_str())
        || tool == "read"
        || ["glob", "grep", "search"]
            .iter()
            .any(|it| tool.contains(it))
    {
        return "file-read";
    }
    "command"
}

/// What OpenCode is told (`toOpenCodePermissionReply`). OpenCode 1.x keeps an
/// "always" reply for every session of the project, so only the decision that
/// says so sends it.
#[must_use]
pub fn reply(decision: ProviderApprovalDecision) -> &'static str {
    match decision {
        ProviderApprovalDecision::Accept | ProviderApprovalDecision::AcceptForSession => "once",
        ProviderApprovalDecision::AcceptAlways => "always",
        ProviderApprovalDecision::Decline | ProviderApprovalDecision::Cancel => "reject",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn policy(mode: &str) -> RuntimePolicy {
        RuntimePolicy {
            runtime_mode: serde_json::from_value(json!(mode)).unwrap(),
            interaction_mode: serde_json::from_value(json!("default")).unwrap(),
            cwd: Some("/work".to_owned()),
            approval_policy: None,
            sandbox_policy: None,
            max_runtime_mode: None,
            workspace: None,
            environment: Default::default(),
        }
    }

    /// What `rules` add for the folder of the attachments.
    fn added(policy: &RuntimePolicy, folder: &str) -> Vec<Value> {
        let without = rules(policy, None, &[]);
        let with = rules(policy, Some(Path::new(folder)), &[]);
        assert_eq!(with[..without.len()], without);
        with[without.len()..].to_vec()
    }

    #[test]
    fn the_attachments_are_read_without_a_question() {
        let folder = "/state/attachments";
        let read = rule("external_directory", "/state/attachments/*", "allow");
        assert_eq!(
            added(&policy("approval-required"), folder),
            std::slice::from_ref(&read)
        );
        // Changing one is still asked for.
        assert_eq!(
            added(&policy("auto-accept-edits"), folder),
            [
                read,
                rule("edit", "../*attachments/*", "ask"),
                rule("edit", "*state/attachments/*", "ask"),
            ]
        );
        assert!(added(&policy("full-access"), folder).is_empty());
        assert!(added(&policy("approval-required"), "/st*te/attachments").is_empty());
        let never = RuntimePolicy {
            approval_policy: Some(json!("never")),
            sandbox_policy: Some(json!({"type": "readOnly"})),
            ..policy("approval-required")
        };
        assert!(added(&never, folder).is_empty());
    }

    #[test]
    fn a_subagent_is_given_what_upstream_gives_it() {
        let cases: Vec<Value> =
            serde_json::from_str(include_str!("../tests/fixtures/rules.json")).unwrap();
        assert!(!cases.is_empty());
        for case in cases {
            let list = |key: &str| case[key].as_array().unwrap().clone();
            let rules = child_rules(&list("parent"), &list("child"), &list("previous"));
            assert_eq!(Value::Array(rules), case["rules"], "{case}");
        }
    }
}

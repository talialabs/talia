//! What an OpenCode 2 session may do without asking, how its questions read and
//! how a model is named to it (`sessionRules`, `formQuestions`, `modelRef` of
//! `v2/adapter.ts`).

use std::path::Path;

use serde_json::{Map, Value, json};
use sha2::{Digest as _, Sha256};
use talia_model::{ModelSelection, ProviderInteractionMode, RuntimeMode};
use talia_prims::js;
use talia_provider::RuntimePolicy;

use crate::catalog::DEFAULT_VARIANT;
use crate::permissions::attachments_pattern;
use crate::session::{option_of, parse_model};

/// The name talia's own server has for a thread, one per thread because OpenCode
/// shares registrations among the sessions of a folder.
pub(crate) fn mcp_server_name(thread: &str) -> String {
    let digest = Sha256::digest(thread.as_bytes());
    let hex: String = digest.iter().take(8).map(|b| format!("{b:02x}")).collect();
    format!("{}-{hex}", talia_provider::MCP_SERVER)
}

/// The tools of [`mcp_server_name`], of any thread.
const OF_ANY_THREAD: &str = "talia-????????????????_*";

fn rule(action: &str, resource: &str, effect: &str) -> Value {
    json!({ "action": action, "resource": resource, "effect": effect })
}

/// `sessionRules`: the last matching rule wins. `grants` are what the user
/// allowed for the rest of the session, `attachments` the folder whose files
/// the messages name.
#[expect(clippy::too_many_arguments, reason = "each is a list of its own")]
pub(crate) fn session_rules(
    policy: &RuntimePolicy,
    attachments: Option<&Path>,
    paths: &[Value],
    grants: &[Value],
    server: &str,
    user: &[String],
    stale: &[String],
    disabled_skills: &[String],
) -> Vec<Value> {
    let full = policy.runtime_mode == RuntimeMode::FullAccess;
    let mut rules = if full {
        vec![rule("*", "*", "allow")]
    } else {
        let edit = match policy.runtime_mode {
            RuntimeMode::AutoAcceptEdits => "allow",
            _ => "ask",
        };
        let mut rules = vec![
            rule("shell", "*", "ask"),
            rule("edit", "*", edit),
            rule("external_directory", "*", "ask"),
        ];
        let roots = policy.workspace.iter().flat_map(|it| &it.extra_roots);
        // A glob character would allow sibling folders.
        for root in roots.filter(|root| !root.contains(['*', '?'])) {
            let root = root.strip_suffix('/').unwrap_or(root);
            rules.push(rule("external_directory", &format!("{root}/*"), "allow"));
        }
        rules
    };
    if !full {
        rules.extend_from_slice(grants);
        if let Some(pattern) = attachments.and_then(attachments_pattern) {
            // After an allowed shell command the folder is asked for again: a
            // command that runs in it would need no question at all.
            if !grants.iter().any(|it| it["action"] == "shell") {
                rules.push(rule("external_directory", &pattern, "allow"));
            }
            // Read, not changed, even where edits need no question.
            rules.push(rule("edit", &pattern, "ask"));
        }
    }
    if policy.interaction_mode == ProviderInteractionMode::Plan {
        rules.push(rule("edit", "*", "deny"));
    }
    rules.extend_from_slice(paths);
    // The servers of the folder's other threads, as an older version named them
    // and as they are named now. Not `talia-*`, which a server of the person's
    // own may be called.
    rules.push(rule("t3-code-*", "*", "deny"));
    rules.push(rule(OF_ANY_THREAD, "*", "deny"));
    rules.push(rule(&format!("{server}_*"), "*", "allow"));
    rules.push(rule("t3u-*", "*", "deny"));
    // Only what the settings give the thread is allowed, so that one which
    // could not be removed stays denied. A name may hold `_`: `docs_*` also
    // matches the tools of `docs_wiki`, so the longer pattern goes last.
    let mut own: Vec<(&String, &str)> = user
        .iter()
        .map(|name| (name, "allow"))
        .chain(stale.iter().map(|name| (name, "deny")))
        .collect();
    own.sort_by_key(|(name, _)| name.encode_utf16().count());
    rules.extend(
        own.into_iter()
            .map(|(name, effect)| rule(&format!("{name}_*"), "*", effect)),
    );
    // Skills the user switched off follow every allow, saved grants too.
    rules.extend(
        disabled_skills
            .iter()
            .map(|name| rule("skill", name, "deny")),
    );
    rules
}

/// Whether an approval that OpenCode saved itself may answer for an edit or a
/// command: it does so over an "ask" of the session, wherever that stands.
pub(crate) fn saved_for_changes(saved: &[Value]) -> bool {
    saved.iter().any(|it| {
        it["action"]
            .as_str()
            .is_none_or(|action| matches!(action, "edit" | "shell") || action.contains(['*', '?']))
    })
}

/// `agentPaths`, of several agents and each path once.
pub(crate) fn agent_paths(agents: &[Value], wanted: &[&str]) -> Vec<Value> {
    let mut paths: Vec<Value> = Vec::new();
    for name in wanted {
        let agent = agents.iter().find(|agent| agent["id"] == *name);
        let rules = agent.and_then(|agent| agent["permissions"].as_array());
        for entry in rules.into_iter().flatten() {
            let action = entry["action"].as_str();
            if entry["effect"] != "allow"
                || entry["resource"] == "*"
                || !matches!(action, Some("edit" | "external_directory"))
            {
                continue;
            }
            let same = |known: &Value| {
                known["action"] == entry["action"] && known["resource"] == entry["resource"]
            };
            match paths.iter_mut().find(|known| same(known)) {
                Some(known) => *known = entry.clone(),
                None => paths.push(entry.clone()),
            }
        }
    }
    paths
}

fn filled(value: &Value) -> Option<&str> {
    let text = js::trim(value.as_str()?);
    (!text.is_empty()).then_some(text)
}

/// `formQuestions`: the questions of a form, or what of it cannot be shown.
pub(crate) fn form_questions(form: &Value) -> Result<Vec<Value>, String> {
    let fields = form["fields"].as_array().map_or(&[][..], Vec::as_slice);
    let mut questions = Vec::new();
    for (index, field) in fields.iter().enumerate() {
        let kind = field["type"].as_str().unwrap_or_default();
        if kind == "external" {
            return Err("a link to open".to_owned());
        }
        if kind != "string" && kind != "multiselect" {
            return Err(format!("a {kind} value"));
        }
        if field["hidden"] == true {
            return Err("a hidden field".to_owned());
        }
        if field["when"]
            .as_array()
            .is_some_and(|when| !when.is_empty())
        {
            return Err("a field that depends on another".to_owned());
        }
        let header = filled(&field["title"])
            .map_or_else(|| format!("Question {}", index + 1), str::to_owned);
        let multiple = kind == "multiselect";
        let least = field["minItems"].as_u64().filter(|_| multiple).unwrap_or(0);
        let options: Vec<Value> = field["options"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|option| {
                let label = filled(&option["label"])
                    .or_else(|| filled(&option["value"]))
                    .unwrap_or("Option");
                let description = filled(&option["description"]).unwrap_or(label);
                json!({ "label": label, "description": description, "value": option["value"] })
            })
            .collect();
        let custom = field["custom"] == true || options.is_empty();
        let mut question = json!({
            "id": field["key"],
            "header": header,
            "question": filled(&field["description"]).unwrap_or(&header),
            "options": options,
            "multiSelect": multiple,
            "allowCustomAnswer": custom,
        });
        if field["required"] == true || least > 0 {
            question["required"] = true.into();
        }
        if least > 1 {
            question["minSelections"] = least.into();
        }
        questions.push(question);
    }
    Ok(questions)
}

/// `formAnswer`: the answers by field, as OpenCode takes them.
pub(crate) fn form_answer(form: &Value, answers: &Value) -> Value {
    let mut answer = Map::new();
    let fields = form["fields"].as_array().map_or(&[][..], Vec::as_slice);
    for field in fields {
        let Some(key) = field["key"].as_str() else {
            continue;
        };
        let raw = &answers[key];
        let listed = raw.as_array();
        let values: Vec<&str> = listed
            .map_or_else(|| vec![raw], |all| all.iter().collect())
            .into_iter()
            .filter_map(Value::as_str)
            .filter(|value| !js::trim(value).is_empty())
            .collect();
        // An explicit empty list answers an optional multiselect with "none".
        if field["type"] == "multiselect" && (listed.is_some() || !values.is_empty()) {
            answer.insert(key.to_owned(), json!(values));
        } else if !values.is_empty() {
            answer.insert(key.to_owned(), values.join(", ").into());
        }
    }
    Value::Object(answer)
}

/// `modelRef`: `None` when the model is not named `provider/model`. A variant
/// the listed model does not have is left out.
pub(crate) fn model_ref(selection: &ModelSelection, listed: Option<&[String]>) -> Option<Value> {
    let model = selection.model.to_string();
    let (provider, id) = parse_model(&model)?;
    let mut out = json!({ "providerID": provider, "id": id });
    let variant = option_of(selection, "variant").filter(|it| it != DEFAULT_VARIANT);
    if let Some(variant) = variant
        && listed.is_none_or(|listed| listed.contains(&variant))
    {
        out["variant"] = variant.into();
    }
    Some(out)
}

/// `sameModel`: OpenCode reports no variant as "default".
pub(crate) fn same_model(left: &Value, right: &Value) -> bool {
    let variant = |model: &Value| model["variant"].as_str().unwrap_or("default").to_owned();
    left["providerID"] == right["providerID"]
        && left["id"] == right["id"]
        && variant(left) == variant(right)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(mode: &str, plan: bool, attachments: Option<&Path>, grants: &[Value]) -> Vec<Value> {
        let policy = RuntimePolicy {
            runtime_mode: serde_json::from_value(json!(mode)).unwrap(),
            interaction_mode: serde_json::from_value(json!(if plan { "plan" } else { "default" }))
                .unwrap(),
            cwd: Some("/work".to_owned()),
            approval_policy: None,
            sandbox_policy: None,
            max_runtime_mode: None,
            workspace: None,
            environment: Default::default(),
        };
        session_rules(&policy, attachments, &[], grants, "talia-0", &[], &[], &[])
    }

    #[test]
    fn the_attachments_are_read_without_a_question() {
        let folder = Some(Path::new("/state/attachments"));
        let read = rule("external_directory", "/state/attachments/*", "allow");
        let edit = rule("edit", "/state/attachments/*", "ask");
        let edits = [rule("edit", "*", "allow")];
        for mode in ["approval-required", "auto-accept-edits"] {
            let asks = rules(mode, false, folder, &[]);
            assert_eq!(asks[2], rule("external_directory", "*", "ask"));
            assert_eq!(asks[3..5], [read.clone(), edit.clone()]);
            // Changing one is still asked for when every edit is allowed, and
            // refused in plan mode.
            let allowed = rules(mode, true, folder, &edits);
            assert_eq!(allowed[3], edits[0]);
            assert_eq!(allowed[4..6], [read.clone(), edit.clone()]);
            assert_eq!(allowed[6], rule("edit", "*", "deny"));
            // A command that is allowed could run in the folder.
            let shell = [rule("shell", "rm *", "allow")];
            let commands = rules(mode, false, folder, &shell);
            assert!(!commands.contains(&read) && commands.contains(&edit));
            assert!(!rules(mode, false, None, &[]).contains(&read));
            let glob = Some(Path::new("/st?te/attachments"));
            assert_eq!(rules(mode, false, glob, &[]), rules(mode, false, None, &[]));
        }
        assert_eq!(
            rules("full-access", false, folder, &[]),
            rules("full-access", false, None, &[])
        );
    }
}

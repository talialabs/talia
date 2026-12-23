//! Approvals, answers and permissions, compared with what upstream's helpers
//! say (`tests/fixtures/requests.json`, written by `tests/oracle/requests.mjs`).

use std::collections::BTreeMap;

use serde_json::{Value, json};
use talia_model::{ProviderApprovalDecision, ProviderInteractionMode, RuntimeMode};
use talia_provider::{RuntimePolicy, Workspace};

use crate::{approvals, elicitation, params};

fn fixture() -> Value {
    serde_json::from_str(include_str!("../tests/fixtures/requests.json")).unwrap()
}

fn compare(cases: &Value, of: impl Fn(&Value) -> Value) {
    let cases = cases.as_array().unwrap();
    assert!(!cases.is_empty());
    for case in cases {
        assert_eq!(of(&case["input"]), case["output"], "{}", case["input"]);
    }
}

#[test]
fn approvals_say_what_upstream_says() {
    let fixture = fixture();
    compare(&fixture["commands"], |it| {
        json!(approvals::command_prompt(it))
    });
    compare(&fixture["changes"], |it| {
        json!(approvals::change_prompt(it, &it["fileChanges"]))
    });
    compare(&fixture["permissions"], |it| {
        json!({
            "kind": approvals::permissions_kind(it),
            "prompt": approvals::permissions_prompt(it),
        })
    });
}

/// A newer Codex can ask for more than the card names, which is then not
/// granted.
#[test]
fn only_known_permissions_are_asked_for_and_granted() {
    let fixture = fixture();
    compare(&fixture["asked"], |it| {
        json!(approvals::known_permissions(it))
    });
}

#[test]
fn answers_reach_codex_as_upstream_sends_them() {
    let fixture = fixture();
    compare(&fixture["decisions"], |it| {
        let decision: ProviderApprovalDecision =
            serde_json::from_value(it["decision"].clone()).unwrap();
        approvals::permissions_answer(decision, &it["permissions"])
    });
    let questions = fixture["questions"].as_array().unwrap();
    compare(&fixture["answers"], |it| approvals::answers(it, questions));
}

/// Codex protects `.git` only at the top of a root it is named.
#[test]
fn a_folder_inside_another_root_is_a_root_of_its_own() {
    let policy = RuntimePolicy {
        runtime_mode: RuntimeMode::AutoAcceptEdits,
        interaction_mode: ProviderInteractionMode::Default,
        cwd: None,
        approval_policy: None,
        sandbox_policy: None,
        max_runtime_mode: None,
        workspace: Some(Workspace {
            folders: Vec::new(),
            extra_roots: vec!["/a".to_owned()],
            nested_roots: vec!["/a/b".to_owned()],
        }),
        environment: BTreeMap::new(),
    };
    let sandbox = params::permissions(&policy).sandbox;
    assert_eq!(sandbox["writableRoots"], json!(["/a", "/a/b"]));
}

#[test]
fn runtime_modes_become_upstreams_permissions() {
    compare(&fixture()["policies"], |it| {
        let roots = it.pointer("/workspace/extraRoots");
        let policy = RuntimePolicy {
            runtime_mode: serde_json::from_value(it["runtimeMode"].clone()).unwrap(),
            interaction_mode: ProviderInteractionMode::Default,
            cwd: None,
            approval_policy: it.get("approvalPolicy").cloned(),
            sandbox_policy: it.get("sandboxPolicy").cloned(),
            max_runtime_mode: None,
            workspace: roots.map(|roots| Workspace {
                folders: Vec::new(),
                extra_roots: serde_json::from_value(roots.clone()).unwrap(),
                nested_roots: Vec::new(),
            }),
            environment: BTreeMap::new(),
        };
        let turn = params::permissions(&policy);
        json!({
            "turn": {
                "approvalPolicy": turn.approval_policy,
                "approvalsReviewer": turn.reviewer,
                "sandboxPolicy": turn.sandbox,
            },
            "load": params::load_permissions(&policy),
        })
    });
}

#[test]
fn a_model_without_a_choice_gets_upstreams_effort() {
    let fixture = fixture();
    let models = fixture["models"].as_array().unwrap();
    compare(&fixture["efforts"], |it| {
        let mut selection = it.clone();
        selection["instanceId"] = json!("codex");
        let selection = serde_json::from_value(selection).unwrap();
        json!(params::effort(models, &selection))
    });
}

#[test]
fn a_question_of_an_mcp_server_looks_and_ends_as_upstreams_does() {
    let cases = include_str!("../tests/fixtures/elicitation.json");
    compare(&serde_json::from_str(cases).unwrap(), |it| {
        let (app, options) = elicitation::describe(it);
        let decisions = [
            "accept",
            "acceptForSession",
            "acceptAlways",
            "decline",
            "cancel",
        ];
        let answers = decisions.map(|decision| {
            elicitation::response(it, serde_json::from_value(json!(decision)).unwrap())
        });
        json!({
            "appName": app,
            "options": options,
            "tool": elicitation::lasting_tool(it),
            "answers": answers,
        })
    });
}

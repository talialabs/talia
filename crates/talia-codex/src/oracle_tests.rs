//! Approvals, answers and permissions, compared with what upstream's helpers
//! say (`tests/fixtures/requests.json`, written by `tests/oracle/requests.mjs`).

use std::collections::BTreeMap;

use serde_json::{Value, json};
use talia_model::{ProviderApprovalDecision, ProviderInteractionMode};
use talia_provider::{RuntimePolicy, Workspace};

use crate::{approvals, params};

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

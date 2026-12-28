//! The texts an agent is told in its prompts, as upstream composes them
//! (`tests/oracle/instructions.mjs`).

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;
use talia_acp::prompt::{Harness, Instructions, runtime_instructions};
use talia_model::{ProviderInteractionMode, RuntimeMode};
use talia_provider::{RuntimePolicy, Workspace, WorkspaceFolder};

fn cases(key: &str) -> Vec<Value> {
    let all: Value = serde_json::from_str(include_str!("../fixtures/instructions.json")).unwrap();
    all[key].as_array().unwrap().clone()
}

#[test]
fn a_prompt_is_wrapped_as_upstream_wraps_it() {
    for case in cases("prompts") {
        let state = &case["state"];
        let instructions = Instructions {
            plan: state["interactionMode"] == "plan",
            mcp: state["hasT3Mcp"] == true,
            device: state["hasDeviceTools"] == true,
            browser: state["hasBrowserTools"] == true,
            proxy: state["toolExposure"] == "deferred-proxy",
            missing: BTreeSet::new(),
        };
        let told = instructions.wrap("Do it");
        // talia's own sentences, which upstream has none of.
        let whose = format!(
            "{}\n\n{}\n\n",
            talia_agent_names::WHOSE_TOOLS,
            talia_agent_names::ASK_ANY
        );
        assert_eq!(told.contains(&whose), instructions.mcp, "{state}");
        assert_eq!(talia_agent_names::old_name(&told), None, "{state}");
        let upstreams = talia_agent_names::text(case["text"].as_str().unwrap());
        assert_eq!(told.replacen(&whose, "", 1), upstreams, "{state}");
    }
}

#[test]
fn the_runtime_is_described_as_upstream_describes_it() {
    for case in cases("runtime") {
        let input = &case["input"];
        let text = |value: &Value| value.as_str().unwrap().to_owned();
        let policy = input.get("runtimePolicy").map(|policy| RuntimePolicy {
            runtime_mode: RuntimeMode::FullAccess,
            interaction_mode: ProviderInteractionMode::Default,
            cwd: Some(text(&policy["cwd"])),
            approval_policy: None,
            sandbox_policy: None,
            max_runtime_mode: None,
            workspace: Some(Workspace {
                folders: vec![WorkspaceFolder {
                    name: text(&policy["workspace"]["folders"][0]["name"]),
                    path: text(&policy["workspace"]["folders"][0]["path"]),
                    is_git_repository: true,
                }],
                extra_roots: Vec::new(),
                nested_roots: Vec::new(),
            }),
            environment: BTreeMap::new(),
        });
        let told = runtime_instructions(Harness {
            name: &text(&input["harness"]),
            model: &text(&input["model"]),
            effort: input["reasoningEffort"].as_str(),
            feedback: &text(&input["agentFeedback"]),
            linking: input["pullRequestLinking"] != false,
            policy: policy.as_ref(),
        });
        let upstreams = talia_agent_names::text(case["text"].as_str().unwrap());
        assert_eq!(told, upstreams, "{input}");
    }
}

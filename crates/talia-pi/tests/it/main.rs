//! What upstream's own functions make of the same inputs
//! (`tests/oracle/regenerate.sh`). Sessions are compared by the parity scenario
//! `57-pi-thread`, against a scripted `pi`.

#![allow(clippy::unwrap_used)]

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::path::Path;

use serde_json::{Value, json};
use talia_pi::launch::{Env, Launch, build, resolve_launch_args};
use talia_pi::{commands, models, tool_items};
use talia_provider::{McpCapability, McpSession, McpTools, Secret};

fn rules() -> Value {
    serde_json::from_str(include_str!("../fixtures/rules.json")).unwrap()
}

fn cases<'a>(rules: &'a Value, name: &str) -> &'a [Value] {
    let cases = rules[name].as_array().unwrap();
    assert!(!cases.is_empty(), "{name}");
    cases
}

fn strings(value: &Value) -> Vec<String> {
    let list = value.as_array().into_iter().flatten();
    list.map(|it| it.as_str().unwrap().to_owned()).collect()
}

fn inherited() -> Env {
    [
        ("PATH", "/bin"),
        ("T3_MCP_URL", "old"),
        ("T3_MCP_BEARER_TOKEN", "old"),
        ("T3_MCP_BROWSER_TOOLS", "1"),
        ("T3_PI_MCP_EXTENSION_PATH", "old"),
    ]
    .into_iter()
    .map(|(name, value)| (OsString::from(name), OsString::from(value)))
    .collect()
}

fn shown((args, env): (Vec<String>, Env)) -> Value {
    let env: serde_json::Map<String, Value> = env
        .into_iter()
        .map(|(name, value)| {
            let value = value.into_string().unwrap();
            (name.into_string().unwrap(), value.into())
        })
        .collect();
    json!({ "args": args, "env": env })
}

#[test]
fn launch_arguments_are_read_as_upstream_reads_them() {
    let rules = rules();
    for case in cases(&rules, "launchArgs") {
        let input = case["input"].as_str().unwrap();
        let ours = match resolve_launch_args(input) {
            Ok(args) => json!({ "ok": true, "args": args }),
            Err(message) => json!({ "ok": false, "message": message }),
        };
        assert_eq!(ours, case["out"], "{input:?}");
    }
}

#[test]
fn pi_is_started_as_upstream_starts_it() {
    let rules = rules();
    let extension = Path::new("/x/pi-t3-mcp-extension.ts");
    for case in cases(&rules, "launches") {
        let input = &case["input"];
        let launch_args = strings(&input["launchArgs"]);
        let flag = |name: &str| input[name] == true;
        let disable_extensions = flag("disableExtensions");
        let launch = Launch {
            launch_args: &launch_args,
            extension: (!disable_extensions).then_some(extension),
            mcp: None,
            session_path: input["sessionPath"].as_str(),
            ephemeral: flag("ephemeral"),
            short_lived: flag("shortLived"),
            disable_extensions,
            disable_tools: flag("disableTools"),
            runtime_mode: input["runtimeMode"].as_str(),
        };
        assert_eq!(shown(build(&launch, &inherited())), case["out"], "{input}");
    }

    let session = McpSession {
        thread_id: serde_json::from_value(json!("thread-1")).unwrap(),
        instance_id: serde_json::from_value(json!("pi")).unwrap(),
        credential_id: "credential".to_owned(),
        endpoint: "http://127.0.0.1:1/mcp".to_owned(),
        authorization: Secret::new("Bearer secret".to_owned()),
        capabilities: BTreeSet::from([McpCapability::Preview]),
        subagent: false,
        project: None,
        missing_tools: BTreeSet::new(),
        tools: McpTools::default(),
    };
    let launch = Launch {
        extension: Some(extension),
        mcp: Some(&session),
        runtime_mode: Some("auto-accept-edits"),
        ..Launch::default()
    };
    assert_eq!(shown(build(&launch, &inherited())), rules["withMcp"]);
}

#[test]
fn models_offer_what_upstream_offers() {
    let rules = rules();
    for case in cases(&rules, "models") {
        let ours = models::capabilities(&case["model"], case["level"].as_str());
        assert_eq!(ours, case["out"], "{} {}", case["model"], case["level"]);
    }
}

#[test]
fn commands_and_skills_are_listed_as_upstream_lists_them() {
    let rules = rules();
    for case in cases(&rules, "commands") {
        let (slash_commands, skills) = commands::discovered(&case["input"]);
        let ours = json!({ "slashCommands": slash_commands, "skills": skills });
        assert_eq!(ours, case["out"], "{}", case["input"]);
    }
    for case in cases(&rules, "compact") {
        let input = case["input"].as_str().unwrap();
        let ours = match commands::parse_compact(input) {
            None => Value::Null,
            Some(None) => json!({}),
            Some(Some(instructions)) => json!({ "customInstructions": instructions }),
        };
        assert_eq!(ours, case["out"], "{input:?}");
    }
}

#[test]
fn a_tool_result_is_shown_as_upstream_shows_it() {
    let rules = rules();
    for case in cases(&rules, "toolOutputs") {
        let tool = case["tool"].as_str().unwrap();
        let ours = tool_items::output(&case["result"], tool).unwrap_or(Value::Null);
        assert_eq!(ours, case["out"], "{tool} {}", case["result"]);
    }
}

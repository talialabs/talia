//! What upstream's own functions make of the same inputs
//! (`tests/oracle/regenerate.sh`). Sessions are compared by the parity scenario
//! `57-pi-thread`, against a scripted `pi`.

#![allow(clippy::unwrap_used)]

mod closed;
mod process;
mod rollback;
#[cfg(target_os = "linux")]
mod scope;

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::path::Path;

use serde_json::{Value, json};
use talia_model::{ProviderTurn, Timestamp};
use talia_pi::history::{self, Listing};
use talia_pi::launch::{Env, Launch, build, resolve_launch_args};
use talia_pi::{ask, commands, models, tool_items};
use talia_provider::{McpCapability, McpSession, McpTools, Secret};

#[test]
fn session_trees_are_read_and_cut_as_upstream_does() {
    let cases: Vec<Value> = serde_json::from_str(include_str!("../fixtures/history.json")).unwrap();
    assert!(cases.len() > 100);
    let id = |value: &Value| value.as_str().map(str::to_owned);
    for case in &cases {
        let listing = Listing::from_data(&case["data"]);
        assert_eq!(listing.is_some(), case["listed"] == true, "{case}");
        let Some(listing) = listing else {
            continue;
        };

        let walk = &case["walk"];
        let found = listing.walk(id(&walk["from"]).as_deref(), id(&walk["stop"]).as_deref());
        let found = found.map_or(
            Value::Null,
            |walk| json!({ "users": walk.users, "reachedStop": walk.reached_stop }),
        );
        assert_eq!(found, walk["result"], "walk of {case}");

        let retained = &case["retained"];
        let target = retained["target"].as_str().unwrap();
        let ours = listing.retained(target, retained["completed"].as_i64());
        let ours = ours.map_or(Value::Null, |it| match it.fork {
            Some(fork) => json!({ "headId": it.head, "forkEntryId": fork }),
            None => json!({ "headId": it.head }),
        });
        assert_eq!(ours, retained["result"], "retained of {case}");

        if let Some(same) = case.get("same") {
            let other = Listing::from_data(&same["other"]).unwrap();
            let head = id(&same["head"]);
            let other_head = id(&same["otherHead"]);
            let ours = listing.same_history(head.as_deref(), &other, other_head.as_deref());
            assert_eq!(json!(ours), same["result"], "histories of {case}");
        }

        let cut = &case["boundary"];
        let turns: Vec<ProviderTurn> = serde_json::from_value(cut["turns"].clone()).unwrap();
        let target = cut["target"]
            .as_u64()
            .map(|at| &turns[usize::try_from(at).unwrap()]);
        let boundary = history::boundary(target, &turns, cut["file"].as_str());
        let kind = match &boundary {
            None => "nothing",
            Some(boundary) if boundary.entry.is_some() => "entry",
            Some(_) => "uncaptured",
        };
        assert_eq!(cut["type"], kind, "boundary of {case}");
        let Some(boundary) = boundary else {
            continue;
        };
        assert_eq!(cut["ordinal"], boundary.turn.ordinal, "{case}");
        assert_eq!(cut["entry"].as_str(), boundary.entry, "{case}");
        if boundary.entry.is_none() {
            let created = Timestamp::parse(cut["created"].as_str().unwrap()).unwrap();
            let found = boundary.uncaptured(&listing, created.epoch_millis());
            assert_eq!(
                cut["found"].as_str(),
                found.as_deref(),
                "uncaptured of {case}"
            );
        }
    }
}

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
fn tools_that_are_switched_off_by_an_old_name_stay_off() {
    let started = |args: &[&str]| {
        let args: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
        let launch = Launch {
            launch_args: &args,
            ..Launch::default()
        };
        let (args, _) = build(&launch, &inherited());
        args[2..].join(" ")
    };
    assert_eq!(
        started(&["--exclude-tools", "bash,mcp__t3-code__t3_thread_launch"]),
        "--exclude-tools bash,mcp__t3-code__t3_thread_launch,mcp__talia__thread_launch"
    );
    assert_eq!(
        started(&["-t=mcp__t3_code__t3_queue"]),
        "-t=mcp__t3_code__t3_queue,mcp__talia__thread_queue"
    );
    assert_eq!(
        started(&["-xt", "mcp__t3-code__*", "--name", "mcp__t3-code__*"]),
        "-xt mcp__t3-code__*,mcp__talia__* --name mcp__t3-code__*"
    );
    let all = "mcp__*,read,mcp__notes__t3_queue";
    assert_eq!(started(&["--tools", all]), format!("--tools {all}"));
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

#[test]
fn a_question_is_read_back_from_its_call_as_upstream_reads_it() {
    let rules = rules();
    for case in cases(&rules, "askUser") {
        let title = case["event"]["title"].as_str().unwrap();
        let found = ask::single_select("ui-1", title, &case["event"], [&case["args"]]);
        let found = found.map_or(Value::Null, |(question, custom)| {
            json!({
                "question": question,
                "customAnswerRoute": {
                    "optionLines": custom.options,
                    "sentinel": custom.sentinel,
                    "followUpTitlePrefix": custom.follow_up,
                },
            })
        });
        assert_eq!(found, case["out"], "{case}");
    }
}

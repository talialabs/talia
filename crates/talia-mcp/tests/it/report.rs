//! `talia_report`, which upstream does not have: every agent of this machine
//! has it until a person switches it off, and what it keeps holds no name this
//! server knows.

use serde_json::{Value, json};
use talia_mcp::{DEFINITIONS, OWN};
use talia_reports::{Folder, KINDS, PLACES};

use crate::support::fixture;
use crate::threads::{Stage, stage_of};

const TOOL: &str = "talia_report";
/// As agents know it.
const SHOWN: &str = "report_app_fault";

async fn staged() -> Stage {
    let mut recorded = fixture("wire/widget-tools.json");
    recorded["flagList"] = json!(null);
    stage_of(recorded, json!({})).await
}

async fn names(stage: &Stage, authorization: &str) -> Vec<String> {
    let listed = stage.world.ask_as(authorization, "tools/list", json!({}));
    let listed = stage.passing_time(listed).await;
    let tools = listed["result"]["tools"].as_array().unwrap().iter();
    tools
        .map(|tool| tool["name"].as_str().unwrap().to_owned())
        .collect()
}

async fn report(stage: &Stage, authorization: &str, arguments: Value) -> Value {
    let params = json!({ "name": TOOL, "arguments": arguments });
    let asked = stage.world.ask_as(authorization, "tools/call", params);
    stage.passing_time(asked).await
}

fn draft(actual: &str) -> Value {
    json!({
        "kind": "bug", "place": "agent_tools", "subject": "t3_thread_send",
        "expected": "The message is sent.", "actual": actual, "steps": "",
    })
}

#[test]
fn it_is_beside_upstreams_tools_and_takes_what_the_folder_takes() {
    assert!(OWN.iter().all(|own| own.name.starts_with("talia_")));
    assert!(DEFINITIONS.iter().all(|it| !it.name.starts_with("talia_")));
    let properties = &OWN[0].input_schema["properties"];
    assert_eq!(properties["kind"]["enum"], json!(KINDS));
    assert_eq!(properties["place"]["enum"], json!(PLACES));
    // A report names the tool it is about; every other word there is refused.
    for tool in DEFINITIONS.iter().chain(OWN.iter()) {
        for name in [&*tool.name, talia_agent_names::shown(&tool.name)] {
            assert!(
                talia_reports::is_subject(name),
                "data/tools.txt lacks {name}"
            );
        }
    }
}

/// Off, the list is upstream's to the byte, as `listings` compares it.
#[tokio::test]
async fn agents_have_it_until_a_person_switches_it_off() {
    let stage = staged().await;
    let (session, _lease) = stage.world.sign_in("t-full").await;
    let agent = session.authorization.reveal();
    let link = "Bearer link-full-access";
    let with_it = names(&stage, agent).await;
    assert_eq!(with_it.last().map(String::as_str), Some(SHOWN));
    // Another machine's agents have a talia of their own.
    assert!(
        !names(&stage, link)
            .await
            .iter()
            .any(|name| name == TOOL || name == SHOWN)
    );

    let folder = Folder::of(stage.state_dir());
    folder.offer_to_agents(false).unwrap();
    assert_eq!(names(&stage, agent).await, with_it[..with_it.len() - 1]);
    let refused = report(&stage, agent, draft("It was lost.")).await;
    assert_eq!(
        refused["error"]["message"],
        format!("Tool '{SHOWN}' not found")
    );
    folder.offer_to_agents(true).unwrap();
    assert_eq!(names(&stage, agent).await, with_it);
}

#[tokio::test]
async fn a_report_is_kept_without_the_names_this_server_knows() {
    let stage = staged().await;
    let folder = Folder::of(stage.state_dir());
    let (session, _lease) = stage.world.sign_in("t-full").await;
    let agent = session.authorization.reveal();
    let actual = "It answered project:two not found for /work/plans/engine.txt";
    let answer = report(&stage, agent, draft(actual)).await;
    let answer = &answer["result"]["structuredContent"];
    assert_eq!(answer["status"], "kept");
    assert_eq!(
        answer["actual"],
        "It answered [redacted] not found for [redacted]"
    );
    assert_eq!(answer["note"], talia_reports::KEPT);

    let kept = folder.list().unwrap().reports;
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0]["filedBy"], "agent");
    let text = talia_json::stringify(&Value::Object(kept[0].clone()));
    for private in ["project:two", "engine", "t-full"] {
        assert!(!text.contains(private), "{private} is in {text}");
    }
}

#[tokio::test]
async fn an_agent_whose_turn_ended_and_work_from_a_link_file_none() {
    let stage = staged().await;
    let folder = Folder::of(stage.state_dir());
    for thread in ["t-idle", "t-linked"] {
        let (session, _lease) = stage.world.sign_in(thread).await;
        let agent = session.authorization.reveal();
        let answer = report(&stage, agent, draft("It was lost again and again.")).await;
        assert_eq!(answer["result"]["isError"], true, "{thread}: {answer}");
    }
    assert!(folder.list().unwrap().reports.is_empty());
}

/// It turns what a person sent into the draft of a public issue. The issue is
/// filed by a person's press: no tool of its agent makes one, or anything else.
#[tokio::test]
async fn an_agent_that_writes_a_report_is_offered_nothing() {
    let stage = staged().await;
    let thread = format!("{}one", talia_reports::REPORT_THREAD);
    let (session, _lease) = stage.world.sign_in(&thread).await;
    let agent = session.authorization.reveal();
    assert_eq!(names(&stage, agent).await, Vec::<String>::new());
    for tool in [TOOL, "create_issue", "comment_on_issue", "tool_call"] {
        let params = json!({ "name": tool, "arguments": {} });
        let asked = stage.world.ask_as(agent, "tools/call", params);
        let refused = stage.passing_time(asked).await;
        assert_eq!(
            refused["error"]["message"],
            format!("Tool '{}' not found", talia_agent_names::shown(tool))
        );
    }
}

use std::time::Duration;

use futures_util::StreamExt as _;
use serde_json::{Value, json};
use talia_milestones::{
    Actor, ActorKind, Filter, From, Hub, InputKind, Item, Milestone, Page, ThreadNews, ThreadRef,
    WorkflowNews, WorkflowRun,
};

use crate::env;

fn text(value: &Value) -> String {
    value.as_str().unwrap().to_owned()
}

fn maybe(value: &Value) -> Option<String> {
    value.as_str().map(str::to_owned)
}

/// A milestone of the recording.
fn milestone(event: &Value) -> Milestone {
    let kind = text(&event["type"]);
    let id = text(&event["id"]);
    let (_, key) = id.split_once(':').unwrap();
    let at = text(&event["occurredAt"]);
    let actor = &event["actor"];
    if kind.starts_with("workflow.") {
        assert_eq!(kind, "workflow.run_started");
        let run = WorkflowRun {
            run_id: text(&event["workflowRunId"]),
            workflow: text(&event["workflow"]),
            title: text(&event["runTitle"]),
            parent_run_id: maybe(&event["parentWorkflowRunId"]),
        };
        return Milestone::workflow(key, at, run, WorkflowNews::Started);
    }
    assert_eq!(actor["type"], "agent");
    let actor = Actor {
        id: maybe(&actor["id"]),
        ..Actor::of(ActorKind::Agent)
    };
    let thread = ThreadRef {
        project_id: text(&event["projectId"]),
        thread_id: text(&event["threadId"]),
        parent_thread_id: maybe(&event["parentThreadId"]),
        subagent: event["isSubagentChild"].as_bool().unwrap(),
        workflow_run_id: maybe(&event["workflowRunId"]),
    };
    let news = match kind.as_str() {
        "thread.run_settled" => ThreadNews::RunSettled {
            run_id: text(&event["runId"]),
            outcome: "completed",
        },
        "thread.needs_input" => ThreadNews::NeedsInput {
            request_id: text(&event["requestId"]),
            kind: InputKind::Approval,
        },
        other => panic!("{other}"),
    };
    Milestone::thread(key, at, actor, thread, news)
}

fn strings(value: &Value) -> Option<Vec<String>> {
    value
        .as_array()
        .map(|values| values.iter().map(text).collect())
}

fn from(options: &Value) -> From {
    let filter = &options["filter"];
    From {
        cursor: maybe(&options["cursor"]),
        max_age_ms: options["maxAgeMs"].as_u64(),
        filter: Filter {
            types: strings(&filter["types"]),
            project_ids: strings(&filter["projectIds"]),
            thread_ids: strings(&filter["threadIds"]),
            workflows: strings(&filter["workflows"]),
            workflow_run_ids: strings(&filter["workflowRunIds"]),
            include_subagent_children: filter["includeSubagentChildren"] == true,
        },
    }
}

fn summary(page: &Page) -> Value {
    let events: Vec<Value> = page
        .events
        .iter()
        .map(|entry| json!([entry.event.id, entry.cursor]))
        .collect();
    json!({
        "events": events,
        "cursor": page.cursor,
        "truncated": page.truncated,
        "hasMore": page.has_more,
    })
}

fn item(item: &Item) -> Value {
    match item {
        Item::Milestone(entry) => {
            json!({ "tag": "Milestone", "id": entry.event.id, "cursor": entry.cursor })
        }
        Item::Position(cursor) => json!({ "tag": "Position", "cursor": cursor }),
        Item::Gap(cursor) => json!({ "tag": "Gap", "cursor": cursor }),
    }
}

fn published(event: &Value) -> Milestone {
    let made = milestone(event);
    // It is written as upstream writes it, keys in upstream's order.
    assert_eq!(
        talia_json::to_string(&made).unwrap(),
        talia_json::stringify(event)
    );
    made
}

async fn next(items: &mut futures_util::stream::BoxStream<'static, Item>) -> Item {
    tokio::time::timeout(Duration::from_secs(5), items.next())
        .await
        .expect("an item")
        .expect("the stream stays open")
}

#[tokio::test]
async fn reads_and_follows_as_upstream_does() {
    let recorded: Value = serde_json::from_str(include_str!("../fixtures/hub.json")).unwrap();
    let (clock, env) = env(recorded["startedAt"].as_str().unwrap());
    let hub = Hub::new(env);
    let mut follows = 0;
    for step in recorded["steps"].as_array().unwrap() {
        let options = &step["options"];
        match step["op"].as_str().unwrap() {
            "publish" => hub.publish(published(&step["event"])),
            "advance" => {
                clock
                    .advance(Duration::from_millis(step["ms"].as_u64().unwrap()))
                    .await;
            }
            "read" => {
                let limit = options["limit"].as_u64().unwrap() as usize;
                let page = hub.read(&from(options), limit);
                assert_eq!(summary(&page), step["result"], "read {options}");
            }
            "follow" => {
                follows += 1;
                let mut followed = hub.follow(from(options));
                hub.publish(published(&step["publishing"]));
                assert_eq!(
                    followed.cursor, step["result"]["cursor"],
                    "follow {options}"
                );
                assert_eq!(followed.truncated, step["result"]["truncated"]);
                for expected in step["result"]["items"].as_array().unwrap() {
                    let got = next(&mut followed.items).await;
                    assert_eq!(&item(&got), expected, "follow {options}");
                }
            }
            other => panic!("{other}"),
        }
    }
    assert_eq!(follows, 7);
}

#[tokio::test]
async fn an_old_cursor_and_a_slow_follower_lose_the_oldest() {
    let recorded: Value = serde_json::from_str(include_str!("../fixtures/kept.json")).unwrap();
    let (_clock, env) = env("2026-01-01T00:00:00.000Z");
    let hub = Hub::new(env);
    let numbered = |n: u64| {
        let thread = ThreadRef {
            project_id: "project".into(),
            thread_id: "thread".into(),
            parent_thread_id: None,
            subagent: false,
            workflow_run_id: None,
        };
        let news = ThreadNews::RunSettled {
            run_id: format!("run:{n}"),
            outcome: "completed",
        };
        let actor = Actor::of(ActorKind::Agent);
        let at = "2026-01-01T00:00:00.000Z".to_owned();
        Milestone::thread(&format!("run:{n}"), at, actor, thread, news)
    };
    for n in 1..=1100 {
        hub.publish(numbered(n));
    }
    for read in recorded["reads"].as_array().unwrap() {
        let options = &read["options"];
        let page = hub.read(&from(options), 2);
        assert_eq!(summary(&page), read["result"], "read {options}");
    }
    hub.publish(numbered(1));
    let after = recorded["reads"][4]["options"].clone();
    assert_eq!(summary(&hub.read(&from(&after), 2)), recorded["again"]);

    let mut followed = hub.follow(From::default());
    for n in 1101..=1400 {
        hub.publish(numbered(n));
    }
    for expected in recorded["behind"]["items"].as_array().unwrap() {
        assert_eq!(&item(&next(&mut followed.items).await), expected);
    }
}

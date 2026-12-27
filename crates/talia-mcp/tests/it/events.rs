//! `events/*`: what upstream's endpoint answered over a hub with these
//! milestones (`tests/upstream/TaliaMcpEvents.test.ts`), asked of this one.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::{Body, BodyDataStream};
use axum::http::Request;
use futures_util::StreamExt as _;
use serde_json::{Value, json};
use talia_app::{Feature, Registry, Want};
use talia_kernel::McpLease;
use talia_milestones::{
    Actor, ActorKind, Hub, InputKind, Milestone, MilestonesFeature, PullRequest, Subject,
    ThreadNews, ThreadRef, WorkflowNews, WorkflowRun,
};

use crate::support::{Answer, World, fixture, told};

/// 2026-01-01, the clock of the recording.
pub(crate) const START: i64 = 1_767_225_600_000;

/// The recorded token of an agent of a thread.
const AGENT: &str = "Bearer tokenthreadclaude";

/// The milestones feature, keeping hold of the hub that the endpoint reads.
#[derive(Default)]
struct Probe(Mutex<Option<Want<Hub>>>);

impl Feature for Probe {
    fn name(&self) -> &'static str {
        "events probe"
    }

    fn register(&self, app: &mut Registry) {
        MilestonesFeature.register(app);
        *self.0.lock().unwrap() = Some(app.wants::<Hub>());
    }
}

pub(crate) struct Stage {
    pub world: World,
    pub hub: Arc<Hub>,
    pub agent: String,
    _lease: McpLease,
}

pub(crate) async fn stage() -> Stage {
    let probe = Probe::default();
    let world = World::beside(&probe);
    let hub = probe.0.lock().unwrap().take().unwrap();
    let hub = Arc::clone(hub.get().unwrap());
    world.clock.set_millis(START).await;
    world.set(json!({ "workflowsEnabled": true }));
    let (session, lease) = world.sign_in("thread-claude").await;
    Stage {
        agent: session.authorization.reveal().to_owned(),
        _lease: lease,
        world,
        hub,
    }
}

impl Stage {
    async fn send(&self, recorded: &Value) -> Answer {
        self.world.send(self.request(recorded)).await
    }

    /// A recorded request, with the agent's own token.
    pub(crate) fn request(&self, recorded: &Value) -> Request<Body> {
        let mut request = Request::post("/mcp")
            .header("host", "127.0.0.1:3773")
            .header("content-type", "application/json");
        for (name, value) in recorded["headers"].as_object().unwrap() {
            let value = match value.as_str().unwrap() {
                AGENT => self.agent.clone(),
                value => value.to_owned(),
            };
            request = request.header(name, value);
        }
        let body = Body::from(talia_json::stringify(&recorded["body"]));
        request.body(body).unwrap()
    }
}

fn text(value: &Value) -> String {
    value.as_str().unwrap().to_owned()
}

fn known(value: &Value) -> &'static str {
    let words = [
        "completed",
        "resolved",
        "sent",
        "dismissed",
        "closed",
        "answered",
        "expired",
        "withdrawn",
        "cancelled",
    ];
    words.into_iter().find(|word| value == word).unwrap()
}

pub(crate) fn milestone(event: &Value) -> Milestone {
    let actor = &event["actor"];
    let actor = Actor {
        kind: match actor["type"].as_str().unwrap() {
            "user" => ActorKind::User,
            "agent" => ActorKind::Agent,
            "system" => ActorKind::System,
            _ => ActorKind::Guest,
        },
        id: actor["id"].as_str().map(str::to_owned),
        label: actor["label"].as_str().map(str::to_owned),
    };
    let kind = event["type"].as_str().unwrap();
    let request = || (text(&event["requestId"]), InputKind::Approval);
    let thread = || ThreadRef {
        project_id: text(&event["projectId"]),
        thread_id: text(&event["threadId"]),
        parent_thread_id: event["parentThreadId"].as_str().map(str::to_owned),
        subagent: event["isSubagentChild"] == true,
        workflow_run_id: event["workflowRunId"].as_str().map(str::to_owned),
    };
    let run = || WorkflowRun {
        run_id: text(&event["workflowRunId"]),
        workflow: text(&event["workflow"]),
        title: text(&event["runTitle"]),
        parent_run_id: event["parentWorkflowRunId"].as_str().map(str::to_owned),
    };
    let subject = match kind {
        "thread.run_settled" => Subject::Thread(
            thread(),
            ThreadNews::RunSettled {
                run_id: text(&event["runId"]),
                outcome: known(&event["outcome"]),
            },
        ),
        "thread.needs_input" => {
            let (request_id, kind) = request();
            Subject::Thread(thread(), ThreadNews::NeedsInput { request_id, kind })
        }
        "thread.input_resolved" => {
            let (request_id, kind) = request();
            let resolution = known(&event["resolution"]);
            let news = ThreadNews::InputResolved {
                request_id,
                kind,
                resolution,
            };
            Subject::Thread(thread(), news)
        }
        "thread.guest_request" => Subject::Thread(
            thread(),
            ThreadNews::GuestRequest {
                share_id: text(&event["shareId"]),
                guest_message_id: text(&event["guestMessageId"]),
            },
        ),
        "thread.guest_request_resolved" => Subject::Thread(
            thread(),
            ThreadNews::GuestRequestResolved {
                share_id: text(&event["shareId"]),
                guest_message_id: text(&event["guestMessageId"]),
                resolution: known(&event["resolution"]),
            },
        ),
        "pr.watch_wake" => {
            let stamps = event["pullRequests"].as_array().unwrap().iter();
            let news = ThreadNews::PrWatchWake {
                pull_requests: stamps
                    .map(|stamp| PullRequest {
                        host: text(&stamp["host"]),
                        repository: text(&stamp["repository"]),
                        number: stamp["number"].as_u64().unwrap(),
                    })
                    .collect(),
                outcome: text(&event["outcome"]),
                summary: text(&event["summary"]),
                watch_ended: event["watchEnded"] == true,
            };
            Subject::Thread(thread(), news)
        }
        _ => {
            let news = match kind {
                "workflow.run_started" => WorkflowNews::Started,
                "workflow.needs_input" => WorkflowNews::NeedsInput {
                    step: text(&event["step"]),
                    question: text(&event["question"]),
                },
                "workflow.input_resolved" => WorkflowNews::InputResolved {
                    step: text(&event["step"]),
                    resolution: known(&event["resolution"]),
                },
                "workflow.run_paused" => WorkflowNews::Paused {
                    reason: text(&event["reason"]),
                },
                "workflow.run_resumed" => WorkflowNews::Resumed,
                _ => WorkflowNews::Ended {
                    outcome: text(&event["outcome"]),
                    detail: event["detail"].as_str().map(str::to_owned),
                },
            };
            Subject::Workflow(run(), news)
        }
    };
    Milestone {
        id: text(&event["id"]),
        occurred_at: text(&event["occurredAt"]),
        actor,
        subject,
    }
}

struct Open {
    bytes: BodyDataStream,
    unread: String,
}

impl Open {
    /// The next block of the stream; `None` once it has ended.
    async fn block(&mut self) -> Option<String> {
        loop {
            if let Some((block, rest)) = self.unread.split_once("\n\n") {
                let block = block.to_owned();
                self.unread = rest.to_owned();
                return Some(block);
            }
            let chunk = self.bytes.next().await?.unwrap();
            self.unread.push_str(std::str::from_utf8(&chunk).unwrap());
        }
    }
}

/// A listing holds every type in full; here its name stands for it, as in the
/// recording.
fn cut(mut body: Value) -> Value {
    if let Some(events) = body.pointer_mut("/result/events") {
        for event in events.as_array_mut().unwrap() {
            if event.get("inputSchema").is_some() {
                *event = event["name"].clone();
            }
        }
    }
    body
}

#[tokio::test]
async fn answers_and_streams_as_upstream_does() {
    let stage = stage().await;
    let recorded = fixture("wire/events.json");
    let mut streams = HashMap::new();
    for step in recorded["steps"].as_array().unwrap() {
        let label = step["label"].as_str().unwrap_or_default();
        match step["op"].as_str().unwrap() {
            "call" => {
                let workflows = !label.contains("without Workflows");
                stage.world.set(json!({ "workflowsEnabled": workflows }));
                let answer = stage.send(&step["request"]).await;
                // Clients from outside a thread know the server by upstream's name.
                let agent = step["request"]["headers"]["authorization"] == AGENT;
                let response = match agent {
                    true => &told(&step["response"]),
                    false => &step["response"],
                };
                assert_eq!(answer.status.as_u16(), response["status"], "{label}");
                assert_eq!(
                    answer.headers["content-type"],
                    response["contentType"].as_str().unwrap(),
                    "{label}"
                );
                let body = axum::body::to_bytes(answer.body, usize::MAX).await;
                let body: Value = serde_json::from_slice(&body.unwrap()).unwrap();
                // As text: the order of the members counts.
                assert_eq!(
                    talia_json::stringify(&cut(body)),
                    talia_json::stringify(&response["body"]),
                    "{label}"
                );
            }
            "publish" => stage.hub.publish(milestone(&step["event"])),
            "advance" => {
                // While a stream is read, its keepalives are due halfway.
                if streams.is_empty() {
                    let ms = step["ms"].as_u64().unwrap();
                    stage.world.clock.advance(Duration::from_millis(ms)).await;
                }
            }
            "stream" => {
                let answer = stage.send(&step["request"]).await;
                assert_eq!(answer.status.as_u16(), step["status"], "{label}");
                assert_eq!(answer.headers["content-type"], "text/event-stream");
                let open = Open {
                    bytes: answer.body.into_data_stream(),
                    unread: String::new(),
                };
                streams.insert(label.to_owned(), open);
            }
            op @ ("took" | "ended") => {
                let open = streams.get_mut(label).unwrap();
                let blocks = step["blocks"].as_array().unwrap();
                let timed = blocks.iter().any(|block| block == ": keepalive");
                for (index, block) in blocks.iter().enumerate() {
                    // The recording moved the clock 30 seconds at once; the
                    // comments are every 15, so it goes in two steps here.
                    if timed && index < 2 {
                        stage.world.clock.advance(Duration::from_secs(15)).await;
                    }
                    assert_eq!(open.block().await.as_deref(), block.as_str(), "{label}");
                }
                if op == "ended" {
                    assert_eq!(open.block().await, None, "{label}");
                }
            }
            "revoke" => stage.world.links.end("session-talia"),
            "sessions" => {
                let client = "Bearer outsideClient.signature";
                let answer = stage.world.ask_as(client, "events/list", json!({})).await;
                assert_eq!(answer["error"], step["list"]["error"]);
            }
            other => panic!("an unknown step: {other}"),
        }
    }
}

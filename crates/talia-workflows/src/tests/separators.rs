//! U+2028 and U+2029, which `node:readline` ends a line at and JSON text may
//! hold, in all that goes over the pipe to the host; and a line it cannot read.

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_kernel::{IssueActions, PullRequestActions};
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};

use super::agent::{Fake, with_agents};
use super::forge::Forged;
use super::{WAITS, World, world, world_of};
use crate::exec::Exec;
use crate::opened::Forge;
use crate::{hooks, store};

/// As Rust writes it, and as the sources below do.
const SEPARATED: &str = "a\u{2028}b\u{2029}c";
const UNREAD: &str = "could not read a message from the server";

/// An issue whose body has both, and is longer than one read of the pipe so
/// that a character is cut in two.
struct Tracker(Arc<Forged>);

fn body() -> String {
    format!("{SEPARATED}{}", "€".repeat(100_000))
}

#[async_trait]
impl IssueActions for Tracker {
    async fn issues(&self, method: &str, input: Value) -> Result<Value, Value> {
        let mut answer = self.0.issues(method, input).await?;
        if method == "detail" {
            answer["body"] = body().into();
        }
        Ok(answer)
    }
}

impl World {
    async fn detail(&self, run_id: &str) -> String {
        let run_id = run_id.to_owned();
        self.store
            .read(move |conn| store::run(conn, &run_id))
            .await
            .unwrap()
            .unwrap()
            .detail
            .unwrap_or_default()
    }
}

#[tokio::test]
async fn an_issues_body_reaches_the_step_and_comes_back_whole() {
    let source = r#"import { appendFileSync } from "node:fs";
const { workflow, step, issues } = T3;
export default workflow(
  "t",
  { version: 1, payload: Schema.Struct({ dir: Schema.String }) },
  Effect.fn(function* ({ dir }) {
    const read = yield* step("read", { returns: Schema.String }, Effect.gen(function* () {
      const [issue] = yield* issues.list({ project: "p" });
      const detail = yield* issues.read(issue);
      return detail.body;
    }));
    yield* step("write", { returns: Schema.Void }, Effect.gen(function* () {
      yield* issues.comment({ project: "p", url: "https://github.com/acme/app/issues/1" }, read);
      appendFileSync(dir + "/log", read);
    }));
  }),
);
"#;
    let Some(mut world) = world_of(source).await else {
        return;
    };
    let forge = Arc::new(Forged::default());
    let issues: Arc<dyn IssueActions> = Arc::new(Tracker(forge.clone()));
    let pull_requests: Arc<dyn PullRequestActions> = forge.clone();
    world.outside.forge = Some(Forge {
        issues,
        pull_requests,
        projects: forge.clone(),
    });
    world.restart().await;
    let run = world.start("k").await;
    world.reaches(&run, "completed").await;
    assert_eq!(world.log(), body());
    assert_eq!(forge.calls("comment")[0]["body"], body());
}

#[tokio::test]
async fn an_agents_answer_reaches_the_body() {
    let source = r#"import { appendFileSync } from "node:fs";
const { workflow, agent } = T3;
export default workflow(
  "t",
  { version: 1, payload: Schema.Struct({ dir: Schema.String }) },
  Effect.fn(function* ({ dir }) {
    const review = yield* agent("review", {
      project: "/work/one",
      brief: "Look\u2028here",
      returns: Schema.Struct({ text: Schema.String }),
    });
    appendFileSync(dir + "/log", review.value.text);
    return review.value;
  }),
);
"#;
    let fake = Fake::new();
    let Some(world) = with_agents(source, &fake).await else {
        return;
    };
    let run = world.start("k").await;
    world.reaches(&run, "waiting").await;
    fake.end(
        &fake.made(),
        1,
        "completed",
        Some(json!({ "text": SEPARATED })),
    );
    world.ends(&run, "completed").await;
    assert_eq!(world.log(), SEPARATED);
}

#[tokio::test]
async fn a_webhooks_body_starts_a_run() {
    let source = r#"const { workflow, step, webhook, WebhookRequest } = T3;
export default workflow(
  "t",
  { version: 1, payload: WebhookRequest, triggers: [webhook("in")] },
  Effect.fn(function* ({ body }) {
    return yield* step("echo", { returns: Schema.String }, Effect.succeed(body));
  }),
);
"#;
    let Some(world) = world_of(source).await else {
        return;
    };
    hooks::keep(&world.engine).await.unwrap();
    let id = hooks::hooks(&world.engine.registered())[0].id.clone();
    let tokens = world.store.read(store::hook_tokens).await.unwrap();
    let request = json!({ "method": "POST", "headers": {}, "query": "", "body": SEPARATED });
    let run = hooks::deliver(&world.engine, &id, &tokens[&id], request, None)
        .await
        .ok()
        .flatten()
        .expect("a hook that is open");
    world.reaches(&run, "completed").await;
}

#[tokio::test]
async fn a_stored_text_is_read_again_after_a_restart() {
    let source = r#"import { appendFileSync } from "node:fs";
const { workflow, step, store } = T3;
const held = store.entry("t/text", Schema.String);
export default workflow(
  "t",
  { version: 1, payload: Schema.Struct({ dir: Schema.String }) },
  Effect.fn(function* ({ dir }) {
    yield* step("held", { returns: Schema.Void }, Effect.gen(function* () {
      const had = yield* held.get;
      if (Option.isSome(had)) appendFileSync(dir + "/log", had.value);
      else yield* held.set("a\u2028b\u2029c");
    }));
  }),
);
"#;
    let Some(mut world) = world_of(source).await else {
        return;
    };
    let first = world.start("one").await;
    world.reaches(&first, "completed").await;
    world.restart().await;
    let second = world.start("two").await;
    world.reaches(&second, "completed").await;
    assert_eq!(world.log(), SEPARATED);
}

#[tokio::test]
async fn a_cancel_and_its_reason_reach_the_run() {
    let source = r#"import { appendFileSync, existsSync } from "node:fs";
const { workflow, step } = T3;
export default workflow(
  "t",
  {
    version: 1,
    payload: Schema.Struct({ dir: Schema.String }),
    onEnd: ({ dir }, { reason }) => Effect.sync(() => appendFileSync(dir + "/log", reason)),
  },
  Effect.fn(function* ({ dir }) {
    yield* step("held", { returns: Schema.Void }, Effect.gen(function* () {
      appendFileSync(dir + "/log", "x");
      while (!existsSync(dir + "/gate")) yield* Effect.sleep("20 millis");
    }));
  }),
);
"#;
    let Some(world) = world_of(source).await else {
        return;
    };
    let run = world.start("k").await;
    world.logged("x").await;
    let engine = world.engine.clone();
    let id = run.clone();
    let cancel = tokio::spawn(async move { engine.cancel(&id, Some(SEPARATED.into())).await });
    // The step under way goes on to its end.
    world.open();
    world.advancing(cancel).await.unwrap();
    world.reaches(&run, "cancelled").await;
    let expected = format!("x{SEPARATED}");
    super::until("the cleanup", || world.log() == expected).await;
}

#[tokio::test]
async fn an_answer_the_host_cannot_read_pauses_its_run() {
    let fake = Fake::new();
    let Some(world) = with_agents(super::agent::REVIEW, &fake).await else {
        return;
    };
    fake.answering.send_replace(false);
    let run = world.start("k").await;
    super::until("the launch", || !fake.launches.lock().unwrap().is_empty()).await;
    // Which call waits for the launch is the host's count; the others are no one's.
    for call in 1..10 {
        world
            .host
            .write(&format!(r#"{{"reply":{call},"ok":"#))
            .await;
    }
    world.ends(&run, "paused").await;
    let detail = world.detail(&run).await;
    assert!(detail.contains(UNREAD), "{detail}");
    assert_eq!(world.host.started(), 1, "the host goes on");
}

#[tokio::test]
async fn a_line_that_is_no_ones_pauses_every_run_that_waits() {
    let Some(world) = world(WAITS, "1").await else {
        return;
    };
    let first = world.start("one").await;
    let second = world.start("two").await;
    world.logged("xx").await;
    world.host.write("}{").await;
    for run in [first, second] {
        world.reaches(&run, "paused").await;
        let detail = world.detail(&run).await;
        assert!(detail.contains(UNREAD), "{detail}");
    }
}

/// The host itself, spoken to as the server does but for what it escapes.
#[tokio::test]
async fn the_host_ends_a_line_only_at_a_newline() {
    let Some(world) = world(WAITS, "1").await else {
        return;
    };
    let home = tempfile::tempdir().unwrap();
    let exec = Exec::new(std::env::var_os("TALIA_NODE"), home.path());
    let mut child = exec.start("\u{1}T", "test").unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut said = async || loop {
        let line = lines.next_line().await.unwrap()?;
        if let Some(message) = line.strip_prefix("\u{1}T") {
            return Some(talia_json::parse(message).unwrap());
        }
    };
    let file = world.home.path().join("workflows/t.ts");
    let load = json!({ "file": file, "load": 1, "id": 1, "op": "load" });
    stdin
        .write_all(format!("{load}\n").as_bytes())
        .await
        .unwrap();
    assert_eq!(said().await.unwrap()["id"], 1);

    let validate = json!({
        "load": 1, "name": "t", "input": { "dir": body() }, "id": 2, "op": "validate",
    });
    let line = format!("{validate}\n");
    assert!(line.contains('\u{2028}'), "as it is");
    stdin.write_all(line.as_bytes()).await.unwrap();
    let answer = said().await.unwrap();
    assert_eq!(answer["ok"]["encoded"]["dir"], body());

    stdin
        .write_all(b"{\"load\":1,,\"id\":3,\"op\":\"validate\"}\n")
        .await
        .unwrap();
    let answer = said().await.unwrap();
    assert_eq!(answer["id"], 3);
    assert!(
        answer["error"].as_str().unwrap().contains(UNREAD),
        "{answer}"
    );

    let input = json!({ "dir": world.home.path() });
    let run = json!({ "load": 1, "name": "t", "run": "r", "input": input, "id": 4, "op": "run" });
    stdin
        .write_all(format!("{run}\n").as_bytes())
        .await
        .unwrap();
    assert!(said().await.unwrap()["call"].is_u64(), "it waits for us");
    stdin.write_all(b"}{\n").await.unwrap();
    let answer = said().await.unwrap();
    assert_eq!(answer["id"], 4);
    assert!(
        answer["ok"]["broke"].as_str().unwrap().contains(UNREAD),
        "{answer}"
    );
    assert_eq!(said().await, None, "the host ends");
}

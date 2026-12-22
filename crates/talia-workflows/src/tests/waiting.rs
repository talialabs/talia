//! `ask` and `sleep`, each with a restart in the middle.

use std::time::Duration;

use serde_json::{Value, json};

use super::{World, world_of};
use crate::engine::RunError;
use crate::signals::Sender;
use crate::store;

/// Upstream's own example (`docs/user/workflows.md`), with its step counted.
const RELEASE: &str = r#"import { appendFileSync } from "node:fs";
const { workflow, step, ask, stop, title } = T3;
export default workflow(
  "t",
  { version: 1, payload: Schema.Struct({ dir: Schema.String }) },
  Effect.fn(function* ({ dir }) {
    yield* title("Release it");
    const notes = yield* step("notes", { returns: Schema.String }, Effect.sync(() => {
      appendFileSync(dir + "/log", "x");
      return "3 fixes";
    }));
    const answer = yield* ask("ship", {
      title: `Ship it? ${notes}`,
      choices: ["Ship", { value: "Hold", requireReason: true }],
      timeout: "2 days",
    });
    if (Option.isNone(answer) || answer.value.choice !== "Ship") {
      return yield* stop(Option.isNone(answer) ? "nobody answered" : answer.value.reason);
    }
    return { shipped: answer.value.answeredBy };
  }),
);
"#;

fn phone() -> Sender {
    Sender {
        label: Some("Phone".into()),
        session: Some("s1".into()),
    }
}

impl World {
    async fn answer(&self, run: &str, value: Value) -> Result<(), RunError> {
        self.engine
            .answer_question(run, "ship", value, phone())
            .await
    }

    async fn run_row(&self, run: &str) -> store::RunRow {
        let run = run.to_owned();
        self.store
            .read(move |conn| store::run(conn, &run))
            .await
            .unwrap()
            .unwrap()
    }

    async fn open_questions(&self) -> usize {
        self.store.read(store::questions).await.unwrap().len()
    }
}

#[tokio::test]
async fn a_question_outlives_a_restart_and_is_answered_once() {
    let Some(mut world) = world_of(RELEASE).await else {
        return;
    };
    let run = world.start("k").await;
    world.reaches(&run, "waiting").await;
    assert_eq!(world.open_questions().await, 1);

    world.restart().await;
    world.reaches(&run, "waiting").await;
    assert_eq!(world.open_questions().await, 1);
    assert_eq!(world.log(), "x", "the finished step ran again");

    // What does not answer it is refused, in upstream's words.
    let refused = world.answer(&run, json!({ "choice": "Hold" })).await;
    assert_eq!(
        refused.unwrap_err().to_string(),
        "\"Hold\" needs a reason. Send one with the answer."
    );
    let refused = world.answer(&run, json!({ "choice": "Maybe" })).await;
    let refused = refused.unwrap_err().to_string();
    assert!(
        refused.starts_with("The value does not fit what ship waits for. "),
        "{refused}"
    );

    world
        .answer(&run, json!({ "choice": "Ship" }))
        .await
        .unwrap();
    world.reaches(&run, "completed").await;
    let row = world.run_row(&run).await;
    assert_eq!(row.result_json.as_deref(), Some(r#"{"shipped":"Phone"}"#));
    assert_eq!(world.open_questions().await, 0);
    // A second answer to a question that is gone changes nothing.
    world
        .answer(&run, json!({ "choice": "Hold", "reason": "late" }))
        .await
        .unwrap();
    assert_eq!(world.log(), "x");
}

#[tokio::test]
async fn a_question_nobody_answers_runs_out_of_time() {
    let Some(mut world) = world_of(RELEASE).await else {
        return;
    };
    let run = world.start("k").await;
    world.reaches(&run, "waiting").await;
    // Two days pass while the server is down.
    world.engine.stop().await;
    world
        .clock
        .advance(Duration::from_secs(3 * 24 * 60 * 60))
        .await;
    world.restart().await;
    world.reaches(&run, "stopped").await;
    assert_eq!(
        world.run_row(&run).await.detail.as_deref(),
        Some("nobody answered")
    );
    assert_eq!(world.log(), "x");
}

#[tokio::test]
async fn a_cancelled_run_takes_its_question_with_it() {
    let Some(world) = world_of(RELEASE).await else {
        return;
    };
    let run = world.start("k").await;
    world.reaches(&run, "waiting").await;
    world.engine.cancel(&run, None).await.unwrap();
    assert_eq!(world.status(&run).await, "cancelled");
    assert_eq!(world.open_questions().await, 0);
    world
        .answer(&run, json!({ "choice": "Ship" }))
        .await
        .unwrap();
    assert_eq!(world.status(&run).await, "cancelled");
}

#[tokio::test]
async fn a_sleep_wakes_when_it_was_to_and_not_again_after_a_restart() {
    let source = r#"import { appendFileSync } from "node:fs";
const { workflow, step, sleep } = T3;
export default workflow(
  "t",
  { version: 1, payload: Schema.Struct({ dir: Schema.String }) },
  Effect.fn(function* ({ dir }) {
    yield* sleep("rest", "1 hour");
    yield* step("after", { returns: Schema.Void }, Effect.sync(() => {
      appendFileSync(dir + "/log", "x");
    }));
  }),
);
"#;
    let Some(mut world) = world_of(source).await else {
        return;
    };
    let run = world.start("k").await;
    world.reaches(&run, "waiting").await;
    let row = world.run_row(&run).await;
    assert_eq!(row.detail.as_deref(), Some("sleep rest"));
    world.clock.advance(Duration::from_secs(50 * 60)).await;
    world.restart().await;
    world.reaches(&run, "waiting").await;
    assert_eq!(world.log(), "");
    // Ten minutes of the hour were left, not a new hour.
    for _ in 0..100 {
        world.clock.advance(Duration::from_secs(10)).await;
        tokio::time::sleep(Duration::from_millis(10)).await;
        if world.status(&run).await == "completed" {
            break;
        }
    }
    world.reaches(&run, "completed").await;
    assert_eq!(world.log(), "x");
}

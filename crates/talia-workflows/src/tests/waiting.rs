//! `ask` and `sleep`, each with a restart in the middle.

use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use serde_json::{Value, json};
use talia_kernel::Env;
use talia_prims::clock::{Clock, ManualClock, Sleep};

use super::{World, world_of};
use crate::engine::RunError;
use crate::signals::{Address, Delivery, Sender};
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
async fn an_agent_or_a_person_answers_by_signal_or_takes_the_question_away() {
    let Some(mut world) = world_of(RELEASE).await else {
        return;
    };
    let run = world.start("k").await;
    world.reaches(&run, "waiting").await;
    world.restart().await;
    world.reaches(&run, "waiting").await;
    let ship = Address::Run {
        run_id: run.clone(),
        wait: "ship".to_owned(),
    };
    let send = |world: &World, value: Value| {
        let engine = world.engine.clone();
        let address = ship.clone();
        async move {
            let by = Some("An agent".to_owned());
            engine
                .signal_from(address, value, "one".to_owned(), by)
                .await
        }
    };
    // A signal answers only as the question allows.
    let refused = send(&world, json!({ "choice": "Hold" })).await;
    assert!(matches!(refused, Err(RunError::Input(_))));
    let claimed = json!({ "choice": "Ship", "answeredBy": "the user" });
    assert!(matches!(
        send(&world, claimed.clone()).await,
        Ok(Delivery::Delivered)
    ));
    world.reaches(&run, "completed").await;
    let row = world.run_row(&run).await;
    // Who answered is the client's name, whatever the value says.
    assert_eq!(
        row.result_json.as_deref(),
        Some(r#"{"shipped":"An agent"}"#)
    );
    assert!(matches!(
        send(&world, claimed).await,
        Ok(Delivery::AlreadyDelivered)
    ));

    let asked = world.start("k2").await;
    world.reaches(&asked, "waiting").await;
    let taken = world
        .engine
        .withdraw_question(&asked, "ship", "thread t", None)
        .await;
    assert!(taken.unwrap());
    world.reaches(&asked, "stopped").await;
    for (run, open) in [(&asked, "ship"), (&run, "nothing")] {
        let taken = world
            .engine
            .withdraw_question(run, open, "thread t", None)
            .await;
        assert!(!taken.unwrap());
    }
    let missing = world
        .engine
        .withdraw_question("none", "ship", "thread t", None)
        .await;
    assert!(matches!(missing, Err(RunError::NotFound(_))));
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

/// A laptop that was shut: the time moved on, the timer did not.
struct Suspending {
    timer: ManualClock,
    shut_for: Arc<AtomicI64>,
}

impl Clock for Suspending {
    fn now_millis(&self) -> i64 {
        self.timer.now_millis() + self.shut_for.load(Ordering::SeqCst)
    }

    fn monotonic(&self) -> Duration {
        self.timer.monotonic()
    }

    fn sleep(&self, duration: Duration) -> Sleep {
        self.timer.sleep(duration)
    }
}

#[tokio::test]
async fn a_sleep_that_ran_out_while_the_machine_was_suspended_ends_within_a_minute() {
    let source = r#"const { workflow, sleep } = T3;
export default workflow(
  "t",
  { version: 1, payload: Schema.Struct({ dir: Schema.String }) },
  Effect.fn(function* () {
    yield* sleep("rest", "1 hour");
  }),
);
"#;
    let Some(mut world) = world_of(source).await else {
        return;
    };
    let shut_for = Arc::new(AtomicI64::new(0));
    world.env = Arc::new(Env {
        clock: Arc::new(Suspending {
            timer: world.clock.clone(),
            shut_for: shut_for.clone(),
        }),
        uuids: world.env.uuids.clone(),
    });
    world.restart().await;
    let run = world.start("k").await;
    world.reaches(&run, "waiting").await;
    // The row is written a moment before the rest begins.
    tokio::time::sleep(Duration::from_millis(100)).await;
    shut_for.store(2 * 60 * 60 * 1000, Ordering::SeqCst);
    // Under three minutes of the timer, which had an hour to go.
    for _ in 0..170 {
        world.clock.advance(Duration::from_secs(1)).await;
        tokio::time::sleep(Duration::from_millis(5)).await;
        if world.status(&run).await == "completed" {
            break;
        }
    }
    world.reaches(&run, "completed").await;
}

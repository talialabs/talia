//! Places in a pool, through a restart and a pause.

use std::time::Duration;

use serde_json::json;

use super::{World, world_of};
use crate::signals::{self, Address, Sender, Signal};
use crate::store;

/// One run at a time is in the pool; `work` fails when told to, until fixed.
const POOLED: &str = r#"import { appendFileSync, existsSync } from "node:fs";
const { workflow, step, ask, within } = T3;
export default workflow(
  "t",
  { version: 1, payload: Schema.Struct({ dir: Schema.String }) },
  Effect.fn(function* ({ dir }) {
    return yield* within("builders", { limit: 1 }, Effect.gen(function* () {
      yield* step("in", { returns: Schema.Void }, Effect.sync(() => appendFileSync(dir + "/log", "i")));
      const answer = yield* ask("go", { title: "Go?", choices: ["ok", "fail"] });
      const choice = Option.getOrThrow(answer).choice;
      yield* step("work", { returns: Schema.Void }, Effect.suspend(() => {
        if (choice === "fail" && !existsSync(dir + "/fixed")) return Effect.fail("not yet");
        return Effect.sync(() => appendFileSync(dir + "/log", "w"));
      }));
      return choice;
    }));
  }),
);
"#;

impl World {
    async fn says(&self, run: &str, detail: &str) {
        let mut said = None;
        for _ in 0..1000 {
            let id = run.to_owned();
            let row = self
                .store
                .read(move |conn| store::run(conn, &id))
                .await
                .unwrap()
                .unwrap();
            if row.detail.as_deref() == Some(detail) {
                return;
            }
            said = row.detail;
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("{detail:?} never came: {said:?}");
    }

    async fn choose(&self, run: &str, choice: &str) {
        self.engine
            .answer_question(run, "go", json!({ "choice": choice }), Sender::default())
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn a_pool_of_one_lets_one_run_in_at_a_time_through_a_restart_and_a_pause() {
    let Some(mut world) = world_of(POOLED).await else {
        return;
    };
    let first = world.start("a").await;
    world.says(&first, "go").await;
    let second = world.start("b").await;
    world.says(&second, "queue builders").await;

    let signal = Signal {
        address: Address::Run {
            run_id: second.clone(),
            wait: "@pool:builders".to_owned(),
        },
        value: json!(null),
        id: "from-outside".to_owned(),
        ttl_ms: None,
        forever: false,
        sender: Sender::default(),
        question: None,
        grant: false,
    };
    let refused = world
        .engine
        .signalled(move |tx, now, touched| signals::send(tx, now, &signal, touched))
        .await
        .unwrap();
    assert_eq!(
        refused.unwrap_err(),
        "@pool:builders waits for a place in a pool, and only the pool lets it in."
    );
    let place = Address::Run {
        run_id: second.clone(),
        wait: "@pool:builders".to_owned(),
    };
    let refused = world
        .engine
        .signal_from(place, json!(null), "from-a-client".to_owned(), None)
        .await;
    assert!(matches!(refused, Err(crate::engine::RunError::Input(_))));

    world.restart().await;
    world.says(&second, "queue builders").await;
    world.says(&first, "go").await;
    assert_eq!(world.log(), "i", "the second is in the pool too");

    // The step fails: the run pauses and its place goes to the next.
    world.choose(&first, "fail").await;
    world.reaches(&first, "paused").await;
    world.says(&second, "go").await;
    assert_eq!(world.log(), "ii");

    // Resumed, it queues for the place it gave up.
    std::fs::write(world.home.path().join("fixed"), "").unwrap();
    world.engine.resume(&first).await.unwrap();
    world.says(&first, "queue builders").await;
    world.restart().await;
    world.says(&first, "queue builders").await;
    assert_eq!(world.log(), "ii", "it went on without its place");
    world.says(&second, "go").await;
    world.choose(&second, "ok").await;
    world.reaches(&second, "completed").await;
    world.reaches(&first, "completed").await;
    assert_eq!(world.log(), "iiww");
    // Two runs asked for one place each: the passes after a restart and a
    // resume asked for none anew, as upstream does not.
    let asked = world
        .store
        .read(|conn| -> talia_store::Result<i64> {
            Ok(conn.query_row(
                "SELECT seq FROM sqlite_sequence WHERE name = 'workflow_pool_places'",
                [],
                |row| row.get(0),
            )?)
        })
        .await
        .unwrap();
    assert_eq!(asked, 2);
}

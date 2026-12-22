//! Signals, other runs and the store, from the code of steps.

use serde_json::{Value, json};

use super::{World, world_of};
use crate::signals::Sender;
use crate::store;

/// `t` invokes `child`, which asks; `mail` signals itself before it waits;
/// `keep` counts in the store.
const PARTS: &str = r#"import { appendFileSync } from "node:fs";
const { workflow, step, ask, wait, invoke, start, signal, signalAll, store, runs, withdraw, cancel, stop } = T3;

const note = (dir, text) => Effect.sync(() => appendFileSync(dir + "/log", text));

const child = workflow(
  "child",
  { version: 1, payload: Schema.Struct({ dir: Schema.String }), returns: Schema.String },
  Effect.fn(function* ({ dir }) {
    yield* step("begun", { returns: Schema.Void }, note(dir, "c"));
    const answer = yield* ask("ok", { title: "Go on?", choices: ["yes"] });
    if (Option.isNone(answer)) return yield* stop("withdrawn");
    return answer.value.choice;
  }),
);

const parent = workflow(
  "t",
  { version: 1, payload: Schema.Struct({ dir: Schema.String }) },
  Effect.fn(function* ({ dir }) {
    yield* step("first", { returns: Schema.Void }, note(dir, "p"));
    const ended = yield* invoke("child", child, { dir });
    yield* step("last", { returns: Schema.Void }, note(dir, "d"));
    return ended;
  }),
);

const counter = store.entry("t/count", Schema.Number);

const mail = workflow(
  "mail",
  { version: 1, payload: Schema.Struct({ dir: Schema.String }) },
  Effect.fn(function* ({ dir }) {
    const sent = yield* step("send", { returns: Schema.Array(Schema.String) }, Effect.gen(function* () {
      const early = yield* signal({ workflow: "mail", channel: "go" }, { n: 1 });
      const nobody = yield* signalAll({ channel: "go" }, { n: 9 });
      // All of a transaction that fails is left out.
      yield* store.transaction(Effect.gen(function* () {
        yield* counter.set(100);
        return yield* Effect.fail(new Error("no"));
      })).pipe(Effect.ignore);
      yield* counter.update((held) => Option.getOrElse(held, () => 0) + 1);
      yield* counter.update((held) => Option.getOrElse(held, () => 0) + 1);
      return [early, String(nobody)];
    }));
    const got = yield* wait("go", { channel: "go", returns: Schema.Struct({ n: Schema.Number }) });
    const seen = yield* step("read", { returns: Schema.Json }, Effect.gen(function* () {
      const all = yield* store.entries("t/", Schema.Number);
      const mine = yield* runs({ workflow: parent });
      return { all, mine: mine.map((run) => [run.workflow, run.key, run.status]) };
    }));
    return { sent, got: Option.getOrNull(got), seen };
  }),
);

export default [parent, child, mail];
"#;

impl World {
    async fn start_of(&self, workflow: &str, key: &str) -> String {
        self.engine
            .start(workflow, self.input(), key)
            .await
            .unwrap()
    }

    /// The one run of `workflow`, once there is one that waits.
    async fn waiting_of(&self, workflow: &'static str) -> String {
        for _ in 0..1000 {
            let found = self
                .store
                .read(move |conn| store::newest(conn))
                .await
                .unwrap()
                .into_iter()
                .find(|row| row.workflow == workflow && row.status == "waiting");
            if let Some(row) = found {
                return row.run_id;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        panic!("no run of {workflow} waits");
    }

    async fn result(&self, run: &str) -> Value {
        let run = run.to_owned();
        let row = self
            .store
            .read(move |conn| store::run(conn, &run))
            .await
            .unwrap()
            .unwrap();
        talia_json::parse(row.result_json.as_deref().unwrap_or("null")).unwrap()
    }
}

#[tokio::test]
async fn an_invoked_run_is_heard_through_a_restart_and_started_once() {
    let Some(mut world) = world_of(PARTS).await else {
        return;
    };
    let parent = world.start_of("t", "k").await;
    let child = world.waiting_of("child").await;
    world.reaches(&parent, "waiting").await;

    world.restart().await;
    world.waiting_of("child").await;
    assert_eq!(world.log(), "pc", "a finished step ran again");
    world
        .engine
        .answer_question(&child, "ok", json!({ "choice": "yes" }), Sender::default())
        .await
        .unwrap();
    world.reaches(&parent, "completed").await;
    assert_eq!(
        world.result(&parent).await,
        json!({ "outcome": "completed", "value": "yes" })
    );
    assert_eq!(world.log(), "pcd");
    let children = world.store.read(store::newest).await.unwrap();
    assert_eq!(children.len(), 2);
}

#[tokio::test]
async fn cancelling_a_run_cancels_what_it_invoked() {
    let Some(world) = world_of(PARTS).await else {
        return;
    };
    let parent = world.start_of("t", "k").await;
    let child = world.waiting_of("child").await;
    world.engine.cancel(&parent, None).await.unwrap();
    assert_eq!(world.status(&child).await, "cancelled");
    assert_eq!(world.status(&parent).await, "cancelled");
}

#[tokio::test]
async fn a_signal_sent_early_is_kept_and_the_store_keeps_whole_transactions() {
    let Some(world) = world_of(PARTS).await else {
        return;
    };
    let run = world.start_of("mail", "m").await;
    world.reaches(&run, "completed").await;
    assert_eq!(
        world.result(&run).await,
        json!({
            "sent": ["buffered", "0"],
            "got": { "n": 1 },
            "seen": { "all": [{ "key": "t/count", "value": 2 }], "mine": [] },
        })
    );
}

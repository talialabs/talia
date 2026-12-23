//! Signals, other runs and the store, from the code of steps.

use serde_json::{Value, json};

use super::{World, world_of};
use crate::signals::{self, Address, Delivery, Sender, Signal};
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
                .read(store::newest)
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

/// Waits on channel `n` for a number over `over`, which the JSON Schema of the
/// wait does not say: only the body can tell. Then for any JSON on `j`.
const PICKY: &str = r#"const { workflow, wait } = T3;
export default workflow(
  "t",
  { version: 1, payload: Schema.Struct({ dir: Schema.String, over: Schema.Number }) },
  Effect.fn(function* ({ over }) {
    const got = yield* wait("n", {
      channel: "n",
      returns: Schema.Number.check(Schema.makeFilter((n) => n > over)),
    });
    if (over < 0) {
      const any = yield* wait("j", { channel: "j", returns: Schema.Json });
      return [Option.isSome(any), Option.getOrNull(any)];
    }
    return Option.getOrNull(got);
  }),
);
"#;

impl World {
    async fn over(&self, over: i64, key: &str) -> String {
        let mut input = self.input();
        input["over"] = over.into();
        self.engine.start("t", input, key).await.unwrap()
    }

    async fn send_to(&self, channel: &str, id: &str, value: Value, from: &str) -> Delivery {
        let address = Address::Channel {
            workflow: "t".to_owned(),
            channel: channel.to_owned(),
        };
        let by = Some(from.to_owned());
        self.engine
            .signal_from(address, value, id.to_owned(), by)
            .await
            .unwrap()
    }

    async fn column(&self, sql: &'static str, key: &str) -> Option<String> {
        let key = key.to_owned();
        self.store
            .read(move |conn| -> talia_store::Result<_> {
                let found = conn.query_row(sql, [&key], |row| row.get::<_, Option<String>>(0));
                Ok(found.unwrap_or_default())
            })
            .await
            .unwrap()
    }

    /// Until the run waits for `name`.
    async fn says_waiting_for(&self, run: &str, name: &str) {
        let sql = "SELECT detail FROM workflow_runs WHERE run_id = ?1";
        for _ in 0..1000 {
            if self.column(sql, run).await.as_deref() == Some(name) {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        panic!("the run never waited for {name}");
    }

    /// Until the run's wait `n` has turned a value down.
    async fn turned_down(&self, run: &str) {
        let sql = "SELECT detail FROM workflow_steps WHERE run_id = ?1 AND name = 'n'";
        for _ in 0..1000 {
            let said = self.column(sql, run).await.unwrap_or_default();
            if said.starts_with("It was signalled with a value it cannot read") {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        panic!("the value was never turned down");
    }
}

#[tokio::test]
async fn a_kept_signal_the_body_cannot_read_is_left_for_another_run() {
    let Some(mut world) = world_of(PICKY).await else {
        return;
    };
    let low = world.send_to("n", "low", json!(5), "first").await;
    assert_eq!(low, Delivery::Buffered);
    let picky = world.over(10, "a").await;
    world.turned_down(&picky).await;

    world.restart().await;
    let high = world.send_to("n", "high", json!(20), "first").await;
    assert_eq!(high, Delivery::Delivered);
    world.reaches(&picky, "completed").await;
    assert_eq!(world.result(&picky).await, json!(20));

    // Kept and not spent: a retry of it is not turned away, and it keeps the
    // name of its first sender.
    let low = world.send_to("n", "low", json!(5), "second").await;
    assert_eq!(low, Delivery::Buffered);
    let sql = "SELECT sender_json FROM workflow_mail WHERE signal_id = ?1";
    let sender = world.column(sql, "low").await.unwrap();
    assert!(sender.contains("first"), "{sender}");

    let any = world.over(0, "b").await;
    world.reaches(&any, "completed").await;
    assert_eq!(world.result(&any).await, json!(5));
    let low = world.send_to("n", "low", json!(5), "first").await;
    assert_eq!(low, Delivery::AlreadyDelivered);
}

#[tokio::test]
async fn a_signal_sent_straight_is_remembered_as_long_as_its_kept_copy() {
    let Some(mut world) = world_of(PICKY).await else {
        return;
    };
    let run = world.over(-1, "a").await;
    world.reaches(&run, "waiting").await;
    let signal = Signal {
        address: Address::Channel {
            workflow: "t".to_owned(),
            channel: "nobody".to_owned(),
        },
        value: json!(1),
        id: "x".to_owned(),
        ttl_ms: None,
        forever: true,
        sender: Sender::default(),
        question: None,
        grant: false,
    };
    let sent = world
        .engine
        .signalled(move |tx, now, touched| signals::send(tx, now, &signal, touched))
        .await
        .unwrap();
    assert_eq!(sent, Ok(Delivery::Buffered));
    let sent = world.send_to("n", "x", json!(1), "again").await;
    assert_eq!(sent, Delivery::Delivered);
    // A restart before the body has read it delivers it once.
    world.restart().await;
    let sql = "SELECT kept_until FROM workflow_signals WHERE signal_id = ?1";
    let until = world.column(sql, "x").await.unwrap();
    assert!(until.starts_with("9999"), "{until}");

    // A null is a value to a wait that takes any JSON.
    world.says_waiting_for(&run, "j").await;
    let sent = world.send_to("j", "nothing", json!(null), "again").await;
    assert_eq!(sent, Delivery::Delivered);
    world.reaches(&run, "completed").await;
    assert_eq!(world.result(&run).await, json!([true, null]));
}

#[tokio::test]
async fn a_question_is_answered_or_withdrawn_and_never_both() {
    let Some(world) = world_of(PARTS).await else {
        return;
    };
    let parent = world.start_of("t", "k").await;
    let child = world.waiting_of("child").await;
    let answer = json!({ "choice": "yes" });
    let (answered, withdrawn) = tokio::join!(
        world
            .engine
            .answer_question(&child, "ok", answer.clone(), Sender::default()),
        world.engine.withdraw_question(&child, "ok", "me", None),
    );
    answered.unwrap();
    let withdrawn = withdrawn.unwrap();
    world.reaches(&parent, "completed").await;
    let result = world.result(&parent).await;
    assert_eq!(result["value"] == "yes", !withdrawn, "{result}");

    // A new signal to the closed question is kept: only a person's answer is
    // bound to one asking.
    let address = Address::Run {
        run_id: child,
        wait: "ok".to_owned(),
    };
    let sent = world
        .engine
        .signal_from(address, answer, "late".to_owned(), None)
        .await
        .unwrap();
    assert_eq!(sent, Delivery::Buffered);
}

/// A step that fails beside a wait.
const SIBLING: &str = r#"import { existsSync } from "node:fs";
const { workflow, step, wait } = T3;
export default workflow(
  "t",
  { version: 1, payload: Schema.Struct({ dir: Schema.String }) },
  Effect.fn(function* ({ dir }) {
    const [sent] = yield* Effect.all([
      wait("sib", { returns: Schema.String }),
      step("bad", { returns: Schema.Void }, Effect.gen(function* () {
        while (!existsSync(dir + "/gate")) yield* Effect.sleep("10 millis");
        if (!existsSync(dir + "/fixed")) return yield* Effect.fail("not yet");
      })),
    ], { concurrency: "unbounded" });
    return Option.getOrNull(sent);
  }),
);
"#;

#[tokio::test]
async fn a_signal_to_a_paused_run_is_kept_for_the_resume() {
    let Some(mut world) = world_of(SIBLING).await else {
        return;
    };
    let run = world.start("k").await;
    world.says_waiting_for(&run, "sib").await;
    world.open();
    world.reaches(&run, "paused").await;
    let address = Address::Run {
        run_id: run.clone(),
        wait: "sib".to_owned(),
    };
    let sent = world
        .engine
        .signal_from(address, json!("x"), "sib-x".to_owned(), None)
        .await
        .unwrap();
    assert_eq!(sent, Delivery::Delivered);
    world.restart().await;
    assert_eq!(world.status(&run).await, "paused", "the signal ran it on");
    std::fs::write(world.home.path().join("fixed"), "").unwrap();
    world.engine.resume(&run).await.unwrap();
    world.reaches(&run, "completed").await;
    assert_eq!(world.result(&run).await, json!("x"));
}

//! What the sweep deletes: old skipped runs, and nothing that is live, waits,
//! was invoked or invoked.

use std::sync::Arc;
use std::time::Duration;

use serde_json::json;
use talia_contracts::ServerSettings;
use talia_kernel::SettingsReader;
use talia_store::Query as _;

use super::{World, world_of};
use crate::store::One;

const OLD: &str = r#"const { workflow, ask, invoke, skip } = T3;
const payload = Schema.Struct({ dir: Schema.String, what: Schema.String });

const child = workflow(
  "child",
  { version: 1, payload },
  Effect.fn(function* ({ what }) {
    if (what === "parent of a waiting one") yield* ask("go", { title: "Go?", choices: ["yes"] });
    yield* skip("child");
  }),
);

export default [
  workflow(
    "t",
    { version: 1, payload },
    Effect.fn(function* ({ dir, what }) {
      if (what === "wait") {
        yield* ask("go", { title: "Go?", choices: ["yes"] });
        return;
      }
      if (what.startsWith("parent")) yield* invoke("sub", child, { dir, what });
      yield* skip(what);
    }),
  ),
  child,
];
"#;

struct Keeps(u64);

impl SettingsReader for Keeps {
    fn current(&self) -> Arc<ServerSettings> {
        let kept = json!({ "workflowSkippedRunsKept": self.0 });
        Arc::new(serde_json::from_value(kept).unwrap())
    }
}

impl World {
    async fn does(&self, what: &str, status: &str) -> String {
        let mut input = self.input();
        input["what"] = json!(what);
        let run = self.engine.start("t", input, what).await.unwrap();
        self.reaches(&run, status).await;
        // Runs of one instant have no order to keep the newest by.
        self.clock.advance(Duration::from_secs(1)).await;
        run
    }

    async fn all(&self) -> Vec<String> {
        self.store
            .read(|conn| -> talia_store::Result<_> {
                let rows: Vec<One> = conn.all(
                    "SELECT workflow || ':' || idempotency_key FROM workflow_runs \
                     WHERE workflow = 't' ORDER BY 1",
                    [],
                )?;
                Ok(rows.into_iter().map(|row| row.0).collect())
            })
            .await
            .unwrap()
    }

    async fn count(&self, sql: &'static str) -> usize {
        self.store
            .read(move |conn| -> talia_store::Result<_> {
                let rows: Vec<One> = conn.all(sql, [])?;
                Ok(rows.len())
            })
            .await
            .unwrap()
    }
}

#[tokio::test]
async fn old_skipped_runs_are_deleted_and_no_live_waiting_invoked_or_invoking_one() {
    let Some(mut world) = world_of(OLD).await else {
        return;
    };
    world.settings = Some(Arc::new(Keeps(1)));
    world.restart().await;

    let old = world.does("old", "skipped").await;
    world.does("older too", "skipped").await;
    let waiting = world.does("wait", "waiting").await;
    world.does("parent", "skipped").await;
    world.does("parent of a waiting one", "waiting").await;
    world.does("newest", "skipped").await;
    // A run of `child` that nothing invoked, newer than the invoked ones.
    let mut input = world.input();
    input["what"] = json!("alone");
    let alone = world.engine.start("child", input, "alone").await.unwrap();
    world.reaches(&alone, "skipped").await;

    // Not an hour old: nothing goes.
    world.engine.sweep().await.unwrap();
    assert_eq!(world.all().await.len(), 6);

    world.clock.advance(Duration::from_secs(61 * 60)).await;
    world.restart().await;
    world.engine.sweep().await.unwrap();
    assert_eq!(
        world.all().await,
        [
            "t:newest",
            "t:parent",
            "t:parent of a waiting one",
            "t:wait"
        ]
    );
    let steps_left = "SELECT run_id FROM workflow_steps \
         WHERE run_id NOT IN (SELECT run_id FROM workflow_runs)";
    assert_eq!(world.count(steps_left).await, 0);
    // The invoked runs, one of them still asking.
    let children = "SELECT run_id FROM workflow_runs WHERE parent_run_id IS NOT NULL";
    assert_eq!(world.count(children).await, 2);
    assert_eq!(world.status(&waiting).await, "waiting");

    // The same start again does not do it again, also after a restart.
    world.restart().await;
    let mut input = world.input();
    input["what"] = json!("old");
    let again = world.engine.start("t", input, "old").await.unwrap_err();
    assert!(
        again
            .to_string()
            .contains("was skipped and has since been deleted"),
        "{again}"
    );
    assert!(world.engine.seen("t", "old").await.unwrap());
    let gone = world.engine.row(&old).await.unwrap();
    assert!(gone.is_none());

    // Keeping none takes the newest too, and still nothing else.
    world.settings = Some(Arc::new(Keeps(0)));
    world.restart().await;
    world.engine.sweep().await.unwrap();
    assert_eq!(
        world.all().await,
        ["t:parent", "t:parent of a waiting one", "t:wait"]
    );
    assert_eq!(world.count(children).await, 2);
    assert_eq!(world.status(&waiting).await, "waiting");
}

//! What the sweep deletes: old skipped runs, and nothing that is live, waits,
//! was invoked or invoked.

use std::sync::Arc;
use std::time::Duration;

use serde_json::json;
use talia_contracts::ServerSettings;
use talia_kernel::SettingsReader;
use talia_store::{Options, Query as _, StateDir, Store};

use super::{World, world_of};
use crate::prune::prune_skipped;
use crate::runs;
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

/// The settings: whether workflows are on, and how many skipped runs are kept.
struct Keeps(bool, u64);

impl SettingsReader for Keeps {
    fn current(&self) -> Arc<ServerSettings> {
        let held = json!({ "workflowsEnabled": self.0, "workflowSkippedRunsKept": self.1 });
        Arc::new(serde_json::from_value(held).unwrap())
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
    world.outside.settings = Some(Arc::new(Keeps(true, 1)));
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
    // Nothing is deleted while the settings do not say workflows are on.
    world.outside.settings = Some(Arc::new(Keeps(false, 0)));
    world.restart().await;
    world.engine.sweep().await.unwrap();
    assert_eq!(world.all().await.len(), 6);

    world.outside.settings = Some(Arc::new(Keeps(true, 1)));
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
    world.outside.settings = Some(Arc::new(Keeps(true, 0)));
    world.restart().await;
    world.engine.sweep().await.unwrap();
    assert_eq!(
        world.all().await,
        ["t:parent", "t:parent of a waiting one", "t:wait"]
    );
    assert_eq!(world.count(children).await, 2);
    assert_eq!(world.status(&waiting).await, "waiting");
}

/// Skipped runs as the engine leaves them, without a program to run: each with
/// a step, a mark, a reference, a journal row and a preview.
async fn left_by_hand(store: &Store, runs: &'static [(&str, &str, u32)]) {
    store
        .write(move |tx| -> talia_store::Result<()> {
            for (run_id, workflow, second) in runs {
                let at = format!("1970-01-01T00:00:{second:02}.000Z");
                tx.run(
                    "INSERT INTO workflow_runs (run_id, workflow, version, engine_tag, \
                     idempotency_key, title, status, started_at, updated_at, ended_at, \
                     engine_pruned_at) \
                     VALUES (?1, ?2, 1, ?2, ?1, ?1, 'skipped', ?3, ?3, ?3, ?3)",
                    [*run_id, *workflow, at.as_str()],
                )?;
                for sql in [
                    "INSERT INTO workflow_steps (run_id, name, kind, status, started_at) \
                     VALUES (?1, 's', 'step', 'completed', '')",
                    "INSERT INTO workflow_marks (run_id, name, count) VALUES (?1, 'm', 1)",
                    "INSERT INTO workflow_run_references (run_id, kind, key, address_json, \
                     title, steps_json, origin, noted_at) \
                     VALUES (?1, 'link', 'k', '{}', 't', '[]', 'o', '')",
                    "INSERT INTO talia_workflow_journal (run_id, action, value_json) \
                     VALUES (?1, 'begun', 'null')",
                    "INSERT INTO workflow_run_result_previews (run_id, preview_json) \
                     VALUES (?1, 'null')",
                ] {
                    tx.run(sql, [*run_id])?;
                }
            }
            Ok(())
        })
        .await
        .unwrap();
}

/// The runs that have a row in `table`.
async fn holding(store: &Store, table: &'static str) -> Vec<String> {
    store
        .read(move |conn| -> talia_store::Result<_> {
            let sql = format!("SELECT run_id FROM {table} ORDER BY run_id");
            let rows: Vec<One> = conn.all(&sql, [])?;
            Ok(rows.into_iter().map(|row| row.0).collect())
        })
        .await
        .unwrap()
}

#[tokio::test]
async fn runs_of_one_instant_go_by_their_order_and_workflows_share_the_limit() {
    let home = tempfile::tempdir().unwrap();
    let state = StateDir::new(home.path().join("userdata"));
    let store = Store::open(Options::new(state)).await.unwrap();
    runs::prepare(&store).await.unwrap();
    // a1, a2 and a3 started in one instant, in that order.
    left_by_hand(
        &store,
        &[
            ("a1", "a", 1),
            ("a2", "a", 1),
            ("a3", "a", 1),
            ("b1", "b", 2),
            ("b2", "b", 3),
            ("b3", "b", 4),
        ],
    )
    .await;

    // Each workflow keeps its newest; one sweep takes three over both.
    assert!(prune_skipped(&store, 1, 3).await.unwrap().is_some());
    let left = holding(&store, "workflow_runs").await;
    assert_eq!(left, ["a3", "b2", "b3"]);
    assert!(prune_skipped(&store, 1, 3).await.unwrap().is_some());
    assert!(prune_skipped(&store, 1, 3).await.unwrap().is_none());

    // What is a neighbour's stays, in every table that held it.
    for table in [
        "workflow_runs",
        "workflow_steps",
        "workflow_marks",
        "workflow_run_references",
        "talia_workflow_journal",
        "workflow_run_result_previews",
    ] {
        assert_eq!(holding(&store, table).await, ["a3", "b3"], "{table}");
    }
    let kept = "SELECT idempotency_key FROM workflow_opened_run_receipts ORDER BY 1";
    let keys = store
        .read(move |conn| -> talia_store::Result<_> {
            let rows: Vec<One> = conn.all(kept, [])?;
            Ok(rows.into_iter().map(|row| row.0).collect::<Vec<_>>())
        })
        .await
        .unwrap();
    assert_eq!(keys, ["a1", "a2", "b1", "b2"]);
}

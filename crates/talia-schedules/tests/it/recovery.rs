//! What a start makes of the rows a stopped server left (`recovery.json`).

use serde_json::{Value, json};

use crate::support::{Bench, millis, settled, thread};

#[tokio::test]
async fn interrupted_runs_end_as_upstream() {
    let restarts: Value =
        serde_json::from_str(include_str!("../recovery.json")).expect("recovery.json");
    for restart in restarts.as_array().expect("restarts") {
        let zone = restart["zone"].as_str().expect("a zone");
        let bench = Bench::new(zone, millis(&restart["now"])).await;
        let seed = json!({"id": "thread-1", "projectId": "project-a"});
        bench.add_thread(thread(&seed, "2026-05-01T08:00:00.000Z"));
        let rows = |key: &str| restart[key].as_array().expect("rows").as_slice();
        bench.insert("scheduled_tasks", rows("before")).await;
        bench
            .insert("orchestration_command_receipts", rows("receipts"))
            .await;
        bench
            .insert("orchestration_v2_projection_threads", rows("threads"))
            .await;

        let mut changes = bench.schedules.changes();
        bench.schedules.recover().await;
        let ended = settled(&bench, &mut changes, &restart["after"]).await;
        assert_eq!(ended, Ok(()), "{}", restart["name"]);
        bench.schedules.shutdown().await;
    }
}

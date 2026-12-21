//! Every step of `upstream/scenario.mjs`: the answers, then the rows, events,
//! receipts and settings they leave.

use anyhow::{Result, anyhow, ensure};
use serde_json::{Value, json};
use talia_app::RpcError;
use talia_store::rusqlite::types::ValueRef;
use talia_store::rusqlite::{self, Connection};

use crate::fixture::{Server, recorded};

/// The rows of a query as `node:sqlite` returns them.
fn table(conn: &Connection, sql: &str) -> rusqlite::Result<Vec<Value>> {
    let mut statement = conn.prepare(sql)?;
    let names: Vec<String> = statement
        .column_names()
        .into_iter()
        .map(str::to_owned)
        .collect();
    let rows = statement.query_map([], |row| {
        let mut object = serde_json::Map::new();
        for (index, name) in names.iter().enumerate() {
            let value = match row.get_ref(index)? {
                ValueRef::Integer(number) => json!(number),
                ValueRef::Real(number) => json!(number),
                ValueRef::Text(text) => json!(String::from_utf8_lossy(text)),
                ValueRef::Null | ValueRef::Blob(_) => Value::Null,
            };
            object.insert(name.clone(), value);
        }
        Ok(Value::Object(object))
    })?;
    rows.collect()
}

/// JSON columns are compared as text, so blanking works on the whole row. Event
/// ids are random upstream.
fn without_event_ids(mut rows: Vec<Value>) -> Vec<Value> {
    for row in &mut rows {
        if let Some(id) = row.get_mut("event_id") {
            *id = json!("event:{uuid}");
        }
    }
    rows
}

async fn answer(server: &Server, step: &Value) -> Result<Value> {
    let payload = server.filled(&step["call"])?;
    let answer = match server.mutate(payload).await {
        Ok(project) => json!({ "success": project }),
        Err(RpcError::Fail(failure)) => json!({ "failure": failure }),
        Err(error) => return Err(anyhow!("{error}")),
    };
    server.blanked(&answer)
}

async fn bootstrap(server: &Server, step: &Value) -> Result<Value> {
    let mut input = server.filled(&step["bootstrap"])?;
    input["type"] = json!("project.create");
    let done = server
        .projects
        .bootstrap(&serde_json::from_value(input)?)
        .await?;
    server.blanked(&json!({
        "project": serde_json::to_value(done.project.to_project()?)?,
        "created": done.created,
    }))
}

#[tokio::test]
async fn answers_and_rows_are_upstreams() -> Result<()> {
    let expected = recorded()?;
    let server = Server::new("a", false).await?;
    for (index, step) in expected["steps"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
    {
        server
            .clock
            .set_millis(step["at"].as_i64().unwrap_or_default())
            .await;
        if step.get("threads").is_some() {
            server.seed(&step["threads"]).await?;
            continue;
        }
        let got = if step.get("call").is_some() {
            answer(&server, step).await?
        } else {
            bootstrap(&server, step).await?
        };
        ensure!(
            got == step["result"],
            "step {index} {}\n     got {got}\nupstream {}",
            step["call"],
            step["result"],
        );
    }

    let (projects, events, receipts) = server
        .store
        .read(|conn| {
            Ok::<_, talia_store::Error>((
                table(
                    conn,
                    "SELECT * FROM projection_projects ORDER BY project_id",
                )?,
                table(
                    conn,
                    "SELECT * FROM orchestration_events WHERE aggregate_kind = 'project' \
                     ORDER BY sequence",
                )?,
                table(
                    conn,
                    "SELECT * FROM orchestration_command_receipts ORDER BY command_id",
                )?,
            ))
        })
        .await?;
    let rows = &expected["rows"];
    let got = server.blanked(&json!(projects))?;
    assert_eq!(got, rows["projects"]);
    let got = server.blanked(&json!(without_event_ids(events)))?;
    assert_eq!(got, rows["events"]);
    // The threads' receipts are the engine's to write.
    let upstream: Vec<&Value> = rows["receipts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|receipt| receipt["aggregate_kind"] == "project")
        .collect();
    let got = server.blanked(&json!(receipts))?;
    assert_eq!(got, json!(upstream));
    let settings = json!(
        *server
            .settings
            .entries
            .lock()
            .map_err(|_| anyhow!("lock"))?
    );
    assert_eq!(settings, expected["overrides"]);

    // The threads go in upstream's order.
    let mut thread_receipts: Vec<&Value> = rows["receipts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|receipt| receipt["aggregate_kind"] == "thread")
        .collect();
    thread_receipts.sort_by_key(|receipt| receipt["result_sequence"].as_i64());
    let deleted = server.threads.deleted.lock().map_err(|_| anyhow!("lock"))?;
    assert_eq!(
        json!(*deleted),
        json!(
            thread_receipts
                .iter()
                .map(|receipt| &receipt["aggregate_id"])
                .collect::<Vec<_>>()
        )
    );
    Ok(())
}

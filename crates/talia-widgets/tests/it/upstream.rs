//! The cases of `tests/upstream/cases.json`, against what upstream's own
//! service answered and stored for them.

use std::path::Path;

use serde_json::{Value, json};
use std::time::Duration;
use talia_contracts_rpc::HomeWidgetApplyEditsInput;
use talia_store::Query as _;
use talia_store::rusqlite::Row;
use talia_widgets::{WidgetError, Widgets};

use crate::support::Server;

fn read(path: &str) -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/upstream")
        .join(path);
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn named(text: &str, ids: &[String]) -> String {
    let mut text = text.to_owned();
    // The longer numbers first, so that `$1` does not eat into `$12`.
    for (at, id) in ids.iter().enumerate().rev() {
        text = text.replace(&format!("${}", at + 1), id);
    }
    text
}

fn answered(result: Result<Value, WidgetError>) -> Value {
    match result {
        Ok(value) => json!({ "ok": value }),
        Err(error) => json!({ "error": error.wire() }),
    }
}

struct Stored(Value);

impl talia_store::FromRow for Stored {
    fn from_row(row: &Row<'_>) -> talia_store::rusqlite::Result<Self> {
        Ok(Self(json!({
            "widget_id": row.get::<_, String>(0)?,
            "title": row.get::<_, String>(1)?,
            "elements_json": row.get::<_, String>(2)?,
            "thread_id": row.get::<_, Option<String>>(3)?,
            "created_at": row.get::<_, String>(4)?,
            "updated_at": row.get::<_, String>(5)?,
        })))
    }
}

async fn run(steps: &[Value]) -> (Vec<Value>, Vec<Value>) {
    let server = Server::start().await;
    let (store, env) = server.needs();
    let widgets = Widgets::new(store, env);
    let mut ids: Vec<String> = Vec::new();
    let mut answers = Vec::new();
    for step in steps {
        let text = |key: &str| step[key].as_str().map(|text| named(text, &ids));
        if let Some(millis) = step["advance"].as_u64() {
            server.clock.advance(Duration::from_millis(millis)).await;
        } else if let Some(sql) = text("sql") {
            server.sql(sql).await;
        } else if step["list"] == true {
            let list = widgets.list().await;
            answers.push(answered(list.map(|widgets| json!({ "widgets": widgets }))));
        } else if let Some(id) = text("delete") {
            answers.push(answered(widgets.delete(id).await));
        } else if let Some(edits) = step.get("edits") {
            let mut edits = edits.clone();
            edits["id"] = named(edits["id"].as_str().unwrap(), &ids).into();
            let edits: HomeWidgetApplyEditsInput = serde_json::from_value(edits).unwrap();
            answers.push(answered(widgets.apply_edits(edits).await));
        } else {
            let repeat = step["repeat"].as_u64();
            let id = text("id");
            for _ in 0..repeat.unwrap_or(1) {
                let thread = step["thread"].as_str().map(str::to_owned);
                let result = widgets.set(id.clone(), step["set"].clone(), thread).await;
                if id.is_none()
                    && let Ok(widget) = &result
                {
                    ids.push(widget["id"].as_str().unwrap().to_owned());
                }
                if repeat.is_none() {
                    answers.push(answered(result));
                }
            }
        }
    }
    let rows = server
        .store
        .read(|conn| -> Result<Vec<Stored>, talia_store::Error> {
            conn.all("SELECT * FROM home_widgets ORDER BY widget_id", [])
        })
        .await
        .unwrap();
    (answers, rows.into_iter().map(|row| row.0).collect())
}

#[tokio::test]
async fn answers_and_stores_as_upstream_does() {
    for case in read("cases.json").as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let mut expected = read(&format!("expected/{name}.json"));
        // talia logs the SQL or decoding error upstream also sends.
        for answer in expected["answers"].as_array_mut().unwrap() {
            if let Some(error) = answer.get_mut("error").and_then(Value::as_object_mut) {
                error.shift_remove("cause");
            }
        }
        let (answers, rows) = run(case["steps"].as_array().unwrap()).await;
        let expected_answers = expected["answers"].as_array().unwrap();
        assert_eq!(answers.len(), expected_answers.len(), "{name}");
        for (at, (got, want)) in answers.iter().zip(expected_answers).enumerate() {
            // As text, so that the order of the keys counts too.
            assert_eq!(got.to_string(), want.to_string(), "{name}, answer {at}");
        }
        assert_eq!(
            Value::from(rows).to_string(),
            expected["rows"].to_string(),
            "{name}, rows"
        );
    }
}

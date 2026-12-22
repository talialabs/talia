//! `server.listTextGeneratorModels`, against what upstream answered and sent to
//! the same model API (`tests/oracle/generators.mjs`).

use std::sync::Arc;

use anyhow::{Context as _, Result};
use serde_json::{Value, json};
use talia_app::RpcError;
use talia_telemetry::Machine;

use super::Server;
use super::web::Web;

#[tokio::test]
async fn models_are_listed_and_tried_as_upstream_does() -> Result<()> {
    let recorded: Value = serde_json::from_str(include_str!("../fixtures/generators.json"))?;
    let replies = recorded["replies"].clone();
    let web = Web::start(Arc::new(move |path: &str| {
        let reply = &replies[path];
        let status = reply[0].as_u64().and_then(|code| u16::try_from(code).ok());
        let body = match &reply[1] {
            Value::String(text) => text.clone(),
            Value::Null => "{}".to_owned(),
            body => body.to_string(),
        };
        Some((status.unwrap_or(418), body))
    }))
    .await?;
    let spare = std::net::TcpListener::bind("127.0.0.1:0")?;
    let closed = spare.local_addr()?.port().to_string();
    drop(spare);
    let port = web.port.to_string();
    let fill = |value: &Value| -> Result<Value> {
        let text = value.to_string();
        let text = text.replace("{port}", &port).replace("{closed}", &closed);
        Ok(serde_json::from_str(&text)?)
    };
    let blank = |value: &Value| -> Result<Value> {
        let text = value.to_string();
        let text = text.replace(&port, "{port}").replace(&closed, "{closed}");
        Ok(serde_json::from_str(&text)?)
    };
    let settings = json!({ "textGenerators": fill(&recorded["textGenerators"])? });
    let server = Server::with_settings(Machine::current(), settings)?;

    for case in recorded["cases"].as_array().context("no cases")? {
        let input = fill(&case["input"])?;
        let answer = match server.call("server.listTextGeneratorModels", input).await {
            Ok(success) => json!({ "success": success }),
            Err(RpcError::Fail(failure)) => json!({ "failure": failure }),
            Err(other) => panic!("{other:?}"),
        };
        assert_eq!(blank(&answer)?, case["answer"], "{}", case["input"]);
        let received = blank(&json!(web.received()))?;
        assert_eq!(received, case["received"], "{}", case["input"]);
    }
    Ok(())
}

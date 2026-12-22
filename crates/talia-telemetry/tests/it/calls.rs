use anyhow::{Context as _, Result};
use serde_json::{Value, json};
use talia_telemetry::Machine;

use super::{Server, recorded};

#[tokio::test]
async fn the_modes_a_folder_rules_out_are_upstreams() -> Result<()> {
    let server = Server::new(Machine::current())?;
    let recorded = recorded();
    for case in recorded["limits"].as_array().context("no cases")? {
        let folder = case["folder"].as_str().context("no folder")?;
        let input = json!({ "instanceId": case["instanceId"], "cwd": server.root.join(folder) });
        let answered = server
            .call("server.getProviderRuntimeModeLimits", input)
            .await?;
        assert_eq!(answered, case["exit"]["value"], "{case}");
    }
    Ok(())
}

#[tokio::test]
async fn a_report_is_answered_as_upstream_answers_it() -> Result<()> {
    let server = Server::new(Machine::current())?;
    assert_eq!(server.look().await?, recorded()["activity"]["value"]);
    assert_eq!(recorded()["activity"]["_tag"], Value::from("Success"));
    Ok(())
}

//! `server.getNpmRelease`, against what upstream answered with the same
//! scripted `npm` and the same registry (`tests/oracle/npm.mjs`).

use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, Result};
use serde_json::{Value, json};
use talia_app::RpcError;
use talia_telemetry::Machine;

use super::Server;
use super::web::Web;

fn registry(path: &str) -> Option<(u16, String)> {
    let (status, body) = match path {
        "/t3/latest" => (
            200,
            r#"{"name":"t3","version":"2.0.0","t3code":{"databaseMigration":9}}"#,
        ),
        "/t3/nightly" => (200, r#"{"name":"t3","version":"2.0.1-nightly.1"}"#),
        "/t3/1.0.0" => (404, r#""version not found: 1.0.0""#),
        "/t3/2.0.0" => (500, "broken"),
        "/t3/3.0.0" => (200, "<html>"),
        _ => (301, ""),
    };
    Some((status, body.to_owned()))
}

fn recorded() -> Value {
    serde_json::from_str(include_str!("../fixtures/npm.json")).expect("the recording is JSON")
}

fn write_npm(folder: &Path, script: &str) -> Result<()> {
    let npm = folder.join("npm");
    std::fs::write(&npm, script)?;
    Ok(std::fs::set_permissions(
        &npm,
        std::fs::Permissions::from_mode(0o755),
    )?)
}

fn server(programs: &Path, registry: u16) -> Result<Server> {
    Server::new(Machine {
        programs: format!("{}:/usr/bin:/bin", programs.display()).into(),
        registry: format!("http://127.0.0.1:{registry}"),
        ..Machine::current()
    })
}

/// The answer as the recording writes it.
async fn release(server: &Server, spec: &str) -> Value {
    let input = json!({ "spec": spec });
    match server.call("server.getNpmRelease", input).await {
        Ok(release) => json!({ "spec": spec, "success": release }),
        Err(RpcError::Fail(error)) => json!({ "spec": spec, "failure": error }),
        Err(other) => panic!("{other:?}"),
    }
}

async fn check(server: &Server, cases: &Value) -> Result<()> {
    for case in cases.as_array().context("no cases")? {
        let spec = case["spec"].as_str().context("no spec")?;
        assert_eq!(&release(server, spec).await, case);
    }
    Ok(())
}

#[tokio::test]
async fn npm_is_asked_and_read_as_upstream_does() -> Result<()> {
    let recorded = recorded();
    let folder = tempfile::tempdir()?;
    write_npm(
        folder.path(),
        recorded["script"].as_str().context("no script")?,
    )?;
    let web = Web::start(Arc::new(registry)).await?;
    let server = server(folder.path(), web.port)?;
    check(&server, &recorded["withNpm"]).await?;
    let asked = || std::fs::read_to_string(folder.path().join("npm.asked"));
    let first = asked()?;
    assert_eq!(first.lines().next(), recorded["argv"].as_str());
    assert_eq!(web.received(), Vec::<Value>::new());

    // A release found is kept for a minute, a failure not at all.
    release(&server, "latest").await;
    release(&server, "3.0.0").await;
    assert_eq!(asked()?, first);
    release(&server, "4.0.0").await;
    server.clock.advance(Duration::from_secs(61)).await;
    release(&server, "latest").await;
    assert_eq!(asked()?.lines().count(), first.lines().count() + 2);
    Ok(())
}

#[tokio::test]
async fn without_npm_the_registry_is_asked() -> Result<()> {
    let recorded = recorded();
    let empty = tempfile::tempdir()?;
    let web = Web::start(Arc::new(registry)).await?;
    let server = Server::new(Machine {
        programs: empty.path().into(),
        registry: format!("http://127.0.0.1:{}", web.port),
        ..Machine::current()
    })?;
    check(&server, &recorded["without"]).await?;
    let paths: Vec<Value> = web
        .received()
        .iter()
        .map(|request| request["path"].clone())
        .collect();
    let asked = recorded["asked"].as_array().context("no requests")?;
    let asked: Vec<Value> = asked
        .iter()
        .filter_map(|url| url.as_str()?.split_once("npmjs.org"))
        .map(|(_, path)| json!(path))
        .collect();
    assert_eq!(paths, asked);
    Ok(())
}

#[tokio::test]
async fn an_npm_that_does_not_end_is_given_up_after_fifteen_seconds() -> Result<()> {
    let folder = tempfile::tempdir()?;
    let marked = folder.path().join("npm.asked");
    write_npm(
        folder.path(),
        "#!/bin/sh\necho $$ > \"$0.asked\"\nexec sleep 600\n",
    )?;
    let server = Arc::new(server(folder.path(), 1)?);
    let asking = Arc::clone(&server);
    let call = tokio::spawn(async move { release(&asking, "latest").await });
    let pid = loop {
        let text = std::fs::read_to_string(&marked).unwrap_or_default();
        if let Some(pid) = text.strip_suffix('\n') {
            break pid.to_owned();
        }
        tokio::task::yield_now().await;
    };
    server.clock.advance(Duration::from_secs(15)).await;
    let answer = call.await?;
    assert_eq!(
        answer["failure"]["reason"],
        "npm could not complete the lookup."
    );
    // It is not left behind.
    let stat = format!("/proc/{pid}/stat");
    while std::fs::read_to_string(&stat).is_ok_and(|stat| !stat.contains(") Z")) {
        tokio::task::yield_now().await;
    }
    Ok(())
}

//! The reads one part of a page asks for, against what upstream asked GitHub
//! and answered (`record.sh parts`).

use serde_json::{Value, json};
use talia_contracts::OrchestrationProjectShell;

use crate::list::{against_recording, project};

#[tokio::test]
async fn parts_of_a_page_are_read_as_upstream_reads_them() -> anyhow::Result<()> {
    let recorded = include_str!("../upstream/expected/parts.json");
    let projects = vec![
        project("app", "Acme/App")?,
        project("tool", "Acme/Tool")?,
        project("copy", "Acme/App")?,
    ];
    against_recording(
        recorded,
        projects,
        |listing, mut input| {
            Box::pin(async move {
                let method = input
                    .as_object_mut()
                    .and_then(|input| input.remove("method"));
                match method.as_ref().and_then(Value::as_str) {
                    Some("diffFileContents") => listing.diff_file_contents(&input).await,
                    Some("threadComments") => listing.thread_comments(&input).await,
                    _ => listing.filter_options(&input).await,
                }
            })
        },
        |_| {},
    )
    .await
}

#[tokio::test]
async fn an_account_is_named_and_verified_as_upstream_does_it() -> anyhow::Result<()> {
    // A project of a company's host, and one of another forge.
    let elsewhere = project_of("ent", "github", "acme.ghe.com", "Acme/Ent")?;
    let projects = vec![
        project("app", "Acme/App")?,
        project("tool", "Acme/Tool")?,
        elsewhere.clone(),
        project_of("lab", "gitlab", "gitlab.com", "Acme/Lab")?,
    ];
    routed(include_str!("../upstream/expected/routing.json"), projects).await?;
    let without = include_str!("../upstream/expected/routing_elsewhere.json");
    // One whose folder names no repository.
    let mut bare = serde_json::to_value(project("bare", "Acme/Bare")?)?;
    bare["repositoryIdentity"] = Value::Null;
    routed(without, vec![elsewhere, serde_json::from_value(bare)?]).await
}

fn project_of(
    id: &str,
    provider: &str,
    host: &str,
    repository: &str,
) -> anyhow::Result<OrchestrationProjectShell> {
    let mut shell = serde_json::to_value(project(id, repository)?)?;
    let identity = &mut shell["repositoryIdentity"];
    identity["canonicalKey"] = json!(format!("{host}/{}", repository.to_lowercase()));
    identity["locator"]["remoteUrl"] = json!(format!("https://{host}/{repository}.git"));
    identity["provider"] = json!(provider);
    Ok(serde_json::from_value(shell)?)
}

async fn routed(recorded: &str, projects: Vec<OrchestrationProjectShell>) -> anyhow::Result<()> {
    against_recording(
        recorded,
        projects,
        |listing, mut input| {
            Box::pin(async move {
                let method = input
                    .as_object_mut()
                    .and_then(|input| input.remove("method"));
                match method.as_ref().and_then(Value::as_str) {
                    Some("routing") => listing.routing(&input).await,
                    Some("routingIdentity") => listing.routing_identity(&input).await,
                    _ => listing.verify_route(&input).await.map(|_| Value::Null),
                }
            })
        },
        |_| {},
    )
    .await
}

#[tokio::test]
async fn changed_lines_are_counted_by_kind_as_upstream_counts_them() -> anyhow::Result<()> {
    let recorded = include_str!("../upstream/expected/breakdown.json");
    against_recording(
        recorded,
        vec![project("app", "Acme/App")?],
        |listing, input| Box::pin(async move { listing.change_breakdown(&input).await }),
        |_| {},
    )
    .await
}

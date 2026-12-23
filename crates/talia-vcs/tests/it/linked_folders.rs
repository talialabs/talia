//! What an agent is granted when a folder of its project has become a link.

use anyhow::{Context as _, Result, anyhow};
use serde_json::{Value, json};
use talia_model::ProjectId;
use talia_provider::Workspace;

use crate::fixture::Server;

/// A project in `$ROOT/shop` that tracks `$ROOT/<name>` for each of `tracked`.
async fn shop(setup: &str, tracked: &[&str]) -> Result<Server> {
    let server = Server::new(json!({})).await?;
    server.sh(&format!("git init -q shop\n{setup}"))?;
    let tracked: Vec<Value> = tracked
        .iter()
        .map(|name| {
            let base = name.rsplit('/').next().unwrap_or(name);
            json!({ "path": format!("{}/{name}", server.root), "name": base })
        })
        .collect();
    server.project("p", "shop", &json!(tracked)).await?;
    Ok(server)
}

async fn told(server: &Server, worktree: Option<&str>) -> Result<Workspace> {
    let project = ProjectId::new("p")?;
    let told = server.folders.for_thread(&project, worktree).await;
    told.map_err(|error| anyhow!("{error}"))
}

fn roots(server: &Server, names: &[&str]) -> Vec<String> {
    let names = names.iter();
    names
        .map(|name| format!("{}/{name}", server.root))
        .collect()
}

/// Puts a link to `$ROOT/<to>` where `$ROOT/<folder>` is, as an agent may.
fn replace(server: &Server, folder: &str, to: &str) -> Result<()> {
    let root = &server.root;
    server.sh(&format!("rm -rf {folder}; ln -s {root}/{to} {folder}"))
}

#[tokio::test]
async fn a_folder_in_the_project_that_now_leads_outside_is_not_granted() -> Result<()> {
    let server = shop("mkdir shop/notes lib home", &["shop/notes", "lib"]).await?;
    assert_eq!(
        told(&server, None).await?.extra_roots,
        roots(&server, &["lib"])
    );

    replace(&server, "shop/notes", "home")?;
    let after = told(&server, None).await?;
    assert_eq!(after.extra_roots, roots(&server, &["lib"]));
    let listed: Vec<_> = after.folders.iter().map(|it| it.name.as_str()).collect();
    assert_eq!(listed, ["notes", "lib"]);
    Ok(())
}

#[tokio::test]
async fn a_folder_inside_a_granted_one_that_now_leads_outside_is_not_granted() -> Result<()> {
    // The inner one comes first: the order does not matter.
    let server = shop("mkdir -p a/b home", &["a/b", "a"]).await?;
    let before = told(&server, None).await?;
    // Writable with `a`, and a name the agent could make a link meanwhile.
    assert_eq!(before.extra_roots, roots(&server, &["a"]));
    assert_eq!(before.nested_roots, roots(&server, &["a/b"]));

    replace(&server, "a/b", "home")?;
    let after = told(&server, None).await?;
    assert_eq!(after.extra_roots, roots(&server, &["a"]));
    assert_eq!(after.nested_roots, Vec::<String>::new());
    assert_eq!(after.folders.len(), 2);
    Ok(())
}

#[tokio::test]
async fn a_link_that_stays_where_the_agent_may_write_adds_nothing() -> Result<()> {
    let setup = "mkdir shop/real lib; ln -s real shop/in; ln -s ../lib shop/out";
    let server = shop(setup, &["shop/in", "shop/out", "lib"]).await?;
    let told = told(&server, None).await?;
    assert_eq!(told.extra_roots, roots(&server, &["lib"]));
    Ok(())
}

#[tokio::test]
async fn a_folder_a_person_tracked_outside_keeps_both_of_its_names() -> Result<()> {
    let setup = "mkdir lib data shop/notes home; ln -s data alias";
    let server = shop(setup, &["lib", "alias", "shop/notes"]).await?;
    let granted = roots(&server, &["lib", "alias", "data"]);
    assert_eq!(told(&server, None).await?.extra_roots, granted);

    // A folder that now holds the person's link says nothing about who made it.
    replace(&server, "shop/notes", "")?;
    assert_eq!(told(&server, None).await?.extra_roots, granted);
    Ok(())
}

/// `alias` is the person's own link, so where it leads is known to be writable
/// only after the folders without a link: the second look.
#[tokio::test]
async fn a_folder_inside_a_linked_one_that_now_leads_outside_is_not_granted() -> Result<()> {
    let server = shop(
        "mkdir -p data/b home; ln -s data alias",
        &["alias", "data/b"],
    )
    .await?;
    let granted = roots(&server, &["alias", "data"]);
    assert_eq!(told(&server, None).await?.extra_roots, granted);

    replace(&server, "data/b", "home")?;
    assert_eq!(told(&server, None).await?.extra_roots, granted);
    Ok(())
}

#[tokio::test]
async fn every_link_of_a_chain_counts() -> Result<()> {
    let setup = "mkdir data more; ln -s data two; ln -s two one; \
         ln -s ../more shop/mid; ln -s shop/mid far";
    let server = shop(setup, &["one", "far"]).await?;
    let told = told(&server, None).await?;
    // `far` goes through a link that the agent may change.
    assert_eq!(told.extra_roots, roots(&server, &["one", "data"]));
    Ok(())
}

#[tokio::test]
async fn a_checkout_of_a_task_folder_that_became_a_link_is_not_granted() -> Result<()> {
    let setup = "for n in shop/api lib; do git init -q $n; done\n\
         for n in shop shop/api lib; do git -C $n commit -q --allow-empty -m one; done\n\
         mkdir home";
    let server = shop(setup, &["shop/api", "lib"]).await?;
    let create = json!({
        "cwd": format!("{}/shop", server.root),
        "refName": "main", "newRefName": "feature", "path": null,
    });
    let made = server.call("vcs.createWorktree", create).await;
    let made = made["value"]["worktree"]["path"].as_str().context("made")?;
    let before = told(&server, Some(made)).await?;
    let checkout = |name: &str| {
        let folder = before.folders.iter().find(|it| it.name == name);
        folder.map(|it| it.path.clone()).context("a checkout")
    };
    // `lib` sits beside the thread's folder, `api` inside it.
    let (lib, api) = (checkout("lib")?, checkout("api")?);
    assert_eq!(before.extra_roots, std::slice::from_ref(&lib));

    for folder in [&lib, &api] {
        server.sh(&format!(
            "rm -rf {folder}; ln -s {}/home {folder}",
            server.root
        ))?;
    }
    let after = told(&server, Some(made)).await?;
    assert_eq!(after.extra_roots, Vec::<String>::new());
    assert_eq!(after.folders.len(), before.folders.len());
    Ok(())
}

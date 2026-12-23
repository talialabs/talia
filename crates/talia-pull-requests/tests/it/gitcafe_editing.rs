//! The edits of a `GitCafe` pull request and the menus beside them, against
//! what upstream asked and answered for the same scripted replies
//! (`upstream/gitcafe_editing.mjs`).

use std::sync::Arc;

use serde_json::{Value, json};
use talia_pull_requests::Listing;

use crate::bitbucket::comparable;
use crate::fake::Fake;
use crate::gitcafe::{Stand, TOKEN, line, listing, sent};

fn recorded() -> anyhow::Result<Value> {
    let text = include_str!("../upstream/expected/gitcafe_editing.json");
    Ok(serde_json::from_str(text)?)
}

async fn call(listing: &Arc<Listing>, method: &str, input: &Value) -> Value {
    let said = match method {
        "reviewerCandidates" | "labelCandidates" => listing.choices(method, input).await,
        "filterOptions" => listing.filter_options(input).await,
        _ => listing.act(method, input).await.map(|_| Value::Null),
    };
    match said {
        Ok(found) => json!({ "ok": found }),
        Err(error) => json!({ "error": error }),
    }
}

/// The requests that change something, in no order.
fn written<'a>(lines: impl Iterator<Item = &'a String>) -> Vec<&'a String> {
    let mut kept: Vec<_> = lines.filter(|line| !line.starts_with("GET ")).collect();
    kept.sort();
    kept
}

/// The case asks only what upstream asked, with the token, writes what it
/// wrote, each once, and answers what it answered.
async fn check(case: &Value) -> anyhow::Result<()> {
    let name = case["name"].as_str().unwrap();
    let method = case["method"].as_str().unwrap();
    let fake = Fake::start().await?;
    let stand = Stand::new(std::slice::from_ref(case));
    let listing = listing(&fake, &stand)?;

    let said = call(&listing, method, &case["input"]).await;

    assert!(!said.to_string().contains(TOKEN), "{name}");
    let seen = stand.take();
    for one in &seen {
        assert!(one.url.starts_with("https://git.cafe/api/"), "{name}");
        assert_eq!(one.authorization, format!("Bearer {TOKEN}"), "{name}");
    }
    let ours: Vec<String> = seen
        .iter()
        .map(|one| line(&one.method, &one.url, one.body.as_ref()))
        .collect();
    let theirs: Vec<String> = case["asked"]
        .as_array()
        .unwrap()
        .iter()
        .map(|one| {
            let method = one["method"].as_str().unwrap();
            line(method, one["url"].as_str().unwrap(), sent(one).as_ref())
        })
        .collect();
    let unknown: Vec<_> = ours.iter().filter(|one| !theirs.contains(one)).collect();
    assert!(unknown.is_empty(), "{name}: {unknown:#?}");
    assert_eq!(written(ours.iter()), written(theirs.iter()), "{name}");
    assert_eq!(
        comparable(method, said),
        comparable(method, case["answer"].clone()),
        "{name}"
    );
    Ok(())
}

async fn check_those(wanted: impl Fn(&str) -> bool) -> anyhow::Result<()> {
    let recorded = recorded()?;
    let cases = recorded["cases"].as_array().unwrap();
    for case in cases {
        if wanted(case["method"].as_str().unwrap()) {
            check(case).await?;
        }
    }
    Ok(())
}

#[tokio::test]
async fn a_gitcafe_repository_offers_its_labels_and_authors_as_upstream_does() -> anyhow::Result<()>
{
    check_those(|method| method == "filterOptions").await
}

#[tokio::test]
async fn each_edit_on_gitcafe_is_upstreams() -> anyhow::Result<()> {
    check_those(|method| method != "filterOptions").await
}

/// Upstream's answers to the pages of the recorded host, where what a viewer
/// may do is compared.
fn pages() -> anyhow::Result<Value> {
    let text = include_str!("../upstream/expected/gitcafe.json");
    Ok(serde_json::from_str(text)?)
}

#[tokio::test]
async fn each_gitcafe_viewer_is_offered_the_edits_upstream_offers() -> anyhow::Result<()> {
    let (recorded, pages) = (recorded()?, pages()?);
    let cases = pages["pages"].as_array().unwrap();
    let detail = cases.iter().find(|case| case["name"] == "one pull request");
    let detail = detail.unwrap();
    for viewer in recorded["viewers"].as_array().unwrap() {
        let name = viewer["name"].as_str().unwrap();
        let fake = Fake::start().await?;
        let stand = Stand::new(cases);
        stand.answers("/repos/acme/web/pulls/4", 200, |mut pull| {
            for (field, value) in viewer["over"].as_object().into_iter().flatten() {
                pull[field] = value.clone();
            }
            pull
        });
        let listing = listing(&fake, &stand)?;

        let said = listing.detail(&detail["input"]).await;

        let said = said.map_err(|error| anyhow::anyhow!("{name}: {error}"))?;
        for (may, theirs) in viewer["permissions"].as_object().unwrap() {
            assert_eq!(said["viewerPermissions"][may], *theirs, "{name}: {may}");
        }
        let theirs = &detail["answer"]["ok"]["capabilities"];
        for part in ["reactions", "mentions", "labels", "reviewers", "edit"] {
            assert_eq!(said["capabilities"][part], theirs[part], "{name}: {part}");
        }
    }
    Ok(())
}

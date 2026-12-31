//! Repositories a list has no row for. GitHub's search says nothing of one it
//! does not index, so each is asked about once: a few at a time, beside
//! everything else the list waits for, and not again for an hour
//! (`GitHubPullRequestProvider.unresolvedBySearch`).

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Result, anyhow};
use serde_json::{Value, json};
use talia_app::Want;
use talia_prims::ManualClock;
use talia_pull_requests::Listing;
use talia_shell::ProjectShells;

use crate::branch::git_driver;
use crate::fake::{Answer, Fake, Held, NOW, Seen};
use crate::list::{Projects, project};

/// Repositories without an open pull request: more than are asked about at once.
const QUIET: [&str; 6] = [
    "acme/q1", "acme/q2", "acme/q3", "acme/q4", "acme/q5", "acme/q6",
];
const MERGEABILITY: &str = "PullRequestMergeability";

fn row(repository: &str, mergeable: &str) -> Value {
    json!({
        "__typename": "PullRequest",
        "id": format!("PR_{repository}"),
        "number": 7,
        "title": "Tides",
        "url": format!("https://github.com/{repository}/pull/7"),
        "author": { "__typename": "User", "login": "octo", "avatarUrl": "", "name": null },
        "headRefName": "tides",
        "baseRefName": "main",
        "state": "OPEN",
        "isDraft": false,
        "mergeable": mergeable,
        "reviewDecision": null,
        "latestReviews": { "nodes": [] },
        "createdAt": "2026-01-01T00:00:00Z",
        "updatedAt": "2026-01-02T00:00:00Z",
        "mergedAt": null,
        "repository": { "nameWithOwner": repository },
        "reviewRequests": { "nodes": [] },
        "labels": { "nodes": [] },
        "commits": { "nodes": [] },
    })
}

/// The repository a request asks search about, if it is that question.
fn asked_about(seen: &Seen) -> Option<&'static str> {
    let q = seen.body["variables"]["q"].as_str()?;
    let about = |name: &&str| q.ends_with(&format!(" repo:{name}"));
    QUIET
        .into_iter()
        .find(about)
        .filter(|_| !q.contains("is:open"))
}

fn answer(seen: &Seen) -> Answer {
    let node = |now: &Value| {
        let mut now = now.clone();
        now["mergeable"] = json!("MERGEABLE");
        now
    };
    let search = |nodes: Vec<Value>| {
        json!({ "data": { "search": {
            "pageInfo": { "hasNextPage": false, "endCursor": null },
            "nodes": nodes,
        } } })
    };
    Answer::ok(&match (seen.operation(), asked_about(seen)) {
        ("/user", _) => json!({ "login": "octo", "id": 1 }),
        (MERGEABILITY, _) => json!({ "data": { "nodes": [node(&row("acme/app", ""))] } }),
        (_, Some(quiet)) => search(vec![row(quiet, "MERGEABLE")]),
        _ => search(vec![row("acme/app", "UNKNOWN")]),
    })
}

struct World {
    /// Its clock is the client's, and stands: no request is given up.
    fake: Fake,
    /// The list's own.
    clock: ManualClock,
    listing: Arc<Listing>,
}

impl World {
    async fn new() -> Result<Self> {
        let fake = Fake::start().await?;
        fake.server.handle(|seen| Some(answer(seen)));
        let clock = ManualClock::at(NOW);
        let mut projects = vec![project("app", "acme/app")?];
        for (at, name) in QUIET.into_iter().enumerate() {
            projects.push(project(&format!("q{at}"), name)?);
        }
        let listing = Arc::new(Listing::new(
            fake.github(),
            git_driver(fake.dir.path()),
            Want::ready(Arc::new(Projects(projects)) as Arc<dyn ProjectShells>),
            Arc::new(clock.clone()),
        ));
        Ok(Self {
            fake,
            clock,
            listing,
        })
    }

    fn list(&self, involvement: &str) -> tokio::task::JoinHandle<Result<Value, Value>> {
        let listing = Arc::clone(&self.listing);
        let input = json!({ "state": "open", "involvement": involvement, "limit": 50 });
        tokio::spawn(async move { listing.list(&input).await })
    }

    /// Lets the pause before GitHub is asked about mergeability pass, once
    /// `lists` lists are in it.
    async fn pass_the_pause(&self, lists: usize) {
        while self.clock.sleepers() < lists {
            tokio::task::yield_now().await;
        }
        self.clock.advance(Duration::from_millis(350)).await;
    }

    fn times_asked_about(&self) -> Vec<usize> {
        let seen = self.fake.server.seen();
        let asked: Vec<&str> = seen.iter().filter_map(asked_about).collect();
        let times = |name: &&str| asked.iter().filter(|one| *one == name).count();
        QUIET.iter().map(times).collect()
    }
}

async fn arrives(held: &mut Held, what: &str) -> Result<()> {
    let arrived = tokio::time::timeout(Duration::from_secs(20), &mut held.arrived).await;
    arrived.map_err(|_| anyhow!("{what} waits for an answer it does not need"))??;
    Ok(())
}

fn rows(listed: Result<Value, Value>) -> Result<Vec<Value>> {
    let listed = listed.map_err(|error| anyhow!("{error}"))?;
    assert_eq!(listed["errors"], json!([]));
    Ok(listed["entries"].as_array().cloned().unwrap_or_default())
}

#[tokio::test]
async fn quiet_repositories_are_asked_about_side_by_side() -> Result<()> {
    let world = World::new().await?;
    let server = &world.fake.server;
    let mut held: Vec<Held> = QUIET[..4]
        .iter()
        .map(|&name| server.hold(move |seen| asked_about(seen) == Some(name)))
        .collect();
    let mut mergeability = server.hold(|seen| seen.operation() == MERGEABILITY);
    let list = world.list("all");
    for (held, name) in held.iter_mut().zip(QUIET) {
        arrives(held, name).await?;
    }
    // The mergeability of the rows is asked for with all four unanswered.
    let pause = tokio::time::timeout(Duration::from_secs(20), world.pass_the_pause(1));
    pause.await?;
    arrives(&mut mergeability, "mergeability").await?;
    // And no more than four at once.
    assert_eq!(world.times_asked_about(), [1, 1, 1, 1, 0, 0]);

    held.into_iter().for_each(Held::release);
    mergeability.release();
    let rows = rows(list.await?)?;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["mergeability"], "mergeable");
    assert_eq!(world.times_asked_about(), [1; 6]);
    Ok(())
}

#[tokio::test]
async fn lists_read_at_once_ask_about_a_quiet_repository_once() -> Result<()> {
    let world = World::new().await?;
    let server = &world.fake.server;
    let mut first = server.hold(|seen| asked_about(seen) == Some(QUIET[0]));
    let lists = [world.list("all"), world.list("authored")];
    arrives(&mut first, "the first question").await?;
    // Both lists have their rows and are at the questions now.
    let pause = tokio::time::timeout(Duration::from_secs(20), world.pass_the_pause(2));
    pause.await?;
    first.release();
    for list in lists {
        assert_eq!(rows(list.await?)?.len(), 1);
    }
    assert_eq!(world.times_asked_about(), [1; 6]);
    Ok(())
}

/// Every write, push and press of "Refresh" forgets the lists.
#[tokio::test]
async fn a_list_read_again_does_not_ask_about_quiet_repositories_again() -> Result<()> {
    let world = World::new().await?;
    for _ in 0..2 {
        let list = world.list("all");
        world.pass_the_pause(1).await;
        assert_eq!(rows(list.await?)?.len(), 1);
        world.listing.invalidate();
    }
    assert_eq!(world.times_asked_about(), [1; 6]);
    let seen = world.fake.server.seen();
    let searches = seen
        .iter()
        .filter(|seen| seen.operation().starts_with("PullRequestSearch"))
        .count();
    assert_eq!(searches, QUIET.len() + 2);

    // After an hour it is not known any more.
    world.clock.advance(Duration::from_secs(60 * 60)).await;
    let list = world.list("all");
    world.pass_the_pause(1).await;
    assert_eq!(rows(list.await?)?.len(), 1);
    assert_eq!(world.times_asked_about(), [2; 6]);
    Ok(())
}

//! The required checks the watch's read of GitHub says are still missing, from
//! rulesets and branch protection, and how long a branch's names are held.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use serde_json::{Value, json};
use talia_app::Want;
use talia_pull_requests::Listing;
use talia_shell::ProjectShells;

use crate::branch::git_driver;
use crate::fake::{Answer, Fake};
use crate::list::{Projects, project};

/// What the host is to say of the base branch.
#[derive(Clone)]
struct Branch {
    /// Whether the detail's read shows any rule on required checks.
    ruled: bool,
    refused: bool,
}

/// A pull request whose head lists "Agent policy" and the status
/// "ci/legacy", on a branch that also requires "Check".
fn answer(ruled: bool) -> Value {
    let rules = match ruled {
        true => json!([{ "type": "REQUIRED_STATUS_CHECKS", "parameters": {
            "__typename": "RequiredStatusChecksParameters",
        } }]),
        false => json!([]),
    };
    json!({ "data": { "repository": {
        "mergeCommitAllowed": true, "squashMergeAllowed": true, "rebaseMergeAllowed": true,
        "autoMergeAllowed": true, "viewerPermission": "WRITE",
        "pullRequest": {
            "number": 7, "title": "A change", "url": "https://github.com/Acme/App/pull/7",
            "body": "", "state": "OPEN", "isDraft": false, "mergeable": "MERGEABLE",
            "createdAt": "2026-01-01T00:00:00Z", "updatedAt": "2026-01-01T00:00:00Z",
            "headRefName": "feature", "baseRefName": "main",
            "headRefOid": "1111111111111111111111111111111111111111",
            "author": { "__typename": "User", "login": "octo" },
            "reviewRequests": { "nodes": [] }, "labels": { "nodes": [] },
            "commits": { "nodes": [{ "commit": { "statusCheckRollup": {
                "state": "SUCCESS",
                "contexts": { "nodes": [
                    { "__typename": "CheckRun", "name": "Agent policy", "status": "COMPLETED",
                      "conclusion": "SUCCESS", "isRequired": true },
                    { "__typename": "StatusContext", "context": "ci/legacy", "state": "SUCCESS",
                      "isRequired": true },
                ], "pageInfo": { "hasNextPage": false, "endCursor": null } },
            } } }] },
            "baseRef": {
                "compare": { "behindBy": 0 },
                "rules": { "nodes": rules, "pageInfo": { "hasNextPage": false, "endCursor": null } },
                "refUpdateRule": null,
            },
        },
    } } })
}

/// One page of the branch's requirements, the second when `after` asks for it.
fn requirements(after: &Value) -> Value {
    let (classic, checks, next) = match after.is_null() {
        true => (
            json!(["ci/legacy"]),
            json!([{ "context": "Agent policy" }]),
            Some("two"),
        ),
        false => (json!(["ci/legacy"]), json!([{ "context": "Check" }]), None),
    };
    json!({ "data": { "repository": { "ref": {
        "refUpdateRule": { "requiredStatusCheckContexts": classic },
        "rules": {
            "nodes": [
                { "parameters": { "__typename": "PullRequestParameters" } },
                { "parameters": {
                    "__typename": "RequiredStatusChecksParameters",
                    "requiredStatusChecks": checks,
                } },
            ],
            "pageInfo": { "hasNextPage": next.is_some(), "endCursor": next },
        },
    } } } })
}

struct World {
    fake: Fake,
    branch: Arc<Mutex<Branch>>,
    listing: Arc<Listing>,
}

impl World {
    async fn new(branch: Branch) -> anyhow::Result<Self> {
        let fake = Fake::start().await?;
        let branch = Arc::new(Mutex::new(branch));
        let said = Arc::clone(&branch);
        fake.server.handle(move |seen| {
            let said = said.lock().unwrap_or_else(PoisonError::into_inner).clone();
            Some(match seen.body["operationName"].as_str() {
                Some("PullRequestCore") => Answer::ok(&answer(said.ruled)),
                Some("PullRequestRequiredChecks") if said.refused => Answer::ok(&json!({
                    "data": { "repository": null },
                    "errors": [{ "type": "FORBIDDEN", "message": "Not yours" }],
                })),
                Some("PullRequestRequiredChecks") => {
                    Answer::ok(&requirements(&seen.body["variables"]["after"]))
                }
                _ if seen.path == "/user" => Answer::ok(&json!({ "id": 1, "login": "octo" })),
                _ => Answer::ok(&json!({ "total_count": 0, "workflow_runs": [] })),
            })
        });
        let shells: Arc<dyn ProjectShells> = Arc::new(Projects(vec![project("app", "Acme/App")?]));
        let listing = Arc::new(Listing::new(
            fake.github(),
            git_driver(fake.dir.path()),
            Want::ready(shells),
            Arc::new(fake.clock.clone()),
        ));
        Ok(Self {
            fake,
            branch,
            listing,
        })
    }

    fn set(&self, ruled: bool, refused: bool) {
        *self.branch.lock().unwrap_or_else(PoisonError::into_inner) = Branch { ruled, refused };
    }

    /// The watch's read: what it says is missing, and how many times the
    /// branch's requirements were asked for during it.
    async fn read(&self) -> anyhow::Result<(Value, usize)> {
        self.fake.server.take_seen();
        let input = json!({ "projectId": "app", "repository": "Acme/App", "number": 7 });
        let detail = self.listing.fresh_detail(&input).await;
        let detail = detail.map_err(|e| anyhow::anyhow!("{}", e.why()))?;
        let asked = self.fake.server.take_seen();
        let asked = asked
            .iter()
            .filter(|seen| seen.body["operationName"] == "PullRequestRequiredChecks")
            .count();
        Ok((detail["missingRequiredChecks"].clone(), asked))
    }

    /// Whether the watch's read says that the names could not be read.
    async fn unread(&self) -> anyhow::Result<bool> {
        let input = json!({ "projectId": "app", "repository": "Acme/App", "number": 7 });
        let detail = self.listing.fresh_detail(&input).await;
        let detail = detail.map_err(|e| anyhow::anyhow!("{}", e.why()))?;
        Ok(detail["requiredChecksUnread"] == true)
    }

    async fn wait(&self, seconds: u64) {
        self.fake.clock.advance(Duration::from_secs(seconds)).await;
    }
}

const RULED: Branch = Branch {
    ruled: true,
    refused: false,
};

#[tokio::test]
async fn a_required_check_that_is_not_listed_is_said_to_the_watch_alone() -> anyhow::Result<()> {
    let world = World::new(RULED).await?;
    // Two pages, asked once and then held.
    assert_eq!(world.read().await?, (json!(["Check"]), 2));
    assert_eq!(world.read().await?, (json!(["Check"]), 0));
    let input = json!({ "projectId": "app", "repository": "Acme/App", "number": 7 });
    let page = world.listing.detail(&input).await;
    let page = page.map_err(|e| anyhow::anyhow!("{e}"))?;
    assert_eq!(page.get("missingRequiredChecks"), None);

    world.wait(601).await;
    assert_eq!(world.read().await?, (json!(["Check"]), 2));
    // A read that fails keeps what was known, and is tried again in a minute.
    world.set(true, true);
    world.wait(601).await;
    assert_eq!(world.read().await?, (json!(["Check"]), 1));
    assert_eq!(world.read().await?, (json!(["Check"]), 0));
    world.wait(61).await;
    assert_eq!(world.read().await?, (json!(["Check"]), 1));
    Ok(())
}

#[tokio::test]
async fn names_that_could_not_be_read_are_said_to_be_unread() -> anyhow::Result<()> {
    // No rule to require anything: nothing is even asked.
    let world = World::new(Branch {
        ruled: false,
        refused: false,
    })
    .await?;
    assert_eq!(world.read().await?, (Value::Null, 0));
    assert!(!world.unread().await?);

    let world = World::new(Branch {
        ruled: true,
        refused: true,
    })
    .await?;
    assert_eq!(world.read().await?, (Value::Null, 1));
    // Held for a minute, and still said.
    assert!(world.unread().await?);
    world.set(true, false);
    world.wait(61).await;
    assert_eq!(world.read().await?, (json!(["Check"]), 2));
    assert!(!world.unread().await?);
    // Names read once stand when a later read fails.
    world.set(true, true);
    world.wait(601).await;
    assert!(!world.unread().await?);
    Ok(())
}

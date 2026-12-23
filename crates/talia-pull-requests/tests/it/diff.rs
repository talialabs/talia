//! The diff of a pull request against what upstream asked GitHub and answered
//! (`record.sh diff`).

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use serde_json::{Value, json};
use talia_app::Want;
use talia_pull_requests::Listing;
use talia_shell::ProjectShells;

use crate::branch::git_driver;
use crate::detail::replaying;
use crate::fake::{Answer, Fake, Seen};
use crate::list::{Projects, against_recording, project};

#[tokio::test]
async fn a_diff_is_read_as_upstream_reads_it() -> anyhow::Result<()> {
    let recorded = include_str!("../upstream/expected/diff.json");
    against_recording(
        recorded,
        vec![project("app", "Acme/App")?],
        |listing, input| Box::pin(async move { listing.diff(&input).await }),
        |_| {},
    )
    .await
}

const HEAD: &str = "1111111111111111111111111111111111111111";
const PUSHED: &str = "3333333333333333333333333333333333333333";

/// What the branch is at: GitHub's `updatedAt` once it moved, and the patch.
#[derive(Default)]
struct Branch {
    updated: Option<&'static str>,
}

/// Pull request 7 as recorded, but for what a push changes, its patch, and
/// one of its commits as recorded.
fn pushable(
    branch: Arc<Mutex<Branch>>,
) -> anyhow::Result<impl FnMut(&Seen) -> Option<Answer> + use<>> {
    let mut detail = replaying("an open one with checks, reviewers and labels")?;
    let recorded: Vec<Value> =
        serde_json::from_str(include_str!("../upstream/expected/diff.json"))?;
    let case = recorded
        .into_iter()
        .find(|case| case["name"] == "one commit");
    let commit = case.unwrap_or_default()["exchanges"].clone();
    Ok(move |seen: &Seen| {
        let updated = branch
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .updated;
        let head = updated.map_or(HEAD, |_| PUSHED);
        if seen.header("accept") == Some("application/vnd.github.diff") {
            let patch = format!("diff --git a/one b/one\n@@ -1 +1 @@\n+{head}\n");
            return Some(Answer {
                status: 200,
                headers: Vec::new(),
                body: patch,
            });
        }
        let recorded = commit.as_array().into_iter().flatten().find(|exchange| {
            let request = &exchange["request"];
            request["path"] == seen.path.as_str() && request["body"] == seen.body
        });
        if let Some(exchange) = recorded {
            return Some(Answer::ok(&exchange["reply"]["body"]));
        }
        // Asked as recorded, answered with the new head.
        let mut asked = seen.clone();
        asked.path = asked.path.replace(PUSHED, HEAD);
        asked.body = serde_json::from_str(&asked.body.to_string().replace(PUSHED, HEAD)).ok()?;
        let mut answer = detail(&asked)?;
        if let Some(updated) = updated {
            let mut body: Value = serde_json::from_str(&answer.body).ok()?;
            if let Some(at) = body.pointer_mut("/data/repository/pullRequest/updatedAt") {
                *at = json!(updated);
            }
            answer.body = body.to_string().replace(HEAD, PUSHED);
            answer.headers.clear();
        }
        Some(answer)
    })
}

/// How often the whole patch and a commit's were asked for since last time.
fn patches(fake: &Fake) -> (usize, usize) {
    let seen = fake.server.take_seen();
    let diffs = seen
        .iter()
        .filter(|one| one.header("accept") == Some("application/vnd.github.diff"));
    let commits = seen.iter().filter(|one| one.path.contains("/commits/"));
    (diffs.count(), commits.count())
}

async fn patch_of(listing: &Arc<Listing>, input: &Value) -> anyhow::Result<String> {
    let found = listing.diff(input).await;
    let found = found.map_err(|error| anyhow::anyhow!("{error}"))?;
    Ok(found["patch"].as_str().unwrap_or_default().to_owned())
}

async fn listing(branch: &Arc<Mutex<Branch>>) -> anyhow::Result<(Fake, Arc<Listing>)> {
    let fake = Fake::start().await?;
    fake.server.handle(pushable(Arc::clone(branch))?);
    let shells: Arc<dyn ProjectShells> = Arc::new(Projects(vec![project("app", "Acme/App")?]));
    let listing = Listing::new(
        fake.github(),
        git_driver(fake.dir.path()),
        Want::ready(shells),
        Arc::new(fake.clock.clone()),
    );
    Ok((fake, Arc::new(listing)))
}

#[tokio::test]
async fn a_diff_is_read_again_once_the_detail_has_seen_a_push() -> anyhow::Result<()> {
    let branch = Arc::new(Mutex::new(Branch::default()));
    let (fake, listing) = listing(&branch).await?;
    let input = json!({ "projectId": "app", "repository": "Acme/App", "number": 7 });
    let strict = json!({
        "projectId": "app", "repository": "Acme/App", "number": 7, "allowStale": false,
    });
    let detail = async || {
        let found = listing.detail(&strict).await;
        found.map_err(|error| anyhow::anyhow!("{error}"))
    };

    let one_commit = json!({
        "projectId": "app", "repository": "Acme/App", "number": 7, "commit": "1111111",
    });

    detail().await?;
    fake.clock.advance(Duration::from_secs(61)).await;
    assert!(patch_of(&listing, &input).await?.contains(HEAD));
    let committed = patch_of(&listing, &one_commit).await?;
    assert_eq!(patches(&fake), (1, 1));
    // The detail is read again and nothing has changed: the held patch.
    detail().await?;
    assert!(patch_of(&listing, &input).await?.contains(HEAD));
    assert_eq!(patches(&fake), (0, 0));

    branch
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .updated = Some("2030-01-01T00:00:00Z");
    fake.clock.advance(Duration::from_secs(61)).await;
    detail().await?;
    assert!(patch_of(&listing, &input).await?.contains(PUSHED));
    assert_eq!(patches(&fake), (1, 0));
    // A commit's diff is what it was.
    assert_eq!(patch_of(&listing, &one_commit).await?, committed);
    assert_eq!(patches(&fake), (0, 0));
    Ok(())
}

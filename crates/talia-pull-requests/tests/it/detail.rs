//! One pull request, its checks and its preview against what upstream asked
//! GitHub and answered (`record.sh detail`).

use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use talia_app::Want;
use talia_pull_requests::Listing;
use talia_shell::ProjectShells;

use crate::branch::git_driver;
use crate::fake::{Answer, Fake, Seen};
use crate::list::{Projects, against_recording, project};

#[tokio::test]
async fn a_pull_request_is_read_as_upstream_reads_it() -> anyhow::Result<()> {
    let recorded = include_str!("../upstream/expected/detail.json");
    against_recording(
        recorded,
        vec![project("app", "Acme/App")?],
        |listing, mut input| {
            Box::pin(async move {
                let method = input
                    .as_object_mut()
                    .and_then(|input| input.remove("method"));
                match method.as_ref().and_then(Value::as_str) {
                    Some("checks") => listing.checks(&input).await,
                    Some("preview") => listing.preview(&input).await,
                    _ => listing.detail(&input).await,
                }
            })
        },
        |answer: &mut Value| {
            if let Some(detail) = answer.pointer_mut("/ok")
                && detail.get("observedAt").is_some()
            {
                detail["observedAt"] = json!(0);
            }
        },
    )
    .await
}

/// What the recorded case `name` answers, request by request, with an `etag`
/// on the REST reads that answers 304 when asked with it.
pub(crate) fn replaying(name: &str) -> anyhow::Result<impl FnMut(&Seen) -> Option<Answer> + use<>> {
    let recorded: Vec<Value> =
        serde_json::from_str(include_str!("../upstream/expected/detail.json"))?;
    let case = recorded.into_iter().find(|case| case["name"] == name);
    let exchanges = case.unwrap_or_default()["exchanges"].clone();
    Ok(move |seen: &Seen| {
        let exchange = exchanges.as_array()?.iter().find(|exchange| {
            let request = &exchange["request"];
            request["path"] == seen.path.as_str() && request["body"] == seen.body
        })?;
        if seen.header("if-none-match") == Some("\"one\"") {
            return Some(Answer {
                status: 304,
                headers: Vec::new(),
                body: String::new(),
            });
        }
        Some(Answer {
            status: 200,
            headers: vec![("etag".to_owned(), "\"one\"".to_owned())],
            body: exchange["reply"]["body"].to_string(),
        })
    })
}

fn asked(fake: &Fake) -> Vec<String> {
    let seen = fake.server.take_seen();
    seen.iter()
        .map(|seen| match seen.body["operationName"].as_str() {
            Some(operation) => operation.to_owned(),
            None => seen.path.split('?').next().unwrap_or_default().to_owned(),
        })
        .collect()
}

/// A page's polls: what the detail read seeds, what a later one asks again,
/// and that an unchanged list of runs is not paid for twice.
#[tokio::test]
async fn checks_stand_for_a_while_and_runs_are_asked_conditionally() -> anyhow::Result<()> {
    let fake = Fake::start().await?;
    fake.server
        .handle(replaying("the checks of one with runs that wait")?);
    let shells: Arc<dyn ProjectShells> = Arc::new(Projects(vec![project("app", "Acme/App")?]));
    let listing = Arc::new(Listing::new(
        fake.github(),
        git_driver(fake.dir.path()),
        Want::ready(shells),
        Arc::new(fake.clock.clone()),
    ));
    let input = json!({ "projectId": "app", "repository": "Acme/App", "number": 7 });

    let detail = listing
        .detail(&input)
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    asked(&fake);
    let checks = listing
        .checks(&input)
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    let preview = listing
        .preview(&input)
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    assert_eq!(asked(&fake), Vec::<String>::new());
    assert_eq!(checks["checks"], detail["checks"]);
    assert_eq!(checks["observedAt"], detail["observedAt"]);
    assert_eq!(preview["title"], detail["title"]);
    assert_eq!(preview.as_object().map(serde_json::Map::len), Some(9));

    fake.clock.advance(Duration::from_secs(16)).await;
    let again = listing
        .checks(&input)
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    assert_eq!(again["checks"], detail["checks"]);
    let seen = fake.server.seen();
    let unfinished = seen.iter().find(|seen| seen.path.ends_with("per_page=100"));
    assert_eq!(
        unfinished.and_then(|seen| seen.header("if-none-match")),
        Some("\"one\"")
    );
    let mut asked = asked(&fake);
    asked.sort();
    assert_eq!(
        asked,
        [
            "/repos/Acme/App/actions/runs",
            "/repos/Acme/App/actions/runs",
            "PullRequestCore",
            "PullRequestHeads",
        ]
    );
    Ok(())
}

/// A refusal is remembered, so the next read does not ask for it first.
#[tokio::test]
async fn what_a_login_is_refused_is_not_asked_for_again() -> anyhow::Result<()> {
    let fake = Fake::start().await?;
    fake.server
        .handle(replaying("neither the checks nor a requested team")?);
    let shells: Arc<dyn ProjectShells> = Arc::new(Projects(vec![project("app", "Acme/App")?]));
    let listing = Arc::new(Listing::new(
        fake.github(),
        git_driver(fake.dir.path()),
        Want::ready(shells),
        Arc::new(fake.clock.clone()),
    ));
    let input = json!({ "projectId": "app", "repository": "Acme/App", "number": 7 });
    let cores = |fake: &Fake| {
        let seen = fake.server.take_seen();
        seen.iter()
            .filter(|seen| seen.body["operationName"] == "PullRequestCore")
            .map(|seen| {
                let asked = &seen.body["variables"];
                (
                    asked["detailedChecks"] == true,
                    asked["requestedReviewers"] == 100,
                )
            })
            .collect::<Vec<_>>()
    };

    listing
        .detail(&input)
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    assert_eq!(cores(&fake), [(true, true), (false, false)]);
    listing.invalidate();
    listing
        .detail(&input)
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    assert_eq!(cores(&fake), [(false, false)]);
    fake.clock.advance(Duration::from_secs(601)).await;
    listing.invalidate();
    listing
        .detail(&input)
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    assert_eq!(cores(&fake), [(true, true), (false, false)]);
    Ok(())
}

/// A page asks for the pull request and its checks at once.
#[tokio::test]
async fn what_is_asked_for_at_once_is_read_once() -> anyhow::Result<()> {
    let fake = Fake::start().await?;
    fake.server
        .handle(replaying("the checks of one with runs that wait")?);
    let shells: Arc<dyn ProjectShells> = Arc::new(Projects(vec![project("app", "Acme/App")?]));
    let listing = Arc::new(Listing::new(
        fake.github(),
        git_driver(fake.dir.path()),
        Want::ready(shells),
        Arc::new(fake.clock.clone()),
    ));
    let input = json!({ "projectId": "app", "repository": "Acme/App", "number": 7 });

    let (detail, checks, again) = tokio::join!(
        listing.detail(&input),
        listing.checks(&input),
        listing.detail(&input)
    );
    let detail = detail.map_err(|e| anyhow::anyhow!("{e}"))?;
    let checks = checks.map_err(|e| anyhow::anyhow!("{e}"))?;
    assert_eq!(again.map_err(|e| anyhow::anyhow!("{e}"))?, detail);
    assert_eq!(checks["checks"], detail["checks"]);
    let asked = asked(&fake);
    let cores = asked.iter().filter(|name| *name == "PullRequestCore");
    assert_eq!(cores.count(), 1, "{asked:?}");
    Ok(())
}

/// A page open through a rate limit keeps showing what it showed.
#[tokio::test]
async fn a_failed_read_gives_what_was_seen_last_unless_told_not_to() -> anyhow::Result<()> {
    let fake = Fake::start().await?;
    fake.server
        .handle(replaying("the checks of one with runs that wait")?);
    let shells: Arc<dyn ProjectShells> = Arc::new(Projects(vec![project("app", "Acme/App")?]));
    let listing = Arc::new(Listing::new(
        fake.github(),
        git_driver(fake.dir.path()),
        Want::ready(shells),
        Arc::new(fake.clock.clone()),
    ));
    let input = json!({ "projectId": "app", "repository": "Acme/App", "number": 7 });
    let first = listing
        .detail(&input)
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;

    fake.server.handle(|_| {
        Some(Answer {
            status: 500,
            headers: Vec::new(),
            body: json!({ "message": "Broken" }).to_string(),
        })
    });
    fake.clock.advance(Duration::from_secs(61)).await;
    let again = listing
        .detail(&input)
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    assert_eq!(again, first);

    let mut now = input.clone();
    now["allowStale"] = json!(false);
    let refused = listing.detail(&now).await.err().unwrap_or_default();
    assert_eq!(refused["_tag"], "PullRequestOperationError");
    assert_eq!(refused["operation"], "detail");
    Ok(())
}

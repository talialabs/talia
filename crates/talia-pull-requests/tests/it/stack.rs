//! What the recorded tool calls (`talia-mcp`, `forge-stack.json`) do not reach
//! of acting on a stack: the merge GitHub never finishes, and what only the web
//! app asks for.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use serde_json::{Value, json};
use talia_app::Want;
use talia_prims::Clock;
use talia_prims::clock::Sleep;
use talia_pull_requests::Listing;
use talia_pull_requests::github::{GhProcess, GitHub, GitHubConfig, NoSettings};
use talia_shell::ProjectShells;

use crate::branch::git_driver;
use crate::fake::{Answer, Fake, NOW};
use crate::list::{Projects, project};

/// A clock on which the waits between two polls pass at once, and no request
/// times out.
#[derive(Clone, Default)]
struct Waits(Arc<Mutex<Vec<Duration>>>);

impl Waits {
    fn passed(&self) -> Vec<Duration> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

impl Clock for Waits {
    fn now_millis(&self) -> i64 {
        let passed: Duration = self.passed().iter().sum();
        NOW + i64::try_from(passed.as_millis()).unwrap()
    }

    fn monotonic(&self) -> Duration {
        self.passed().iter().sum()
    }

    fn sleep(&self, duration: Duration) -> Sleep {
        if duration > Duration::from_secs(10) {
            return Box::pin(std::future::pending());
        }
        let mut passed = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        passed.push(duration);
        Box::pin(std::future::ready(()))
    }
}

/// Pull request 7 on the branch of 6, both open, in stack 3. A merge of it
/// stays pending for ever.
async fn stacked() -> anyhow::Result<(Fake, Listing, Waits)> {
    let fake = Fake::start().await?;
    let sha = "1".repeat(40);
    let of = sha.clone();
    fake.server.handle(move |seen| {
        let layer = |number: u64| {
            json!({
                "number": number,
                "state": "open",
                "head": { "ref": format!("feature/{number}"), "sha": of },
            })
        };
        let name = seen.body["query"].as_str().map(|query| {
            let after = query.split_once(' ').map_or("", |(_, rest)| rest);
            after.split(['(', ' ', '{']).next().unwrap_or_default()
        });
        let data = |data: Value| Answer::ok(&json!({ "data": data }));
        Some(match name {
            Some("PullRequestBaseMergeRules") => data(json!({ "repository": {
                "mergeCommitAllowed": true,
                "squashMergeAllowed": true,
                "rebaseMergeAllowed": true,
                "ref": null,
            }})),
            Some("DisableStackAutoMerge") => data(json!({ "disablePullRequestAutoMerge": null })),
            Some(_) => data(json!({ "repository": {
                "viewerPermission": "WRITE",
                "autoMergeAllowed": true,
                "pullRequest": {
                    "id": "PR_7",
                    "viewerCanUpdate": true,
                    "headRepository": { "viewerPermission": "WRITE" },
                },
            }})),
            None if seen.path.contains("/stacks?") => Answer::ok(&json!([{
                "number": 3,
                "url": "https://api.github.com/repos/Acme/App/stacks/3",
                "base": { "ref": "main" },
                "pull_requests": [layer(6), layer(7)],
            }])),
            None => Answer::ok(&json!({ "status": "pending", "details": { "uuid": "u" } })),
        })
    });
    let clock = Waits::default();
    let github = GitHub::new(GitHubConfig {
        gh: GhProcess {
            program: fake.dir.path().join("gh").into(),
            // With a token here `gh` is not asked for one: the clock below
            // would end that call's time limit before it answered.
            env: [fake.env(), vec![("GH_TOKEN".into(), "token".into())]].concat(),
            cwd: fake.dir.path().to_owned(),
        },
        clock: Arc::new(clock.clone()),
        settings: Arc::new(NoSettings),
        endpoints: Arc::new(fake.endpoints()),
    });
    let shells: Arc<dyn ProjectShells> = Arc::new(Projects(vec![project("app", "Acme/App")?]));
    let listing = Listing::new(
        github,
        git_driver(fake.dir.path()),
        Want::ready(shells),
        Arc::new(clock.clone()),
    );
    Ok((fake, listing, clock))
}

fn action(action: &str, more: Value) -> Value {
    let mut input = json!({
        "projectId": "app",
        "host": "github.com",
        "repository": "Acme/App",
        "number": 7,
        "action": action,
        "stackNumber": 3,
    });
    let more = more.as_object().into_iter().flatten();
    for (key, value) in more {
        input[key.as_str()] = value.clone();
    }
    input
}

fn heads() -> Value {
    let sha = "1".repeat(40);
    json!([{ "number": 6, "headSha": sha }, { "number": 7, "headSha": sha }])
}

/// The requests that change something.
fn writes(fake: &Fake) -> Vec<String> {
    let seen = fake.server.take_seen();
    let written = seen
        .into_iter()
        .filter_map(|seen| match seen.body["query"].as_str() {
            Some(query) => query.starts_with("mutation").then(|| {
                query
                    .split(['(', ' '])
                    .nth(1)
                    .unwrap_or_default()
                    .to_owned()
            }),
            None => (seen.method != "GET").then(|| format!("{} {}", seen.method, seen.path)),
        });
    written.collect()
}

#[tokio::test]
async fn a_merge_github_never_finishes_is_given_up_after_five_minutes_and_not_sent_again()
-> anyhow::Result<()> {
    let (fake, listing, clock) = stacked().await?;
    let input = action("merge", json!({ "expectedStackHeads": heads() }));
    let refused = listing.act("runAction", &input).await.unwrap_err();
    assert_eq!(
        refused["detail"],
        "The merge is still running on GitHub. Check its status there before submitting another request."
    );
    let waited: Vec<u64> = clock.passed().iter().map(Duration::as_secs).collect();
    assert_eq!(waited[..5], [1, 2, 4, 8, 10]);
    assert!(waited.iter().sum::<u64>() >= 300 && waited.iter().sum::<u64>() < 310);
    assert_eq!(writes(&fake), ["PUT /repos/Acme/App/pulls/7/merge-async"]);
    Ok(())
}

#[tokio::test]
async fn a_stack_the_web_app_acts_on_is_checked_before_anything_is_sent() -> anyhow::Result<()> {
    let (fake, listing, _) = stacked().await?;
    let unsupported = "This stack action is not supported or has no expected head revision.";
    let changed = "The stack changed. Refresh it before trying again.";
    let swapped = json!([{ "number": 7, "headSha": "1".repeat(40) }]);
    for (input, detail) in [
        (action("merge", json!({})), unsupported),
        (
            action("close", json!({ "expectedStackHeads": heads() })),
            unsupported,
        ),
        (
            action("update-branch", json!({ "expectedStackHeads": heads() })),
            unsupported,
        ),
        (
            action(
                "update-branch",
                json!({ "expectedStackHeads": heads(), "updateMethod": "rebase" }),
            ),
            "Rebasing a stack is not built on this server yet. Nothing was changed.",
        ),
        // A layer that would land is not among the heads.
        (
            action("merge", json!({ "expectedStackHeads": swapped })),
            changed,
        ),
        (
            action(
                "merge",
                json!({ "expectedStackHeads": heads(), "stackNumber": 4 }),
            ),
            changed,
        ),
    ] {
        let refused = listing.act("runAction", &input).await.unwrap_err();
        assert_eq!(refused["detail"], detail, "{input}");
        assert_eq!(writes(&fake), Vec::<String>::new(), "{input}");
    }
    let done = listing
        .act("runAction", &action("disable-auto-merge", json!({})))
        .await;
    assert!(done.is_ok(), "{done:?}");
    assert_eq!(writes(&fake), ["DisableStackAutoMerge"]);
    Ok(())
}

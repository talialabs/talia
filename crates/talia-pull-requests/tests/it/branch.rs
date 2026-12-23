//! The pull request of a branch against upstream's recorded status
//! (`tests/upstream/branch.mjs`): the same repositories, the same answers, the
//! same requests and the same `pr`.

use std::collections::HashMap;
use std::ffi::OsString;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;

use serde_json::{Value, json};
use talia_git::{GitDriver, GitSettings, RemoteStatusOptions};
use talia_kernel::{BranchHead, BranchPullRequest, BranchPullRequests};
use talia_prims::{SystemClock, SystemRandom, Uuids};
use talia_pull_requests::BranchLookup;

use crate::fake::{Answer, Fake, Seen};

const GIT_ENVIRONMENT: [(&str, &str); 8] = [
    ("GIT_CONFIG_NOSYSTEM", "1"),
    ("GIT_CONFIG_GLOBAL", "/dev/null"),
    ("GIT_AUTHOR_NAME", "Sam Example"),
    ("GIT_AUTHOR_EMAIL", "sam@example.com"),
    ("GIT_AUTHOR_DATE", "2023-11-14T00:00:00Z"),
    ("GIT_COMMITTER_NAME", "Sam Example"),
    ("GIT_COMMITTER_EMAIL", "sam@example.com"),
    ("GIT_COMMITTER_DATE", "2023-11-14T00:00:00Z"),
];

pub fn git(folder: &Path, args: &[&str]) -> String {
    let done = Command::new("git")
        .args(args)
        .current_dir(folder)
        .envs(GIT_ENVIRONMENT)
        .output()
        .unwrap();
    assert!(done.status.success(), "git {args:?}: {done:?}");
    String::from_utf8(done.stdout).unwrap()
}

pub fn git_driver(home: &Path) -> GitDriver {
    let mut environment: Vec<(OsString, OsString)> = GIT_ENVIRONMENT
        .iter()
        .map(|(name, value)| (OsString::from(name), OsString::from(value)))
        .collect();
    environment.push(("PATH".into(), "/usr/bin:/bin".into()));
    environment.push(("HOME".into(), home.into()));
    let settings = GitSettings::new(environment.into_iter().collect());
    let uuids = Uuids::new(Arc::new(SystemRandom), Arc::new(SystemClock::new()));
    GitDriver::new(settings, Arc::new(uuids))
}

fn fill(value: &Value, head: &str) -> Value {
    serde_json::from_str(&value.to_string().replace("$HEAD", head)).unwrap()
}

/// What the recorder's `answers` gives for a request.
fn answer(case: &Value, head: &str, seen: &Seen) -> Answer {
    if seen.path.ends_with("/graphql") {
        let variables = &seen.body["variables"];
        let key = format!(
            "{}/{} {}",
            variables["_0_owner"].as_str().unwrap(),
            variables["_0_name"].as_str().unwrap(),
            variables["_0_head"].as_str().unwrap(),
        );
        let Some(nodes) = case["graphql"].get(&key) else {
            return Answer::ok(&json!({
                "data": { "rateLimit": { "cost": 1 }, "_0_repository": null },
                "errors": [{
                    "type": "NOT_FOUND",
                    "path": ["_0_repository"],
                    "message": "Could not resolve",
                }],
            }));
        };
        let states = variables["_0_states"].as_array().unwrap();
        let wanted: Vec<Value> = fill(nodes, head)
            .as_array()
            .unwrap()
            .iter()
            .filter(|node| states.contains(&node["state"]))
            .cloned()
            .collect();
        return Answer::ok(&json!({
            "data": {
                "rateLimit": { "cost": 1 },
                "_0_repository": { "pullRequests": { "nodes": wanted } },
            },
        }));
    }
    let url = url::Url::parse(&format!("http://host{}", seen.path)).unwrap();
    let after = url.path().split_once("/repos/").unwrap().1;
    let Some(repository) = after.strip_suffix("/pulls") else {
        let found = case["repositories"].get(after).cloned();
        return Answer::ok(&found.unwrap_or_else(|| json!({})));
    };
    let wanted = url
        .query_pairs()
        .find(|(name, _)| name == "head")
        .unwrap()
        .1;
    let found = case["rest"].get(format!("{repository} {wanted}"));
    Answer::ok(&found.map_or_else(|| json!([]), |found| fill(found, head)))
}

/// The request as the recorder notes it: `/<host>/...` here.
fn noted(seen: &Seen) -> Value {
    let (host, path) = seen.path.trim_start_matches('/').split_once('/').unwrap();
    let host = match host {
        "github.com" => "api.github.com",
        other => other,
    };
    let mut noted = json!({ "host": host, "path": format!("/{path}") });
    if let Some(variables) = seen.body.get("variables") {
        noted["variables"] = variables.clone();
    }
    noted
}

async fn lookup(
    lookup: &BranchLookup,
    driver: &GitDriver,
    folder: &Path,
    refresh_missing: bool,
) -> (BranchPullRequest, u64) {
    let options = RemoteStatusOptions {
        refresh_upstream: false,
        ..RemoteStatusOptions::default()
    };
    let details = driver.status_details_remote(folder, options).await.unwrap();
    let ahead = details.ahead_of_default_count;
    let Some(branch) = details
        .branch
        .as_deref()
        .filter(|_| details.has_primary_remote)
    else {
        return (BranchPullRequest::default(), ahead);
    };
    let head = BranchHead {
        cwd: folder.to_str().unwrap(),
        branch,
        upstream_ref: details.upstream_ref.as_deref(),
        default_branch: details.default_branch.as_deref(),
        is_default_branch: details.is_default_branch,
    };
    (
        lookup.branch_pull_request(head, refresh_missing).await,
        ahead,
    )
}

pub struct World {
    pub fake: Fake,
    pub folder: std::path::PathBuf,
    pub driver: GitDriver,
    pub lookup: Arc<BranchLookup>,
}

/// The repository and the GitHub of a recorded case.
pub async fn world(case: &Value) -> World {
    let fake = Fake::start().await.unwrap();
    let folder = fake.dir.path().join("repository");
    std::fs::create_dir(&folder).unwrap();
    for command in case["git"].as_array().unwrap() {
        let args: Vec<&str> = command
            .as_array()
            .unwrap()
            .iter()
            .map(|arg| arg.as_str().unwrap())
            .collect();
        git(&folder, &args);
    }
    let head = git(&folder, &["rev-parse", "HEAD"]).trim().to_owned();
    let scripted = case.clone();
    fake.server
        .handle(move |seen| Some(answer(&scripted, &head, seen)));
    let environment: HashMap<String, String> = case["environment"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(name, value)| (name.clone(), value.as_str().unwrap().to_owned()))
        .collect();
    let driver = git_driver(fake.dir.path());
    let lookup = Arc::new(BranchLookup::new(
        driver.clone(),
        fake.github_by_host(),
        environment,
    ));
    World {
        fake,
        folder,
        driver,
        lookup,
    }
}

pub fn recorded() -> Vec<Value> {
    serde_json::from_str(include_str!("../upstream/expected/branch.json")).unwrap()
}

#[tokio::test]
async fn a_branch_shows_the_pull_request_upstream_shows() {
    for case in recorded() {
        let name = case["name"].as_str().unwrap();
        let world = world(&case).await;
        let (found, ahead) = lookup(&world.lookup, &world.driver, &world.folder, false).await;
        let requests: Vec<Value> = world.fake.server.seen().iter().map(noted).collect();
        assert_eq!(json!(requests), case["requests"], "{name}");
        let status = &case["status"];
        assert_eq!(found.pr.unwrap_or(Value::Null), status["pr"], "{name}");
        // Upstream counts nothing left to ship only where the merge did it.
        let shipped = ahead > 0 && status["aheadOfDefaultCount"] == 0;
        assert_eq!(found.shipped, shipped, "{name}");
    }
}

#[tokio::test]
async fn a_lookup_is_kept_until_it_is_old_or_the_folder_changes() {
    let case = recorded()
        .into_iter()
        .find(|case| case["name"] == "pushed branch with an open and a closed pull request")
        .unwrap();
    let world = world(&case).await;
    let asked = || world.fake.server.seen().len();
    let read = async || lookup(&world.lookup, &world.driver, &world.folder, false).await;

    let (first, _) = read().await;
    assert_eq!(asked(), 1);
    // An open pull request is read again after a minute.
    world.fake.clock.set_millis(crate::fake::NOW + 59_999).await;
    assert_eq!(read().await.0, first);
    assert_eq!(asked(), 1);
    world.fake.clock.set_millis(crate::fake::NOW + 60_000).await;
    read().await;
    assert_eq!(asked(), 2);

    world.lookup.forget(world.folder.to_str().unwrap());
    read().await;
    assert_eq!(asked(), 3);

    // While GitHub cannot be read, the last answer stands, and it is not asked
    // again before the failure is old.
    world.fake.server.handle(|_| None);
    world.lookup.forget(world.folder.to_str().unwrap());
    assert_eq!(read().await.0.pr, first.pr);
    assert_eq!(asked(), 4);
    assert_eq!(read().await.0.pr, first.pr);
    assert_eq!(asked(), 4);
}

#[tokio::test]
async fn a_change_of_accounts_drops_what_the_previous_one_read() {
    let case = recorded()
        .into_iter()
        .find(|case| case["name"] == "pushed branch with an open and a closed pull request")
        .unwrap();
    let world = world(&case).await;
    let asked = || world.fake.server.seen().len();
    let read = async || lookup(&world.lookup, &world.driver, &world.folder, false).await;

    assert!(read().await.0.pr.is_some());
    world.lookup.forget_accounts();
    assert!(read().await.0.pr.is_some());
    assert_eq!(asked(), 2);

    // An account that cannot read it is not shown what the previous one saw.
    world.fake.server.handle(|_| None);
    world.lookup.forget_accounts();
    assert_eq!(read().await.0.pr, None);
}

#[tokio::test]
async fn a_missing_pull_request_is_asked_for_again_after_a_run() {
    let case = recorded()
        .into_iter()
        .find(|case| case["name"] == "a fork reusing the branch name")
        .unwrap();
    let world = world(&case).await;
    let asked = || world.fake.server.seen().len();

    for refresh_missing in [false, false] {
        let (found, _) = lookup(&world.lookup, &world.driver, &world.folder, refresh_missing).await;
        assert_eq!(found.pr, None);
    }
    assert_eq!(asked(), 1);
    lookup(&world.lookup, &world.driver, &world.folder, true).await;
    assert_eq!(asked(), 2);
}

/// What a lookup of `feature`, published to `remote`, says when it fails.
async fn why_unread(fake: &Fake, remote: &str, environment: HashMap<String, String>) -> String {
    let folder = fake.dir.path().join("repository");
    std::fs::create_dir(&folder).unwrap();
    for args in [
        &["init", "--quiet", "-b", "feature"][..],
        &["commit", "--quiet", "--allow-empty", "-m", "one"],
        &["remote", "add", "origin", remote],
        &["update-ref", "refs/remotes/origin/feature", "HEAD"],
        &["config", "branch.feature.remote", "origin"],
        &["config", "branch.feature.merge", "refs/heads/feature"],
    ] {
        git(&folder, args);
    }
    let driver = git_driver(fake.dir.path());
    let lookup = BranchLookup::new(driver, fake.github_by_host(), environment);
    let head = BranchHead {
        cwd: folder.to_str().unwrap(),
        branch: "feature",
        upstream_ref: Some("origin/feature"),
        default_branch: Some("main"),
        is_default_branch: false,
    };
    let found = lookup.branch_pull_request(head, true).await;
    assert!(found.failed);
    found.failure.unwrap()
}

#[tokio::test]
async fn a_failed_github_lookup_says_why_as_upstream_does() {
    let fake = Fake::start().await.unwrap();
    fake.server.handle(|_| {
        let mut answer = Answer::ok(&json!({}));
        answer.status = 500;
        Some(answer)
    });
    let why = why_unread(&fake, "https://github.com/acme/widget.git", HashMap::new()).await;
    assert_eq!(
        why,
        "Source control provider github failed in listChangeRequests: GitHub returned HTTP 500."
    );
}

#[tokio::test]
async fn a_failed_gitlab_lookup_says_why_and_nothing_glab_printed() {
    let fake = Fake::start().await.unwrap();
    let glab = fake.dir.path().join("glab");
    let printed = "#!/bin/sh\necho 'dial https://oauth2:made-up@gitlab.com: refused' >&2\nexit 1\n";
    std::fs::write(&glab, printed).unwrap();
    std::fs::set_permissions(&glab, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!("{}:/usr/bin:/bin", fake.dir.path().display());
    let environment = HashMap::from([("PATH".to_owned(), path)]);
    let why = why_unread(&fake, "https://gitlab.com/group/app.git", environment).await;
    assert_eq!(
        why,
        "Source control provider gitlab failed in listChangeRequests: GitLab CLI command failed."
    );
}

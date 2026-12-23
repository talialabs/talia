//! Pull requests on Bitbucket: the pages, the badge of a branch and a thread
//! from a pull request, against what upstream asked and answered for the same
//! scripted replies (`upstream/bitbucket.mjs`). A local server is Bitbucket's
//! API, and a script in place of `ssh` serves its repositories.

use std::collections::{BTreeSet, HashMap};
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{Value, json};
use talia_app::Want;
use talia_git::{GitDriver, GitSettings};
use talia_kernel::{
    BranchHead, BranchPullRequests as _, ForgeFailure, PublishedHead, PullRequestCheckout as _,
    PullRequestCreation as _,
};
use talia_prims::{SystemClock, SystemRandom, Uuids};
use talia_pull_requests::github::NoSettings;
use talia_pull_requests::{BranchLookup, Listing};
use talia_shell::ProjectShells;
use talia_store::{Options, StateDir, Store};

use crate::fake::{Answer, Fake, Seen};
use crate::gitlab_checks::Read;
use crate::list::Projects;
use crate::watch::Server;

const TOKEN: &str = "test-token";

fn recorded() -> anyhow::Result<Value> {
    let text = include_str!("../upstream/expected/bitbucket.json");
    Ok(serde_json::from_str(text)?)
}

fn driver(env: &HashMap<String, String>) -> GitDriver {
    let settings = GitSettings::new(
        env.iter()
            .map(|(name, value)| (name.into(), value.into()))
            .collect(),
    );
    let uuids = Uuids::new(Arc::new(SystemRandom), Arc::new(SystemClock::new()));
    GitDriver::new(settings, Arc::new(uuids))
}

fn environment(fake: &Fake, token: bool) -> HashMap<String, String> {
    let home = fake.dir.path().to_string_lossy().into_owned();
    let mut env = HashMap::from([
        ("PATH".to_owned(), "/usr/bin:/bin".to_owned()),
        ("HOME".to_owned(), home),
        ("GIT_CONFIG_GLOBAL".to_owned(), "/dev/null".to_owned()),
        (
            "T3CODE_BITBUCKET_API_BASE_URL".to_owned(),
            format!("{}/2.0", fake.base),
        ),
    ]);
    if token {
        env.insert("T3CODE_BITBUCKET_ACCESS_TOKEN".to_owned(), TOKEN.to_owned());
    }
    env
}

/// The path and query a recorded request was for.
fn path_of<'a>(api: &str, asked: &'a Value) -> &'a str {
    let url = asked["url"].as_str().unwrap();
    let origin = api.strip_suffix("/2.0").unwrap();
    url.strip_prefix(origin).unwrap()
}

/// Answers each request with what upstream was answered for it.
fn replay(fake: &Fake, api: &str, cases: &[Value]) {
    let here = format!("{}/2.0", fake.base);
    let mut replies = HashMap::new();
    for asked in cases.iter().flat_map(|case| case["asked"].as_array()) {
        for one in asked {
            let mut reply = Answer::recorded(&one["reply"]);
            reply.body = reply.body.replace(api, &here);
            replies.insert(asked_for(api, one), reply);
        }
    }
    fake.server.handle(move |seen| {
        replies
            .get(&(seen.method.clone(), seen.path.clone()))
            .cloned()
    });
}

/// The method and path of a recorded request.
fn asked_for(api: &str, asked: &Value) -> (String, String) {
    let method = asked["method"].as_str().unwrap().to_owned();
    (method, path_of(api, asked).to_owned())
}

/// The changes we asked for are upstream's, in its order, with the same token
/// and body.
fn same_writes(api: &str, seen: &[Seen], asked: &Value, name: &str) {
    let ours = seen.iter().filter(|one| one.method != "GET");
    let ours: Vec<_> = ours
        .map(|one| {
            let token = one.header("authorization");
            let kind = one.header("content-type");
            let sent = (one.method.clone(), one.path.clone(), one.body.clone());
            (sent, token.map(str::to_owned), kind.map(str::to_owned))
        })
        .collect();
    let theirs = asked.as_array().unwrap().iter();
    let theirs: Vec<_> = theirs
        .filter(|one| one["method"] != "GET")
        .map(|one| {
            let (method, path) = asked_for(api, one);
            let body = one["sent"].as_str();
            let body = body.map_or(Value::Null, |body| serde_json::from_str(body).unwrap());
            let token = one["authorization"].as_str().map(str::to_owned);
            let kind = one["contentType"].as_str().map(str::to_owned);
            ((method, path, body), token, kind)
        })
        .collect();
    assert_eq!(ours, theirs, "{name}");
}

fn listing(fake: &Fake, env: HashMap<String, String>) -> anyhow::Result<Arc<Listing>> {
    Ok(Arc::new(unshared(fake, env)?))
}

fn unshared(fake: &Fake, env: HashMap<String, String>) -> anyhow::Result<Listing> {
    let project = serde_json::from_value(json!({
        "id": "app",
        "title": "app",
        "workspaceRoot": "/work/app",
        "repositoryIdentity": {
            "canonicalKey": "bitbucket.org/acme/web",
            "locator": {
                "source": "git-remote",
                "remoteName": "origin",
                "remoteUrl": "git@bitbucket.org:acme/web.git",
            },
            "provider": "bitbucket",
            "owner": "acme",
            "name": "web",
            "displayName": "acme/web",
        },
        "defaultModelSelection": null,
        "scripts": [],
        "createdAt": "2026-01-01T00:00:00.000Z",
        "updatedAt": "2026-01-01T00:00:00.000Z",
    }))?;
    let shells: Arc<dyn ProjectShells> = Arc::new(Projects(vec![project]));
    let listing = Listing::new(
        fake.github(),
        driver(&env),
        Want::ready(shells),
        Arc::new(SystemClock::new()),
    )
    .with_bitbucket(env, Arc::new(NoSettings));
    Ok(listing)
}

/// What differs from one run to the next, or is not built.
fn comparable(method: &str, mut answer: Value) -> Value {
    let listed = match method {
        "list" if answer["ok"].is_object() => Some(&mut answer["ok"]),
        "list" => answer["error"].get_mut("listResult"),
        _ => None,
    };
    if let Some(listed) = listed {
        for entry in listed["entries"].as_array_mut().into_iter().flatten() {
            entry["observedAt"] = json!(0);
        }
    }
    // Why it failed stays in the log.
    if let Some(error) = answer["error"].as_object_mut() {
        error.shift_remove("cause");
    }
    if method == "checks" && answer["ok"].is_object() {
        answer["ok"]["observedAt"] = json!(0);
    }
    if method == "detail" && answer["ok"].is_object() {
        let ok = &mut answer["ok"];
        ok["observedAt"] = json!(0);
    }
    answer
}

/// What was asked, but for who the viewer is, which upstream asks elsewhere.
fn asked_of<'a>(paths: impl IntoIterator<Item = &'a str>) -> BTreeSet<String> {
    paths
        .into_iter()
        .filter(|path| *path != "/2.0/user")
        .map(str::to_owned)
        .collect()
}

#[tokio::test]
async fn the_pages_of_a_bitbucket_project_answer_as_upstream_does() -> anyhow::Result<()> {
    let recorded = recorded()?;
    let api = recorded["api"].as_str().unwrap();
    let cases = recorded["pages"].as_array().unwrap();
    // The first ran against one server with one memory; each failure after
    // them had its own.
    let shared = cases
        .iter()
        .position(|case| case["name"] == "a refused token, the list")
        .unwrap();
    let groups =
        std::iter::once(&cases[..shared]).chain(cases[shared..].iter().map(std::slice::from_ref));

    for group in groups {
        let fake = Fake::start().await?;
        replay(&fake, api, group);
        let credentialed = !group[0]["asked"][0]["authorization"].is_null();
        let listing = listing(&fake, environment(&fake, credentialed))?;
        for case in group {
            let name = case["name"].as_str().unwrap();
            let method = case["method"].as_str().unwrap();
            let input = &case["input"];
            let said = match method {
                "list" => listing.list(input).await,
                "detail" => listing.detail(input).await,
                "activity" => listing.activity(input).await,
                "checks" => listing.checks(input).await,
                "preview" => listing.preview(input).await,
                "changeBreakdown" => listing.change_breakdown(input).await,
                "summary" => {
                    let read = listing.linked_summary(input).await.unwrap();
                    read.map_err(|error| error.wire())
                }
                _ => listing.diff(input).await,
            };
            let said = match said {
                Ok(found) => json!({ "ok": found }),
                Err(error) => json!({ "error": error }),
            };
            assert!(!said.to_string().contains(TOKEN), "{name}");

            let seen = fake.server.take_seen();
            let authorization = credentialed.then(|| format!("Bearer {TOKEN}"));
            for one in &seen {
                assert_eq!(one.method, "GET", "{name}");
                assert_eq!(
                    one.header("authorization"),
                    authorization.as_deref(),
                    "{name}"
                );
            }
            let ours = asked_of(seen.iter().map(|one| one.path.as_str()));
            let theirs = case["asked"].as_array().unwrap();
            let theirs = asked_of(theirs.iter().map(|one| path_of(api, one)));
            assert!(ours.is_subset(&theirs), "{name}: {ours:#?}");

            if method == "summary" {
                crate::sync::same_summary(&said, &case["answer"]);
                continue;
            }
            assert_eq!(
                comparable(method, said),
                comparable(method, case["answer"].clone()),
                "{name}"
            );
        }
    }
    Ok(())
}

/// A next page or a redirect that names another server is not followed there.
#[tokio::test]
async fn the_token_reaches_no_server_but_the_api() -> anyhow::Result<()> {
    let recorded = recorded()?;
    let cases = recorded["pages"].as_array().unwrap();
    let elsewhere = Fake::start().await?;
    let away = format!("{}/2.0/away", elsewhere.base);
    let detail = cases.iter().find(|case| case["name"] == "one pull request");
    let detail = &detail.unwrap()["input"];

    let fake = Fake::start().await?;
    let location = away.clone();
    fake.server.handle(move |seen| {
        Some(if seen.path.ends_with("/pullrequests/4/diff") {
            Answer {
                status: 302,
                headers: vec![("location".to_owned(), location.clone())],
                body: String::new(),
            }
        } else {
            Answer::ok(&json!({ "values": [], "next": location }))
        })
    });
    let listing = listing(&fake, environment(&fake, true))?;
    let listed = listing.list(&json!({ "state": "open" })).await;
    let diffed = listing.diff(detail).await;
    let refused = diffed.expect_err("redirected elsewhere");
    assert!(!format!("{listed:?}{refused}").contains(TOKEN));
    assert!(elsewhere.server.seen().is_empty());
    assert!(!fake.server.seen().is_empty());
    Ok(())
}

fn git(folder: &Path, args: &[&str]) -> String {
    let done = std::process::Command::new("git")
        .args(args)
        .current_dir(folder)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_AUTHOR_NAME", "A")
        .env("GIT_AUTHOR_EMAIL", "a@example.test")
        .env("GIT_COMMITTER_NAME", "A")
        .env("GIT_COMMITTER_EMAIL", "a@example.test")
        .output()
        .unwrap();
    assert!(done.status.success(), "{args:?}: {done:?}");
    String::from_utf8_lossy(&done.stdout).trim().to_owned()
}

/// A checkout of `acme/web`, whose `ssh` runs what is asked for in a folder of
/// bare repositories.
struct Checkout {
    fake: Fake,
    folder: PathBuf,
    cwd: String,
    lookup: BranchLookup,
    /// The commit each branch is at where it is served.
    heads: HashMap<&'static str, String>,
}

async fn checkout() -> anyhow::Result<Checkout> {
    let fake = Fake::start().await?;
    let home = fake.dir.path().to_owned();
    let served = home.join("served");
    let folder = home.join("app");
    std::fs::create_dir(&folder)?;
    git(&folder, &["init", "-q", "-b", "main"]);
    git(&folder, &["commit", "-q", "--allow-empty", "-m", "one"]);
    let mut heads = HashMap::new();
    for (repository, branch) in [("acme/web", "feature/4"), ("fork-owner/web", "feature/3")] {
        let bare = served.join(format!("{repository}.git"));
        std::fs::create_dir_all(&bare)?;
        git(&bare, &["init", "-q", "--bare"]);
        let tree = git(&folder, &["rev-parse", "HEAD^{tree}"]);
        let commit = git(&folder, &["commit-tree", &tree, "-p", "HEAD", "-m", branch]);
        let pushed = format!("{commit}:refs/heads/{branch}");
        git(&folder, &["push", "-q", &bare.to_string_lossy(), &pushed]);
        heads.insert(branch, commit);
    }
    let ssh = home.join("ssh");
    let script = format!(
        "#!/bin/sh\ncd '{}' && exec sh -c \"$2\"\n",
        served.display()
    );
    std::fs::write(&ssh, script)?;
    std::fs::set_permissions(&ssh, std::fs::Permissions::from_mode(0o755))?;
    git(
        &folder,
        &["remote", "add", "origin", "git@bitbucket.org:acme/web.git"],
    );
    // Both, so that no `ssh` of the machine's is ever run.
    let ssh = ssh.to_string_lossy().into_owned();
    git(&folder, &["config", "core.sshCommand", &ssh]);
    git(&folder, &["config", "ssh.variant", "simple"]);
    let mut env = environment(&fake, true);
    env.insert("GIT_SSH_COMMAND".to_owned(), ssh);
    env.insert("GIT_SSH_VARIANT".to_owned(), "simple".to_owned());
    let lookup = BranchLookup::new(driver(&env), fake.github(), env.clone())
        .with_bitbucket(env, Arc::new(NoSettings));
    Ok(Checkout {
        cwd: folder.to_string_lossy().into_owned(),
        fake,
        folder,
        lookup,
        heads,
    })
}

#[tokio::test]
async fn a_pull_request_is_read_by_number_or_address() -> anyhow::Result<()> {
    let recorded = recorded()?;
    let api = recorded["api"].as_str().unwrap();
    let cases = recorded["branches"].as_array().unwrap();
    let checkout = checkout().await?;
    replay(&checkout.fake, api, cases);
    let named = cases
        .iter()
        .filter(|case| case["method"] == "getPullRequest");
    for case in named {
        let name = case["name"].as_str().unwrap();
        let reference = case["input"]["reference"].as_str().unwrap();
        let said = checkout.lookup.pull_request(&checkout.cwd, reference).await;
        let seen = checkout.fake.server.take_seen();
        let ours = seen.iter().map(|one| one.path.as_str());
        let theirs = case["asked"].as_array().unwrap();
        let theirs = theirs.iter().map(|one| path_of(api, one));
        assert_eq!(
            ours.collect::<Vec<_>>(),
            theirs.collect::<Vec<_>>(),
            "{name}"
        );
        let Some(theirs) = case["answer"].get("ok") else {
            let failed = said.expect_err(name);
            let tag = failed.cause.as_ref().map(|(tag, _)| *tag);
            assert_eq!(tag, case["answer"]["error"]["_tag"].as_str(), "{name}");
            continue;
        };
        let said = said.expect(name);
        assert_eq!(json!(said.number), theirs["number"], "{name}");
        assert_eq!(json!(said.title), theirs["title"], "{name}");
        assert_eq!(json!(said.url), theirs["url"], "{name}");
        assert_eq!(json!(said.base), theirs["baseRefName"], "{name}");
        assert_eq!(json!(said.head), theirs["headRefName"], "{name}");
        assert_eq!(json!(said.state), theirs["state"], "{name}");
        assert_eq!(json!(said.head_sha), theirs["headSha"], "{name}");
        assert!(!said.cross_repository, "{name}");
        assert_eq!(
            json!(said.head_repository),
            theirs["headRepositoryNameWithOwner"],
            "{name}"
        );
        assert_eq!(
            json!(said.head_owner),
            theirs["headRepositoryOwnerLogin"],
            "{name}"
        );
    }
    Ok(())
}

#[tokio::test]
async fn a_branch_shows_its_pull_request() -> anyhow::Result<()> {
    let recorded = recorded()?;
    let api = recorded["api"].as_str().unwrap();
    let cases = recorded["branches"].as_array().unwrap();
    let case = cases.iter().find(|case| case["name"] == "any of a branch");
    let case = case.unwrap();
    let checkout = checkout().await?;
    replay(&checkout.fake, api, cases);
    git(&checkout.folder, &["switch", "-q", "-c", "feature/5"]);
    let head = BranchHead {
        cwd: &checkout.cwd,
        branch: "feature/5",
        upstream_ref: None,
        default_branch: Some("main"),
        is_default_branch: false,
    };
    let found = checkout.lookup.branch_pull_request(head, false).await;
    assert!(!found.failed);
    let theirs = &case["answer"]["ok"][0];
    let pr = found.pr.expect("the pull request");
    assert_eq!(pr["number"], theirs["number"]);
    assert_eq!(pr["url"], theirs["url"]);
    assert_eq!(pr["state"], theirs["state"]);
    assert_eq!(pr["updatedAt"], theirs["updatedAt"]["value"]);
    assert_eq!(found.head_sha.as_deref(), theirs["headSha"].as_str());
    let seen = checkout.fake.server.seen();
    let asked = path_of(api, &case["asked"][0]);
    assert!(seen.iter().any(|one| one.path == asked), "{seen:#?}");
    Ok(())
}

#[tokio::test]
async fn a_pull_requests_branch_is_checked_out() -> anyhow::Result<()> {
    let recorded = recorded()?;
    let api = recorded["api"].as_str().unwrap();
    let cases = recorded["branches"].as_array().unwrap();
    for case in cases
        .iter()
        .filter(|case| case["method"] == "checkoutPullRequest")
    {
        let name = case["name"].as_str().unwrap();
        let checkout = checkout().await?;
        replay(&checkout.fake, api, cases);
        let folder = &checkout.folder;
        let held = case["held"].as_array().unwrap();
        for branch in held.iter().filter_map(Value::as_str) {
            if branch != "main" {
                git(folder, &["branch", branch]);
            }
        }
        let main = git(folder, &["rev-parse", "main"]);
        let reference = case["input"]["reference"].as_str().unwrap();
        let done = checkout.lookup.check_out(&checkout.cwd, reference).await;
        done.expect(name);

        // What upstream's git was told, as it stands in the checkout.
        let told = case["git"].as_array().unwrap();
        let told = |wanted: &str| {
            let found = told.iter().find(|one| one[0] == wanted);
            found.map(|one| one[1].clone())
        };
        let upstream = told("setBranchUpstream").unwrap();
        let branch = told("switchRef").unwrap()["refName"].clone();
        let branch = branch.as_str().unwrap();
        let remote = upstream["remoteName"].as_str().unwrap();
        let theirs = upstream["remoteBranch"].as_str().unwrap();
        assert_eq!(git(folder, &["branch", "--show-current"]), branch, "{name}");
        let set = |key: &str| git(folder, &["config", &format!("branch.{branch}.{key}")]);
        assert_eq!(set("remote"), remote, "{name}");
        assert_eq!(set("merge"), format!("refs/heads/{theirs}"), "{name}");
        let tracking = format!("refs/remotes/{remote}/{theirs}");
        assert_eq!(
            git(folder, &["rev-parse", &tracking]),
            checkout.heads[theirs],
            "{name}"
        );
        // A branch that was there is left where it was.
        let expected = match told("fetchRemoteBranch") {
            Some(_) => checkout.heads[theirs].clone(),
            None => main,
        };
        assert_eq!(git(folder, &["rev-parse", "HEAD"]), expected, "{name}");
        if let Some(added) = told("ensureRemote") {
            let url = git(folder, &["config", &format!("remote.{remote}.url")]);
            assert_eq!(json!(url), added["url"], "{name}");
        }
    }
    Ok(())
}

fn head_of(selector: &str) -> PublishedHead {
    let (owner, branch) = match selector.split_once(':') {
        Some((owner, branch)) => (Some(owner.to_owned()), branch),
        None => (None, selector),
    };
    PublishedHead {
        local_branch: branch.to_owned(),
        head_branch: branch.to_owned(),
        selectors: vec![selector.to_owned()],
        remote_name: None,
        repository: owner.as_ref().map(|owner| format!("{owner}/web")),
        cross_repository: owner.is_some(),
        owner,
    }
}

fn same_failure(failed: &ForgeFailure, theirs: &Value, name: &str) {
    assert_eq!(json!(failed.operation), theirs["operation"], "{name}");
    assert_eq!(json!(failed.reference), theirs["reference"], "{name}");
    assert_eq!(json!(failed.detail), theirs["detail"], "{name}");
    let cause = failed.cause.as_ref().map(|(tag, _)| *tag);
    assert_eq!(json!(cause), theirs["cause"], "{name}");
    assert!(!format!("{failed:?}").contains(TOKEN), "{name}");
}

#[tokio::test]
async fn a_pull_request_is_opened_as_upstream_opens_it() -> anyhow::Result<()> {
    let recorded = recorded()?;
    let api = recorded["api"].as_str().unwrap();
    let body = recorded["body"].as_str().unwrap();
    for case in recorded["creation"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let checkout = checkout().await?;
        replay(&checkout.fake, api, std::slice::from_ref(case));
        let (lookup, cwd) = (&checkout.lookup, checkout.cwd.as_str());
        let input = &case["input"];
        let answer = &case["answer"];
        let theirs = answer.get("error");
        match case["method"].as_str().unwrap() {
            "getDefaultBranch" => match lookup.default_branch(cwd).await {
                Ok(found) => assert_eq!(json!(found), answer["ok"], "{name}"),
                Err(failed) => same_failure(&failed, theirs.expect(name), name),
            },
            "createChangeRequest" => {
                let head = head_of(input["headSelector"].as_str().unwrap());
                let base = input["baseRefName"].as_str().unwrap();
                let title = input["title"].as_str().unwrap();
                let done = lookup
                    .create_pull_request(cwd, &head, base, title, body)
                    .await;
                match done {
                    Ok(()) => assert!(theirs.is_none(), "{name}"),
                    Err(failed) => same_failure(&failed, theirs.expect(name), name),
                }
            }
            _ => {
                let head = head_of(input["headSelector"].as_str().unwrap());
                let found = lookup.open_pull_request(cwd, &head, None).await;
                same_failure(&found.expect_err(name), theirs.expect(name), name);
                continue;
            }
        }
        let seen = checkout.fake.server.seen();
        same_writes(api, &seen, &case["asked"], name);
        let mut ours: Vec<&str> = seen.iter().map(|one| one.path.as_str()).collect();
        let asked = case["asked"].as_array().unwrap();
        let mut theirs: Vec<&str> = asked.iter().map(|one| path_of(api, one)).collect();
        ours.sort_unstable();
        theirs.sort_unstable();
        assert_eq!(ours, theirs, "{name}");
    }
    Ok(())
}

/// Whatever answers a change, it is asked for once, and no redirect of it is
/// followed, neither to the API itself nor elsewhere.
#[tokio::test]
async fn a_change_is_sent_once() -> anyhow::Result<()> {
    let elsewhere = Fake::start().await?;
    let away = format!("{}/2.0/away", elsewhere.base);
    for (status, location) in [
        (307, Some("/2.0/again".to_owned())),
        (302, Some("/2.0/again".to_owned())),
        (307, Some(away.clone())),
        (500, None),
        (503, None),
        (429, None),
    ] {
        let checkout = checkout().await?;
        let headers: Vec<_> = location
            .iter()
            .map(|location| ("location".to_owned(), location.clone()))
            .collect();
        checkout.fake.server.handle(move |_| {
            Some(Answer {
                status,
                headers: headers.clone(),
                body: String::new(),
            })
        });
        let head = head_of("feature/4");
        let done = checkout
            .lookup
            .create_pull_request(&checkout.cwd, &head, "main", "Title", "Body")
            .await;
        done.expect_err("refused");
        let seen = checkout.fake.server.seen();
        assert_eq!(seen.len(), 1, "{status}: {seen:#?}");
        assert_eq!(seen[0].method, "POST");
    }
    assert!(elsewhere.server.seen().is_empty());
    Ok(())
}

/// What the client is told of a failed write, without why, which stays in the
/// log.
fn told(mut error: Value) -> Value {
    if let Some(error) = error.as_object_mut() {
        error.shift_remove("cause");
    }
    error
}

#[tokio::test]
async fn the_pages_write_to_bitbucket_what_upstream_writes() -> anyhow::Result<()> {
    let recorded = recorded()?;
    let api = recorded["api"].as_str().unwrap();
    for case in recorded["writes"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let fake = Fake::start().await?;
        replay(&fake, api, std::slice::from_ref(case));
        let credentialed = case["credentialed"] != false;
        let listing = listing(&fake, environment(&fake, credentialed))?;
        let method = case["method"].as_str().unwrap();
        let input = &case["input"];
        let done = match method {
            "reviewerCandidates" | "labelCandidates" => listing.choices(method, input).await,
            _ => listing.act(method, input).await.map(|root| json!(root)),
        };
        match done {
            // Upstream reads no body where there is none, and says that a
            // conversation it reopened failed. Ours does not.
            Ok(_) if name == "unresolve" => {
                let theirs = &case["answer"]["error"]["detail"];
                assert_eq!(theirs, "Bitbucket returned HTTP 204.");
            }
            Ok(found) => {
                let theirs = case["answer"].get("ok").expect(name);
                match method {
                    "reviewerCandidates" => assert_eq!(&found, theirs, "{name}"),
                    _ => assert_eq!(found, "/work/app", "{name}"),
                }
            }
            Err(error) => {
                assert!(!error.to_string().contains(TOKEN), "{name}");
                assert_eq!(told(error), case["answer"]["error"], "{name}");
            }
        }
        let seen = fake.server.seen();
        same_writes(api, &seen, &case["asked"], name);
        let ours = asked_of(seen.iter().map(|one| one.path.as_str()));
        let theirs = case["asked"].as_array().unwrap();
        let theirs = asked_of(theirs.iter().map(|one| path_of(api, one)));
        assert!(ours.is_subset(&theirs), "{name}: {ours:#?}");
    }
    Ok(())
}

#[tokio::test]
async fn checks_are_read_and_run_again_as_upstream_does() -> anyhow::Result<()> {
    let recorded = recorded()?;
    let api = recorded["api"].as_str().unwrap();
    for case in recorded["runs"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let fake = Fake::start().await?;
        replay(&fake, api, std::slice::from_ref(case));
        let credentialed = case["credentialed"] != false;
        let listing = listing(&fake, environment(&fake, credentialed))?;
        let input = &case["input"];
        let done = match case["method"].as_str().unwrap() {
            "checkLogs" => listing.bitbucket_check_logs(input).await,
            _ => listing.bitbucket_rerun_checks(input).await,
        };
        let done = done.expect(name);
        let failed = done.is_err();
        match done {
            Ok(found) => assert_eq!(&found, case["answer"].get("ok").expect(name), "{name}"),
            Err(error) => {
                assert!(!error.to_string().contains(TOKEN), "{name}");
                assert_eq!(told(error), case["answer"]["error"], "{name}");
            }
        }
        // Several logs are read at once, so in no order of their own.
        let seen = fake.server.seen();
        same_writes(api, &seen, &case["asked"], name);
        let mut ours: Vec<_> = seen.iter().map(|one| one.path.as_str()).collect();
        let theirs = case["asked"].as_array().unwrap();
        let mut theirs: Vec<_> = theirs.iter().map(|one| path_of(api, one)).collect();
        ours.sort_unstable();
        theirs.sort_unstable();
        if failed {
            // Upstream drops the reads beside the one that failed the call.
            theirs.retain(|path| !ours.contains(path));
            assert!(theirs.is_empty(), "{name}: {theirs:#?}");
        } else {
            assert_eq!(ours, theirs, "{name}");
        }
    }
    Ok(())
}

/// A finished step's log is stored elsewhere, and Bitbucket sends its reader
/// there: without the token.
#[tokio::test]
async fn a_log_is_followed_to_its_storage_without_the_token() -> anyhow::Result<()> {
    let recorded = recorded()?;
    let api = recorded["api"].as_str().unwrap();
    let runs = recorded["runs"].as_array().unwrap();
    let case = runs
        .iter()
        .find(|case| case["name"] == "the logs of what failed")
        .unwrap();
    let storage = Fake::start().await?;
    storage.server.handle(|_| {
        Some(Answer {
            status: 200,
            headers: Vec::new(),
            body: "stored\n".to_owned(),
        })
    });
    let fake = Fake::start().await?;
    let mut replies = HashMap::new();
    for one in case["asked"].as_array().unwrap() {
        replies.insert(asked_for(api, one), Answer::recorded(&one["reply"]));
    }
    // The log of the first check is moved within the API and then away.
    let away = format!("{}/signed", storage.base);
    fake.server.handle(move |seen| {
        let to = |location: &str| Answer {
            status: 307,
            headers: vec![("location".to_owned(), location.to_owned())],
            body: String::new(),
        };
        Some(if seen.path.ends_with("/log") {
            to("/2.0/moved")
        } else if seen.path == "/2.0/moved" {
            to(&away)
        } else {
            replies
                .get(&(seen.method.clone(), seen.path.clone()))?
                .clone()
        })
    });
    let listing = listing(&fake, environment(&fake, true))?;
    let mut input = case["input"].clone();
    input["check"] = json!("tests");
    let read = listing.bitbucket_check_logs(&input).await.unwrap().unwrap();
    assert_eq!(read[0]["log"], "Step: Test\nstored");
    let seen = fake.server.seen();
    let moved = seen.iter().find(|one| one.path == "/2.0/moved").unwrap();
    assert_eq!(
        moved.header("authorization"),
        Some(format!("Bearer {TOKEN}").as_str())
    );
    let stored = storage.server.seen();
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].path, "/signed");
    assert_eq!(stored[0].header("authorization"), None);
    Ok(())
}

/// The columns of one tick, as the recording names them.
const SCOPED: [&str; 7] = [
    "provider",
    "host",
    "repository",
    "number",
    "viewer",
    "path",
    "revision",
];

async fn ticks(store: &Store) -> anyhow::Result<Vec<Value>> {
    let read = store.read(|conn| -> Result<Vec<Value>, talia_store::Error> {
        let mut statement = conn.prepare(
            "SELECT provider, host, repository, number, viewer, path, revision
             FROM pull_request_files_viewed ORDER BY viewer, path",
        )?;
        let rows = statement.query_map([], |row| {
            Ok(json!({
                "provider": row.get::<_, String>(0)?,
                "host": row.get::<_, String>(1)?,
                "repository": row.get::<_, String>(2)?,
                "number": row.get::<_, i64>(3)?,
                "viewer": row.get::<_, String>(4)?,
                "path": row.get::<_, String>(5)?,
                "revision": row.get::<_, Option<String>>(6)?,
            }))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    });
    Ok(read.await?)
}

#[tokio::test]
async fn files_ticked_as_viewed_are_kept_as_upstream_keeps_them() -> anyhow::Result<()> {
    let recorded = recorded()?;
    let api = recorded["api"].as_str().unwrap();
    for case in recorded["viewed"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let directory = tempfile::tempdir()?;
        let store = Store::open(Options::new(StateDir::new(directory.path()))).await?;
        for mark in case["marks"].as_array().unwrap() {
            let values: Vec<_> = SCOPED.iter().map(|column| mark[*column].clone()).collect();
            let written = store.write(move |tx| -> Result<(), talia_store::Error> {
                let text = |at: usize| values[at].as_str().map(str::to_owned);
                tx.execute(
                    "INSERT INTO pull_request_files_viewed
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, '2026-01-01T00:00:00.000Z')",
                    (
                        text(0),
                        text(1),
                        text(2),
                        values[3].as_i64(),
                        text(4),
                        text(5),
                        text(6),
                    ),
                )?;
                Ok(())
            });
            written.await?;
        }
        let fake = Fake::start().await?;
        replay(&fake, api, std::slice::from_ref(case));
        let listing = unshared(&fake, environment(&fake, true))?.with_store(store.clone());
        for step in case["steps"].as_array().unwrap() {
            let input = &step["input"];
            let said = match step["method"].as_str().unwrap() {
                "filesViewed" => listing.files_viewed(input).await,
                _ => listing.set_files_viewed(input).await.map(|()| Value::Null),
            };
            let said = match said {
                Ok(found) => json!({ "ok": found }),
                Err(error) => json!({ "error": error }),
            };
            assert_eq!(said, step["answer"], "{name}");
        }
        let mut theirs = case["rows"].as_array().unwrap().clone();
        theirs.sort_by_key(|row| (row["viewer"].to_string(), row["path"].to_string()));
        let mut ours = ticks(&store).await?;
        ours.sort_by_key(|row| (row["viewer"].to_string(), row["path"].to_string()));
        assert_eq!(ours, theirs, "{name}");
        let seen = fake.server.seen();
        assert!(seen.iter().all(|one| one.method == "GET"), "{name}");
        store.close().await;
    }
    Ok(())
}

/// Without when the reads resume, which each run counts from its own clock.
fn untimed(said: &Value) -> String {
    let mut rest = said.to_string();
    let mut found = String::new();
    while let Some(at) = rest.find("Retry at ") {
        let after = at + "Retry at ".len();
        let end = rest[after..].find("Z.").map_or(after, |end| after + end);
        found.push_str(&rest[..after]);
        rest = rest.split_off(end);
    }
    found + &rest
}

#[tokio::test]
async fn a_rate_limit_pauses_what_upstream_pauses() -> anyhow::Result<()> {
    let recorded = recorded()?;
    let api = recorded["api"].as_str().unwrap();
    let pages = recorded["pages"].as_array().unwrap();
    for case in recorded["limited"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let steps = case["steps"].as_array().unwrap();
        let fake = Fake::start().await?;
        // The pages too, for what upstream held by then and did not ask.
        let answered: Vec<Value> = pages[..10].iter().chain(steps).cloned().collect();
        replay(&fake, api, &answered);
        let credentialed = case["credentialed"] != false;
        let listing = listing(&fake, environment(&fake, credentialed))?;
        for step in steps {
            let method = step["method"].as_str().unwrap();
            let input = &step["input"];
            let said = match method {
                "preview" => listing.preview(input).await,
                "diff" => listing.diff(input).await,
                "list" => listing.list(input).await,
                "detail" => listing.detail(input).await,
                "summary" => {
                    let read = listing.linked_summary(input).await.unwrap();
                    read.map_err(|error| error.wire())
                }
                _ => listing.act(method, input).await.map(|_| Value::Null),
            };
            let said = match said {
                Ok(found) => json!({ "ok": found }),
                Err(error) => json!({ "error": error }),
            };
            let seen = fake.server.take_seen();
            let theirs = step["asked"].as_array().unwrap();
            if theirs.is_empty() {
                assert!(seen.is_empty(), "{name} {method}: {seen:#?}");
            }
            let ours = asked_of(seen.iter().map(|one| one.path.as_str()));
            let theirs = asked_of(theirs.iter().map(|one| path_of(api, one)));
            assert!(ours.is_subset(&theirs), "{name} {method}: {ours:#?}");
            // A summary's error is told as the sync tells it, not as a page's.
            if method == "summary" {
                assert_eq!(said["error"]["_tag"], step["answer"]["error"]["_tag"]);
                continue;
            }
            assert_eq!(
                untimed(&comparable(method, said)),
                untimed(&comparable(method, step["answer"].clone())),
                "{name} {method}"
            );
        }
    }
    Ok(())
}

/// Bitbucket as the pages recorded it, but for pull request 4: its head is
/// `head` and the one status of that head is `job` in `state`.
fn building(fake: &Fake, api: &str, pages: &[Value], head: &str, job: &str, state: &str) {
    let here = format!("{}/2.0", fake.base);
    let mut replies = HashMap::new();
    for one in pages
        .iter()
        .flat_map(|case| case["asked"].as_array())
        .flatten()
    {
        let mut reply = Answer::recorded(&one["reply"]);
        reply.body = reply.body.replace(api, &here);
        replies.insert(asked_for(api, one), reply);
    }
    let status = json!({
        "key": job, "name": job, "state": state, "url": "https://ci.example.test/9",
        "commit": { "hash": head },
    });
    let head = head.to_owned();
    fake.server.handle(move |seen| {
        let asked = (seen.method.clone(), seen.path.clone());
        if seen.path.contains("/pullrequests/4/statuses") {
            return Some(Answer::ok(&json!({ "values": [status] })));
        }
        let mut reply = replies.get(&asked).cloned()?;
        if seen.path.ends_with("/pullrequests/4?fields=%2Bclosed_on") {
            let mut pull: Value = serde_json::from_str(&reply.body).ok()?;
            pull["source"]["commit"]["hash"] = json!(head);
            reply.body = pull.to_string();
        }
        Some(reply)
    });
}

#[tokio::test]
async fn a_watch_of_a_pull_request_tells_of_its_checks() -> anyhow::Result<()> {
    let recorded = recorded()?;
    let api = recorded["api"].as_str().unwrap();
    let pages = &recorded["pages"].as_array().unwrap()[..10];
    let (first, second) = ("b".repeat(40), "c".repeat(40));
    let fake = Fake::start().await?;
    building(&fake, api, pages, &first, "unit", "INPROGRESS");
    let listing = listing(&fake, environment(&fake, true))?;
    let server = Server::on("bitbucket.org", "acme/web", &[4]);
    server.watch(4).await;
    let watcher = server.over(Arc::new(Read(Arc::clone(&listing))));
    watcher.sweep().await;
    watcher.checks().await;
    assert_eq!(server.told(), Vec::<String>::new());

    // A build fails: the wake comes between sweeps, and names it.
    building(&fake, api, pages, &first, "unit", "FAILED");
    watcher.checks().await;
    let told = server.told();
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(told[0].contains("unit"), "{told:?}");

    // A new head has checks of its own, and none of the old head's.
    building(&fake, api, pages, &second, "lint", "FAILED");
    watcher.sweep().await;
    let told = server.told();
    assert_eq!(told.len(), 2, "{told:?}");
    assert!(told[1].contains("lint"), "{told:?}");
    assert!(!told[1].contains("unit"), "{told:?}");
    Ok(())
}

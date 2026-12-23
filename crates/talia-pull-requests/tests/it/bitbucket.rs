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
use talia_kernel::{BranchHead, BranchPullRequests as _, PullRequestCheckout as _};
use talia_prims::{SystemClock, SystemRandom, Uuids};
use talia_pull_requests::github::NoSettings;
use talia_pull_requests::{BranchLookup, Listing};
use talia_shell::ProjectShells;

use crate::fake::{Answer, Fake};
use crate::list::Projects;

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
            replies.insert(path_of(api, one).to_owned(), reply);
        }
    }
    fake.server
        .handle(move |seen| replies.get(&seen.path).cloned());
}

fn listing(fake: &Fake, env: HashMap<String, String>) -> anyhow::Result<Arc<Listing>> {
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
    Ok(Arc::new(listing))
}

/// What differs from one run to the next, or because these pages only read.
fn comparable(method: &str, mut answer: Value) -> Value {
    let listed = match method {
        "list" if answer["ok"].is_object() => Some(&mut answer["ok"]),
        "list" => answer["error"].get_mut("listResult"),
        _ => None,
    };
    if let Some(listed) = listed {
        listed["providers"][0]["actions"] = json!([]);
        for entry in listed["entries"].as_array_mut().into_iter().flatten() {
            entry["observedAt"] = json!(0);
        }
    }
    // Why it failed stays in the log.
    if let Some(error) = answer["error"].as_object_mut() {
        error.shift_remove("cause");
    }
    if method == "detail" && answer["ok"].is_object() {
        let ok = &mut answer["ok"];
        for key in ["capabilities", "mergeCapabilities", "viewerPermissions"] {
            ok[key] = Value::Null;
        }
        ok["observedAt"] = json!(0);
    }
    answer
}

/// What was asked. The pages only read, so nobody's permissions are asked
/// for, nor who the viewer is where only those need it.
fn asked_of<'a>(paths: impl IntoIterator<Item = &'a str>) -> BTreeSet<String> {
    paths
        .into_iter()
        .filter(|path| !path.contains("/permissions/repositories") && *path != "/2.0/user")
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
            if method == "detail" && said["ok"].is_object() {
                assert_eq!(said["ok"]["capabilities"]["actions"], json!([]), "{name}");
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

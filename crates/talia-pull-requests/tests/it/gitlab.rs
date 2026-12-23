//! Merge requests of a checkout on GitLab, and the pages that show them, over a
//! scripted `glab`.

use std::collections::HashMap;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{Value, json};
use talia_app::Want;
use talia_git::{GitDriver, GitSettings};
use talia_kernel::{PullRequestCheckout as _, PullRequestCreation as _};
use talia_prims::{SystemClock, SystemRandom, Uuids};
use talia_pull_requests::{BranchLookup, Listing};
use talia_shell::ProjectShells;

use crate::fake::Fake;
use crate::list::Projects;

/// Writes what it was run with, and lists one merge request once one was
/// opened. A fork's merge request names its project only by id.
const GLAB: &str = r#"#!/bin/sh
here=$(dirname "$0")
{ echo "$*"; echo "token=${GITLAB_TOKEN:-none}"; } >> "$here/glab-calls"
case "$*" in
  "mr list"*)
    if [ -f "$here/opened" ]; then cat "$here/listed"; else echo '[]'; fi ;;
  "api projects/:fullpath") echo '{"id":7,"path":"app","default_branch":"trunk"}' ;;
  "api projects/group%2Fapp")
    echo '{"path_with_namespace":"group/app","web_url":"https://gitlab.com/group/app",
      "http_url_to_repo":"https://gitlab.com/group/app.git",
      "ssh_url_to_repo":"git@gitlab.com:group/app.git"}' ;;
  "api --method POST"*)
    cat > "$here/description"; touch "$here/opened"; echo '{}' ;;
  *) echo "no such command" >&2; exit 1 ;;
esac
"#;

fn driver(env: &HashMap<String, String>) -> GitDriver {
    let settings = GitSettings::new(
        env.iter()
            .map(|(name, value)| (name.into(), value.into()))
            .collect(),
    );
    let uuids = Uuids::new(Arc::new(SystemRandom), Arc::new(SystemClock::new()));
    GitDriver::new(settings, Arc::new(uuids))
}

fn git(folder: &Path, args: &[&str]) {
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
}

struct Checkout {
    fake: Fake,
    folder: PathBuf,
    lookup: BranchLookup,
}

async fn checkout(remote: &str, token: Option<&str>) -> anyhow::Result<Checkout> {
    let fake = Fake::start().await?;
    let home = fake.dir.path().to_owned();
    let glab = home.join("glab");
    std::fs::write(&glab, GLAB)?;
    std::fs::set_permissions(&glab, std::fs::Permissions::from_mode(0o755))?;
    let folder = home.join("app");
    std::fs::create_dir(&folder)?;
    git(&folder, &["init", "-q", "-b", "feature"]);
    git(&folder, &["commit", "-q", "--allow-empty", "-m", "one"]);
    git(&folder, &["remote", "add", "origin", remote]);
    let mut env = HashMap::from([
        (
            "PATH".to_owned(),
            format!("{}:/usr/bin:/bin", home.display()),
        ),
        ("HOME".to_owned(), home.to_string_lossy().into_owned()),
        ("GIT_CONFIG_GLOBAL".to_owned(), "/dev/null".to_owned()),
    ]);
    if let Some(token) = token {
        env.insert("GITLAB_TOKEN".to_owned(), token.to_owned());
    }
    let lookup = BranchLookup::new(driver(&env), fake.github(), env);
    Ok(Checkout {
        fake,
        folder,
        lookup,
    })
}

fn calls(checkout: &Checkout) -> Vec<String> {
    let calls = checkout.fake.dir.path().join("glab-calls");
    let text = std::fs::read_to_string(calls).unwrap_or_default();
    text.lines().map(str::to_owned).collect()
}

fn listed(source_project_id: i64) -> Value {
    json!([{
        "iid": 4,
        "title": "Say more",
        "web_url": "https://gitlab.com/group/app/-/merge_requests/4",
        "source_branch": "feature",
        "target_branch": "trunk",
        "state": "opened",
        "draft": true,
        "source_project_id": source_project_id,
        "target_project_id": 7
    }])
}

#[tokio::test]
async fn a_merge_request_is_opened_and_then_found() -> anyhow::Result<()> {
    let checkout = checkout("git@gitlab.com:group/app.git", Some("not-a-real-token")).await?;
    let home = checkout.fake.dir.path();
    std::fs::write(home.join("listed"), listed(7).to_string())?;
    let cwd = checkout.folder.to_string_lossy().into_owned();
    let lookup = &checkout.lookup;

    let base = lookup.default_branch(&cwd).await.unwrap();
    assert_eq!(base.as_deref(), Some("trunk"));
    let head = lookup.published_head(&cwd, "feature", None, None).await;
    let none = lookup.open_pull_request(&cwd, &head, None).await.unwrap();
    assert_eq!(none, None);
    lookup
        .create_pull_request(&cwd, &head, "trunk", "Say more", "Why.\n")
        .await
        .unwrap();
    let found = lookup.open_pull_request(&cwd, &head, Some("trunk")).await;
    let found = found.unwrap().expect("the merge request");
    assert_eq!(found.number, 4);
    assert_eq!(found.url, "https://gitlab.com/group/app/-/merge_requests/4");
    assert!(found.draft);
    assert_eq!(std::fs::read_to_string(home.join("description"))?, "Why.\n");

    let calls = calls(&checkout);
    let posted = "api --method POST projects/:fullpath/merge_requests --raw-field \
                  source_branch=feature --raw-field target_branch=trunk --raw-field \
                  title=Say more --field description=@-";
    assert!(calls.iter().any(|call| call == posted), "{calls:#?}");
    // GitLab lists a branch's name in every fork: a whole page is asked for.
    let listed = calls.iter().filter(|call| call.starts_with("mr list"));
    for call in listed {
        assert!(call.contains("--per-page 100 "), "{call}");
    }
    // The token is `gitlab.com`'s, and so is the checkout.
    assert!(calls.contains(&"token=not-a-real-token".to_owned()));

    // GitLab reads a draft off the title.
    lookup
        .create_draft_pull_request(&cwd, &head, "trunk", "Say more", "")
        .await
        .unwrap();
    let posted = self::calls(&checkout);
    let drafted = posted
        .iter()
        .any(|call| call.contains("title=Draft: Say more "));
    assert!(drafted, "{posted:#?}");
    Ok(())
}

#[tokio::test]
async fn a_token_does_not_reach_another_host() -> anyhow::Result<()> {
    let checkout = checkout(
        "git@gitlab.example.com:group/app.git",
        Some("not-a-real-token"),
    )
    .await?;
    let cwd = checkout.folder.to_string_lossy().into_owned();
    checkout.lookup.default_branch(&cwd).await.unwrap();
    // An empty token, so `glab` uses that host's own login.
    assert_eq!(calls(&checkout), ["api projects/:fullpath", "token=none"]);
    Ok(())
}

/// Upstream's cases ("keeps the environment token from the host glab picks"),
/// and a port, which is another host.
#[tokio::test]
async fn a_token_goes_only_to_the_host_a_command_is_for() -> anyhow::Result<()> {
    const OWN: &str = "git@gitlab.com:group/app.git";
    const SELF_HOSTED: &str = "https://gitlab.example.com/group/app.git";
    let at = |host: &str| format!("https://{host}/group/app/-/merge_requests/42");
    let token = "not-a-real-token";
    for (remote, reference, sent) in [
        (OWN, "42".to_owned(), token),
        (SELF_HOSTED, "42".to_owned(), "none"),
        (OWN, at("gitlab.example.com"), "none"),
        (OWN, at("gitlab.com:8443"), "none"),
        (SELF_HOSTED, at("GitLab.com"), token),
    ] {
        let checkout = checkout(remote, Some(token)).await?;
        let cwd = checkout.folder.to_string_lossy().into_owned();
        // The scripted `glab` knows neither command; it has noted what it got.
        let _ = checkout.lookup.pull_request(&cwd, &reference).await;
        let _ = checkout.lookup.check_out(&cwd, &reference).await;
        let expected = format!("token={sent}");
        assert_eq!(
            calls(&checkout),
            [
                format!("mr view --output json -- {reference}"),
                expected.clone(),
                format!("mr checkout -- {reference}"),
                expected,
            ],
            "{remote} {reference}"
        );
    }
    Ok(())
}

/// Only a merge request that was asked for by name is one that was not found.
#[tokio::test]
async fn a_missing_merge_request_is_named_and_another_404_is_a_failed_command() -> anyhow::Result<()>
{
    let checkout = checkout("git@gitlab.com:group/app.git", None).await?;
    let cwd = checkout.folder.to_string_lossy().into_owned();
    let glab = checkout.fake.dir.path().join("glab");
    std::fs::write(
        &glab,
        "#!/bin/sh\necho '404 Not Found (HTTP 404)' >&2\nexit 1\n",
    )?;
    let named = checkout.lookup.pull_request(&cwd, "42").await;
    assert_eq!(
        named.expect_err("not there").detail,
        "Merge request 42 was not found. Check the MR number or URL and try again."
    );
    let cloned = checkout
        .lookup
        .clone_urls(&cwd, "gitlab.com", "group/gone")
        .await;
    assert_eq!(
        cloned.expect_err("not there").detail,
        "GitLab CLI command failed."
    );
    Ok(())
}

#[tokio::test]
async fn a_gitlab_merge_request_is_cloned_from_gitlab_whatever_the_checkout_is_on()
-> anyhow::Result<()> {
    let checkout = checkout("https://github.com/acme/other.git", None).await?;
    let cwd = checkout.folder.to_string_lossy().into_owned();
    let urls = checkout
        .lookup
        .clone_urls(&cwd, "gitlab.com", "group/app")
        .await;
    let urls = urls.expect("asked of GitLab");
    // As upstream, the page is the HTTPS address.
    assert_eq!(urls.https, "https://gitlab.com/group/app");
    assert_eq!(urls.ssh, "git@gitlab.com:group/app.git");
    assert_eq!(calls(&checkout)[0], "api projects/group%2Fapp");
    Ok(())
}

/// A `glab` that answers what upstream's was answered when the expectations
/// were recorded (`upstream/gitlab.mjs`), by the command; the GraphQL reads by
/// what they ask for.
fn replay(home: &Path, cases: &[Value]) -> anyhow::Result<()> {
    let mut plain = String::new();
    let asked = cases.iter().flat_map(|case| case["asked"].as_array());
    for (at, one) in asked.flatten().enumerate() {
        let args = one["args"].as_array().unwrap();
        let reply = one["reply"].to_string();
        if args[1] == "graphql" {
            let body = one["stdin"].as_str().unwrap();
            let file = ["headPipeline", "diffStatsSummary", "userPermissions"]
                .into_iter()
                .find(|marker| body.contains(marker));
            if let Some(file) = file {
                std::fs::write(home.join(file), reply)?;
            }
            continue;
        }
        let path = args[1].as_str().unwrap();
        std::fs::write(home.join(format!("reply-{at}")), reply)?;
        plain.push_str(&format!("  \"api {path}\") cat \"$here/reply-{at}\" ;;\n"));
    }
    let script = format!(
        r#"#!/bin/sh
here=$(dirname "$0")
echo "$*" >> "$here/glab-calls"
case "$*" in
  "api graphql"*)
    body=$(cat)
    case "$body" in
      *headPipeline*) cat "$here/headPipeline" ;;
      *diffStatsSummary*) cat "$here/diffStatsSummary" ;;
      *userPermissions*) cat "$here/userPermissions" ;;
      *) echo '{{"data":{{}}}}' ;;
    esac ;;
{plain}  *) echo "404 Not Found: $*" >&2; exit 1 ;;
esac
"#
    );
    let glab = home.join("glab");
    std::fs::write(&glab, script)?;
    std::fs::set_permissions(&glab, std::fs::Permissions::from_mode(0o755))?;
    Ok(())
}

/// What differs from one run to the next, or because these pages only read.
fn comparable(method: &str, mut answer: Value) -> Value {
    let ok = &mut answer["ok"];
    match method {
        "list" => {
            ok["providers"][0]["actions"] = json!([]);
            for entry in ok["entries"].as_array_mut().into_iter().flatten() {
                entry["observedAt"] = json!(0);
            }
        }
        "detail" => {
            for key in ["capabilities", "mergeCapabilities", "viewerPermissions"] {
                ok[key] = Value::Null;
            }
            ok["observedAt"] = json!(0);
            ok["workspaceRoot"] = Value::Null;
        }
        "diff" => ok["withheldFilesReadable"] = Value::Null,
        _ => {}
    }
    answer
}

/// A merge request on gitlab.com with no checkout there needs a project; with
/// one, another repository of that host is read through it.
#[tokio::test]
async fn a_merge_request_of_a_repository_without_a_checkout() -> anyhow::Result<()> {
    let cases: Vec<Value> = serde_json::from_str(include_str!("../upstream/expected/gitlab.json"))?;
    let asked = cases.iter().find(|case| case["method"] == "detail");
    let mut input = asked.unwrap()["input"].clone();
    input["repository"] = json!("elsewhere/group/tool");
    input["host"] = json!("gitlab.com");
    for (provider, host) in [("github", "github.com"), ("gitlab", "gitlab.com")] {
        let fake = Fake::start().await?;
        let home = fake.dir.path().to_owned();
        replay(&home, &cases)?;
        let project = serde_json::from_value(json!({
            "id": "app",
            "title": "app",
            "workspaceRoot": home,
            "repositoryIdentity": {
                "canonicalKey": format!("{host}/acme/app"),
                "locator": {
                    "source": "git-remote",
                    "remoteName": "origin",
                    "remoteUrl": format!("git@{host}:acme/app.git"),
                },
                "provider": provider,
                "owner": "acme",
                "name": "app",
                "displayName": "acme/app",
            },
            "defaultModelSelection": null,
            "scripts": [],
            "createdAt": "2026-01-01T00:00:00.000Z",
            "updatedAt": "2026-01-01T00:00:00.000Z",
        }))?;
        let shells: Arc<dyn ProjectShells> = Arc::new(Projects(vec![project]));
        let env = HashMap::from([
            (
                "PATH".to_owned(),
                format!("{}:/usr/bin:/bin", home.display()),
            ),
            ("HOME".to_owned(), home.to_string_lossy().into_owned()),
        ]);
        let listing = Listing::new(
            fake.github(),
            driver(&env),
            Want::ready(shells),
            Arc::new(SystemClock::new()),
        )
        .with_gitlab(env);
        let listing = Arc::new(listing);
        input["projectId"] = json!("app");
        let said = listing.detail(&input).await;
        let asked = std::fs::read_to_string(home.join("glab-calls")).unwrap_or_default();
        if provider == "gitlab" {
            assert!(
                asked.contains("elsewhere%2Fgroup%2Ftool"),
                "{said:?}\n{asked}"
            );
        } else {
            let refused = said.expect_err("no project is on that host");
            assert_eq!(
                refused,
                json!({
                    "_tag": "PullRequestUnavailableError",
                    "reason": "repository-without-project",
                    "host": "gitlab.com",
                })
            );
            assert_eq!(asked, "");
        }
    }
    Ok(())
}

#[tokio::test]
async fn the_pages_of_a_gitlab_project_answer_as_upstream_does() -> anyhow::Result<()> {
    let cases: Vec<Value> = serde_json::from_str(include_str!("../upstream/expected/gitlab.json"))?;
    let fake = Fake::start().await?;
    let home = fake.dir.path().to_owned();
    replay(&home, &cases)?;
    let project = serde_json::from_value(json!({
        "id": "app",
        "title": "app",
        "workspaceRoot": home,
        "repositoryIdentity": {
            "canonicalKey": "gitlab.com/acme/group/app",
            "locator": {
                "source": "git-remote",
                "remoteName": "origin",
                "remoteUrl": "git@gitlab.com:acme/group/app.git",
            },
            "provider": "gitlab",
            "owner": "acme/group",
            "name": "app",
            "displayName": "acme/group/app",
        },
        "defaultModelSelection": null,
        "scripts": [],
        "createdAt": "2026-01-01T00:00:00.000Z",
        "updatedAt": "2026-01-01T00:00:00.000Z",
    }))?;
    let shells: Arc<dyn ProjectShells> = Arc::new(Projects(vec![project]));
    let env = HashMap::from([
        (
            "PATH".to_owned(),
            format!("{}:/usr/bin:/bin", home.display()),
        ),
        ("HOME".to_owned(), home.to_string_lossy().into_owned()),
    ]);
    let listing = Listing::new(
        fake.github(),
        driver(&env),
        Want::ready(shells),
        Arc::new(SystemClock::new()),
    )
    .with_gitlab(env);
    let listing = Arc::new(listing);

    for case in &cases {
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
        if method == "summary" {
            // What a link keeps of it, which is all that is read.
            crate::sync::same_summary(&said, &case["answer"]);
            continue;
        }
        if method == "detail" {
            assert_eq!(said["ok"]["capabilities"]["actions"], json!([]));
        }
        assert_eq!(
            comparable(method, said),
            comparable(method, case["answer"].clone()),
            "{method}"
        );
    }
    Ok(())
}

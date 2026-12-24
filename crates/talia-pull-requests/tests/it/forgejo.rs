//! The pages of a project on Forgejo, over a scripted `gt`.

use std::collections::{BTreeSet, HashMap};
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::sync::Arc;

use serde_json::{Value, json};
use talia_app::Want;
use talia_git::{GitDriver, GitSettings};
use talia_kernel::{PullRequestCheckout as _, PullRequestCreation as _};
use talia_prims::{SystemClock, SystemRandom, Uuids};
use talia_pull_requests::{BranchLookup, Listing};
use talia_shell::ProjectShells;
use talia_store::{Options, StateDir, Store};

use crate::fake::Fake;
use crate::list::Projects;
use crate::ticks::Ticks;

const HOST: &str = "forgejo.example.test";

fn environment(home: &Path) -> HashMap<String, String> {
    HashMap::from([
        (
            "PATH".to_owned(),
            format!("{}:/usr/bin:/bin", home.display()),
        ),
        ("HOME".to_owned(), home.to_string_lossy().into_owned()),
        ("GIT_CONFIG_GLOBAL".to_owned(), "/dev/null".to_owned()),
    ])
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

pub(crate) fn program(home: &Path, script: &str) -> anyhow::Result<()> {
    let gt = home.join("gt");
    std::fs::write(&gt, script)?;
    std::fs::set_permissions(&gt, std::fs::Permissions::from_mode(0o755))?;
    Ok(())
}

/// `cat` and `dirname` alone, for a made-up program whose `PATH` is `folder`:
/// no other program of this machine can run there.
pub(crate) fn link_tools(folder: &Path) -> anyhow::Result<()> {
    // A Mac has `cat` only in `/bin`, and `dirname` only in `/usr/bin`.
    for tool in ["/bin/cat", "/usr/bin/dirname"] {
        let name = Path::new(tool).file_name().unwrap();
        std::os::unix::fs::symlink(tool, folder.join(name))?;
    }
    Ok(())
}

/// The folder in `home` where `fj` keeps its accounts, `keys.json`.
pub(crate) fn fj_folder(home: &Path) -> std::path::PathBuf {
    home.join(if cfg!(target_os = "macos") {
        "Library/Application Support/forgejo-cli.forgejo-cli"
    } else {
        ".local/share/forgejo-cli"
    })
}

/// A `gt` that answers what upstream's was answered in one case when the
/// expectations were recorded (`upstream/forgejo.mjs`), and notes each call.
pub(crate) fn replay(home: &Path, case: &Value) -> anyhow::Result<()> {
    let mut replies = String::new();
    for (at, one) in case["asked"].as_array().into_iter().flatten().enumerate() {
        let reply = &one["reply"];
        let status = reply["status"].as_u64().unwrap_or(200);
        let body = match reply["text"].as_str() {
            Some(text) => text.to_owned(),
            None => reply["body"].to_string(),
        };
        std::fs::write(home.join(format!("reply-{at}")), body)?;
        let rel = if reply["more"] == true {
            "next"
        } else {
            "last"
        };
        let (method, path) = (
            one["method"].as_str().unwrap(),
            one["path"].as_str().unwrap(),
        );
        let exit = i32::from(status >= 300);
        // What a later read of another path answers once this was asked.
        let mut then = String::new();
        if let Some(path) = one["then"]["path"].as_str() {
            let asked = case["asked"].as_array().unwrap();
            let changed = asked
                .iter()
                .position(|other| other["method"] == "GET" && other["path"] == path)
                .unwrap();
            let body = match one["then"]["text"].as_str() {
                Some(text) => text.to_owned(),
                None => one["then"]["body"].to_string(),
            };
            std::fs::write(home.join(format!("then-{at}")), body)?;
            then = format!("cp \"$here/then-{at}\" \"$here/reply-{changed}\"; ");
        }
        replies.push_str(&format!(
            "  \"{method} {path}\") {then}echo \"HTTP/1.1 {status}\" >&2; \
             echo \"Link: <x>; rel={rel}\" >&2; cat \"$here/reply-{at}\"; exit {exit} ;;\n"
        ));
    }
    program(
        home,
        &format!(
            r#"#!/bin/sh
here=$(dirname "$0")
if [ "$1" = auth ]; then
  echo '[{{"host":"https://{HOST}","user":"octo","active":true}}]'
  exit 0
fi
method= body= url=
while [ $# -gt 0 ]; do
  case "$1" in
    --method) method=$2; shift ;;
    --input) body=$(cat); shift ;;
  esac
  url=$1
  shift
done
path=${{url#https://{HOST}/api/v1/}}
echo "$method $path $body" >> "$here/gt-calls"
case "$method $path" in
{replies}  *) echo "HTTP/1.1 404" >&2; echo '{{"message":"not recorded"}}'; exit 1 ;;
esac
"#
        ),
    )
}

fn listing(fake: &Fake) -> anyhow::Result<Arc<Listing>> {
    listing_of(fake, &format!("https://{HOST}/acme/app.git"))
}

/// The listing of one project, whose remote is `remote_url`.
fn listing_of(fake: &Fake, remote_url: &str) -> anyhow::Result<Arc<Listing>> {
    let name = match remote_url.contains("/site") {
        true => "site",
        false => "app",
    };
    listing_over(
        fake,
        json!({
            "canonicalKey": format!("{HOST}/acme/{name}"),
            "locator": {
                "source": "git-remote",
                "remoteName": "origin",
                "remoteUrl": remote_url,
            },
            "provider": "forgejo",
            "owner": "acme",
            "name": name,
            "displayName": format!("acme/{name}"),
        }),
    )
}

/// The listing of one project of the repository `identity` names.
fn listing_over(fake: &Fake, identity: Value) -> anyhow::Result<Arc<Listing>> {
    let home = fake.dir.path();
    let project = serde_json::from_value(json!({
        "id": "app",
        "title": "app",
        "workspaceRoot": home,
        "repositoryIdentity": identity,
        "defaultModelSelection": null,
        "scripts": [],
        "createdAt": "2026-01-01T00:00:00.000Z",
        "updatedAt": "2026-01-01T00:00:00.000Z",
    }))?;
    let shells: Arc<dyn ProjectShells> = Arc::new(Projects(vec![project]));
    let env = environment(home);
    let git = driver(&env);
    let listing = Listing::new(
        fake.github(),
        git,
        Want::ready(shells),
        Arc::new(SystemClock::new()),
    );
    Ok(Arc::new(listing.with_forgejo(env)))
}

/// What differs from one run to the next, and what talia does not build yet.
fn comparable(method: &str, mut answer: Value) -> Value {
    if let Some(error) = answer.get_mut("error").and_then(Value::as_object_mut) {
        error.remove("cause");
        return answer;
    }
    let ok = &mut answer["ok"];
    match method {
        "list" => {
            for entry in ok["entries"].as_array_mut().into_iter().flatten() {
                entry["observedAt"] = json!(0);
            }
        }
        "detail" => {
            ok["workspaceRoot"] = Value::Null;
            ok["observedAt"] = json!(0);
        }
        _ => {}
    }
    answer
}

/// Each request once, as `method path body`.
fn requests(case: &Value) -> BTreeSet<String> {
    let asked = case["asked"].as_array().into_iter().flatten();
    asked
        .map(|one| {
            let body = one.get("body").map(Value::to_string).unwrap_or_default();
            let method = one["method"].as_str().unwrap();
            format!("{method} {} {body}", one["path"].as_str().unwrap())
        })
        .collect()
}

#[tokio::test]
async fn the_pages_of_a_forgejo_project_answer_as_upstream_does() -> anyhow::Result<()> {
    let cases: Vec<Value> =
        serde_json::from_str(include_str!("../upstream/expected/forgejo.json"))?;
    for case in &cases {
        let name = case["name"].as_str().unwrap();
        let method = case["method"].as_str().unwrap();
        let input = &case["input"];
        let fake = Fake::start().await?;
        replay(fake.dir.path(), case)?;
        let listing = listing(&fake)?;
        let said = match method {
            "list" => listing.list(input).await,
            "detail" => listing.detail(input).await,
            "activity" => listing.activity(input).await,
            "diff" => listing.diff(input).await,
            "preview" => listing.preview(input).await,
            "summary" => {
                let read = listing.linked_summary(input).await.unwrap();
                read.map_err(|error| error.wire())
            }

            "labelCandidates" => listing.choices(method, input).await,
            _ => listing.act(method, input).await.map(|_| Value::Null),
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
        assert_eq!(
            comparable(method, said),
            comparable(method, case["answer"].clone()),
            "{name}"
        );
        let calls = std::fs::read_to_string(fake.dir.path().join("gt-calls"))?;
        let calls: BTreeSet<String> = calls
            .lines()
            .map(|line| {
                let mut parts = line.splitn(3, ' ');
                let (method, path) = (parts.next().unwrap(), parts.next().unwrap());
                let body = parts.next().unwrap_or_default();
                // As the recorder wrote the body, whatever order its keys had.
                let body = match serde_json::from_str::<Value>(body) {
                    Ok(body) => body.to_string(),
                    Err(_) => String::new(),
                };
                format!("{method} {path} {body}")
            })
            .collect();
        // A failed read stops upstream's others before they start; talia's
        // are already on their way.
        if case["answer"].get("error").is_some() {
            assert!(calls.is_superset(&requests(case)), "{name}: {calls:#?}");
        } else {
            assert_eq!(calls, requests(case), "{name}");
        }
    }
    Ok(())
}

/// A pull request of a repository that no project has is read and answered
/// through another checkout on the host, as upstream's `requireProject` does.
#[tokio::test]
async fn a_pull_request_of_another_forgejo_repository_is_read() -> anyhow::Result<()> {
    let text = include_str!("../upstream/expected/forgejo_elsewhere.json");
    let cases: Vec<Value> = serde_json::from_str(text)?;
    for case in &cases {
        let name = &case["name"];
        let method = case["method"].as_str().unwrap();
        let input = &case["input"];
        let fake = Fake::start().await?;
        replay(fake.dir.path(), case)?;
        let listing = listing_of(&fake, &format!("https://{HOST}/acme/site.git"))?;
        let said = match method {
            "detail" => listing.detail(input).await,
            "activity" => listing.activity(input).await,
            "diff" => listing.diff(input).await,
            "summary" => {
                assert!(listing.linked_summary(input).await.is_some(), "{name}");
                continue;
            }
            _ => listing.act(method, input).await.map(|_| Value::Null),
        };
        let said = said.map_err(|error| anyhow::anyhow!("{name}: {error}"))?;
        assert_eq!(
            comparable(method, json!({ "ok": said })),
            comparable(method, case["answer"].clone()),
            "{name}"
        );
    }
    Ok(())
}

/// With no checkout of anything on codeberg.org, its pull requests are read
/// and answered through the selected project, as upstream does.
#[tokio::test]
async fn codeberg_is_read_without_a_checkout_of_it() -> anyhow::Result<()> {
    let text = include_str!("../upstream/expected/forgejo_public.json");
    let cases: Vec<Value> = serde_json::from_str(text)?;
    for case in &cases {
        let name = &case["name"];
        let method = case["method"].as_str().unwrap();
        let input = &case["input"];
        let fake = Fake::start().await?;
        replay(fake.dir.path(), case)?;
        // The account and the server are codeberg.org's, but in the case of
        // a person who is signed in elsewhere only.
        if case["answer"]["error"].is_null() {
            let gt = fake.dir.path().join("gt");
            let script = std::fs::read_to_string(&gt)?.replace(HOST, "codeberg.org");
            std::fs::write(&gt, script)?;
        }
        let listing = listing_over(
            &fake,
            json!({
                "canonicalKey": "github.com/acme/tool",
                "locator": {
                    "source": "git-remote",
                    "remoteName": "origin",
                    "remoteUrl": "https://github.com/acme/tool.git",
                },
                "provider": "github",
                "owner": "acme",
                "name": "tool",
                "displayName": "acme/tool",
            }),
        )?;
        let said = match method {
            "detail" => listing.detail(input).await,
            "activity" => listing.activity(input).await,
            "diff" => listing.diff(input).await,
            "summary" => {
                assert!(listing.linked_summary(input).await.is_some(), "{name}");
                continue;
            }
            _ => listing.act(method, input).await.map(|_| Value::Null),
        };
        let said = match said {
            Ok(said) => json!({ "ok": said }),
            Err(error) => json!({ "error": error }),
        };
        assert_eq!(
            comparable(method, said),
            comparable(method, case["answer"].clone()),
            "{name}"
        );
    }
    Ok(())
}

/// The calls of `gt` that change something, in order.
fn written(calls: &str) -> Vec<String> {
    calls
        .lines()
        .filter(|line| !line.starts_with("GET "))
        .map(|line| {
            let mut parts = line.splitn(3, ' ');
            let (method, path) = (parts.next().unwrap(), parts.next().unwrap());
            let body = serde_json::from_str::<Value>(parts.next().unwrap_or_default());
            let body = body.map(|body| body.to_string()).unwrap_or_default();
            format!("{method} {path} {body}")
        })
        .collect()
}

async fn acted(case: &Value) -> anyhow::Result<(Value, String)> {
    let method = case["method"].as_str().unwrap();
    let input = &case["input"];
    let fake = Fake::start().await?;
    replay(fake.dir.path(), case)?;
    let listing = listing(&fake)?;
    let said = match method {
        "detail" => listing.detail(input).await,
        "reviewerCandidates" => listing.choices(method, input).await,
        _ => listing.act(method, input).await.map(|_| Value::Null),
    };
    let said = match said {
        Ok(found) => json!({ "ok": found }),
        Err(error) => json!({ "error": error }),
    };
    let calls = std::fs::read_to_string(fake.dir.path().join("gt-calls")).unwrap_or_default();
    Ok((said, calls))
}

#[tokio::test]
async fn what_is_done_on_forgejo_is_asked_as_upstream_asks_it() -> anyhow::Result<()> {
    let cases: Vec<Value> =
        serde_json::from_str(include_str!("../upstream/expected/forgejo_act.json"))?;
    for case in &cases {
        let name = case["name"].as_str().unwrap();
        let method = case["method"].as_str().unwrap();
        let (said, calls) = acted(case).await?;
        assert_eq!(
            comparable(method, said),
            comparable(method, case["answer"].clone()),
            "{name}"
        );
        let expected: Vec<String> = requests_in_order(case);
        assert_eq!(written(&calls), expected, "{name}");
    }
    Ok(())
}

/// The recorded requests that change something.
fn requests_in_order(case: &Value) -> Vec<String> {
    let asked = case["asked"].as_array().into_iter().flatten();
    asked
        .filter(|one| one["method"] != "GET")
        .map(|one| {
            let body = one.get("body").map(Value::to_string).unwrap_or_default();
            let method = one["method"].as_str().unwrap();
            format!("{method} {} {body}", one["path"].as_str().unwrap())
        })
        .collect()
}

/// A write whose answer says neither yes nor no is never read as nothing
/// done: a merge is looked up, and counts only at the head the person saw.
#[tokio::test]
async fn a_forgejo_write_without_a_clear_answer_may_have_landed() -> anyhow::Result<()> {
    let cases: Vec<Value> =
        serde_json::from_str(include_str!("../upstream/expected/forgejo_act.json"))?;
    let named = |name: &str| cases.iter().find(|case| case["name"] == name).unwrap();
    let head = "b".repeat(40);
    let with = |name: &str, path: &str, reply: Value| {
        let mut case = named(name).clone();
        for one in case["asked"].as_array_mut().unwrap() {
            let at = format!(
                "{} {}",
                one["method"].as_str().unwrap(),
                one["path"].as_str().unwrap()
            );
            if at == path {
                one["reply"] = reply.clone();
            }
        }
        case
    };
    let lost = json!({ "status": 502, "body": { "message": "bad gateway" } });
    let merge = "POST repos/acme/app/pulls/4/merge";
    let pull = |merged: bool, sha: &str| {
        let case = named("a merge");
        let asked = case["asked"].as_array().unwrap();
        let read = asked
            .iter()
            .find(|one| one["path"] == "repos/acme/app/pulls/4");
        let mut pull = read.unwrap()["reply"]["body"].clone();
        pull["merged"] = json!(merged);
        pull["head"]["sha"] = json!(sha);
        json!({ "body": pull })
    };
    let unclear = "look at the pull request before trying again";
    let detail = |said: &Value| {
        said["error"]["detail"]
            .as_str()
            .unwrap_or_default()
            .to_owned()
    };

    let case = with("a merge", merge, lost.clone());
    let (said, _) = acted(&case).await?;
    assert!(detail(&said).contains(unclear), "{said}");

    let mut case = with("a merge", merge, lost.clone());
    let merged = pull(true, &head);
    for one in case["asked"].as_array_mut().unwrap() {
        if one["path"] == "repos/acme/app/pulls/4" {
            one["reply"] = merged.clone();
        }
    }
    let (said, calls) = acted(&case).await?;
    assert_eq!(said, json!({ "ok": null }));
    assert_eq!(written(&calls).len(), 1, "sent once: {calls}");

    // Merged at a head the person never saw.
    let mut case = with("a merge", merge, lost.clone());
    for one in case["asked"].as_array_mut().unwrap() {
        if one["method"] == "POST" {
            one["then"] = json!({
                "path": "repos/acme/app/pulls/4",
                "body": pull(true, &"d".repeat(40))["body"],
            });
        }
    }
    let (said, _) = acted(&case).await?;
    assert!(detail(&said).contains(unclear), "{said}");

    // The branch is deleted after the merge, and a refusal of that says
    // nothing about the merge.
    let denied = json!({ "status": 403, "body": { "message": "denied" } });
    let elsewhere = pull(true, &"d".repeat(40))["body"].clone();
    for (look, told) in [
        (json!({ "text": "<html>" }), true),
        (json!({ "body": elsewhere }), true),
        (json!({ "body": pull(false, &head)["body"] }), false),
    ] {
        let mut case = with("a merge", merge, denied.clone());
        for one in case["asked"].as_array_mut().unwrap() {
            if one["path"] == "repos/acme/app" {
                one["reply"]["body"]["default_delete_branch_after_merge"] = json!(true);
            }
            if one["method"] == "POST" {
                let mut then = look.clone();
                then["path"] = json!("repos/acme/app/pulls/4");
                one["then"] = then;
            }
        }
        let (said, _) = acted(&case).await?;
        assert_eq!(detail(&said).contains(unclear), told, "{said}");
    }

    // The new title is taken and nothing readable comes back.
    let patch = "PATCH repos/acme/app/pulls/4";
    for name in ["returned to a draft", "marked ready"] {
        let mut case = with(name, patch, json!({ "text": "<html>" }));
        for one in case["asked"].as_array_mut().unwrap() {
            if one["method"] == "PATCH" {
                one["then"] = json!({ "path": "repos/acme/app/pulls/4", "text": "<html>" });
            }
        }
        let (said, _) = acted(&case).await?;
        assert!(detail(&said).contains(unclear), "{name}: {said}");
    }

    // A first prefix comes off and a second cannot.
    let mut case = named("marked ready").clone();
    for one in case["asked"].as_array_mut().unwrap() {
        if one["method"] == "PATCH" {
            one["reply"]["body"]["title"] = json!("WIP:");
            one["reply"]["body"]["draft"] = json!(true);
        }
    }
    let (said, _) = acted(&case).await?;
    assert!(detail(&said).contains("already been removed"), "{said}");

    let comment = "POST repos/acme/app/issues/4/comments";
    let (said, _) = acted(&with("a comment", comment, lost)).await?;
    assert!(detail(&said).contains(unclear), "{said}");
    let (said, _) = acted(named("a comment the server refuses")).await?;
    assert!(!detail(&said).contains(unclear), "{said}");
    Ok(())
}

/// An HTTP failure, a `gt` of some other make, and no `gt` at all.
#[tokio::test]
async fn files_ticked_as_viewed_on_forgejo_are_kept_as_upstream_keeps_them() -> anyhow::Result<()> {
    let cases: Vec<Value> =
        serde_json::from_str(include_str!("../upstream/expected/forgejo_viewed.json"))?;
    for case in &cases {
        let ticks = Ticks::seeded(case).await?;
        let fake = Fake::start().await?;
        replay(fake.dir.path(), case)?;
        let listing = Arc::into_inner(listing(&fake)?).unwrap();
        ticks
            .take(&listing.with_store(ticks.store.clone()), case)
            .await?;
        ticks.store.close().await;
    }
    Ok(())
}

#[tokio::test]
async fn a_server_that_cannot_be_asked_is_said_so() -> anyhow::Result<()> {
    let signed_out = "#!/bin/sh\nif [ \"$1\" = auth ]; then echo '[]'; exit 0; fi\nexit 1\n";
    let other = "#!/bin/sh\nexit 2\n";
    let detail = json!({
        "host": HOST, "projectId": "app", "repository": "acme/app", "number": 4,
    });
    for (script, wanted) in [
        (Some(signed_out), "cli-unauthenticated"),
        // Upstream files another program of that name under a missing one.
        (Some(other), "cli-missing"),
        (None, "cli-missing"),
    ] {
        let fake = Fake::start().await?;
        let home = fake.dir.path();
        if let Some(script) = script {
            program(home, script)?;
        }
        let listing = listing(&fake)?;
        let listed = listing.list(&json!({ "state": "open" })).await;
        let listed = listed.expect("a list, with what could not be read");
        assert_eq!(listed["providers"][0]["configured"], false, "{wanted}");
        assert_eq!(
            listed["errors"][0]["message"],
            "acme/app could not be read."
        );
        let error = listing.detail(&detail).await.expect_err("nothing to show");
        assert!(error.to_string().contains(wanted), "{error}");
    }
    Ok(())
}

/// Notes what it is asked and answers as a server with one pull request of the
/// branch once one was opened.
const REPOSITORY_GT: &str = r##"#!/bin/sh
here=$(dirname "$0")
if [ "$1" = auth ]; then
  echo '[{"host":"https://forgejo.example.test","user":"octo","active":true}]'
  exit 0
fi
echo "$*" >> "$here/gt-calls"
if [ "$1" = pr ]; then exit 0; fi
body=
case "$*" in *"--input -"*) body=$(cat) ;; esac
ok() { echo "HTTP/1.1 200" >&2; cat; exit 0; }
case "$*" in
  *"--method POST"*) printf '%s\n' "$body" > "$here/sent"; touch "$here/opened"; echo '{}' | ok ;;
  */pulls/4) cat "$here/pull" | ok ;;
  *"/pulls?state="*"page=1")
    if [ -f "$here/opened" ]; then
      { printf '['; cat "$here/pull"; printf ']'; } | ok
    else
      echo '[]' | ok
    fi ;;
  *"/pulls?"*) echo '[]' | ok ;;
  */repos/acme/app) echo '{"default_branch":"trunk"}' | ok ;;
  *) echo "HTTP/1.1 404" >&2; echo '{}'; exit 1 ;;
esac
"##;

#[tokio::test]
async fn a_pull_request_is_opened_found_and_checked_out() -> anyhow::Result<()> {
    let fake = Fake::start().await?;
    let home = fake.dir.path().to_owned();
    program(&home, REPOSITORY_GT)?;
    let folder = home.join("app");
    std::fs::create_dir(&folder)?;
    git(&folder, &["init", "-q", "-b", "feature"]);
    git(&folder, &["commit", "-q", "--allow-empty", "-m", "one"]);
    let remote = "https://forgejo.example.test/acme/app.git";
    git(&folder, &["remote", "add", "origin", remote]);
    let pull = json!({
        "number": 4,
        "title": "WIP: Say more",
        "html_url": "https://forgejo.example.test/acme/app/pulls/4",
        "state": "open",
        "merged": false,
        "head": {
            "ref": "feature",
            "sha": "b".repeat(40),
            "repo": { "full_name": "acme/app", "owner": { "login": "acme" } },
        },
        "base": { "ref": "trunk", "sha": "a".repeat(40), "repo": { "full_name": "acme/app" } },
        "updated_at": "2026-01-02T00:00:00Z",
    });
    std::fs::write(home.join("pull"), pull.to_string())?;
    let env = environment(&home);
    let lookup = BranchLookup::new(driver(&env), fake.github(), env);
    let cwd = folder.to_string_lossy().into_owned();

    let base = lookup.default_branch(&cwd).await.unwrap();
    assert_eq!(base.as_deref(), Some("trunk"));
    let head = lookup.published_head(&cwd, "feature", None, None).await;
    assert_eq!(
        lookup.open_pull_request(&cwd, &head, None).await.unwrap(),
        None
    );
    lookup
        .create_draft_pull_request(&cwd, &head, "trunk", "Say more", "Why.\n")
        .await
        .unwrap();
    let sent: Value = serde_json::from_str(&std::fs::read_to_string(home.join("sent"))?)?;
    assert_eq!(
        sent,
        json!({ "base": "trunk", "head": "feature", "title": "WIP: Say more", "body": "Why.\n" })
    );
    let found = lookup.open_pull_request(&cwd, &head, Some("trunk")).await;
    let found = found.unwrap().expect("the pull request");
    assert_eq!(found.number, 4);
    assert!(found.draft);

    let address = "https://forgejo.example.test/acme/app/pulls/4";
    let named = lookup.pull_request(&cwd, address).await.unwrap();
    assert_eq!((named.number, named.base.as_str()), (4, "trunk"));
    let elsewhere = "https://forgejo.example.test/acme/other/pulls/4";
    let refused = lookup.pull_request(&cwd, elsewhere).await.unwrap_err();
    assert!(refused.detail.contains("another repository"), "{refused:?}");

    lookup.check_out(&cwd, "4").await.unwrap();
    let calls = std::fs::read_to_string(home.join("gt-calls"))?;
    let checkout = "pr checkout 4 --host https://forgejo.example.test --user octo --repo acme/app";
    assert!(calls.lines().any(|line| line == checkout), "{calls}");
    Ok(())
}

/// A set of labels is only written from an answer that names them all: an
/// organization's label comes off by replacing the set.
#[tokio::test]
async fn labels_are_not_replaced_from_an_answer_that_does_not_name_them() -> anyhow::Result<()> {
    const GT: &str = r##"#!/bin/sh
here=$(dirname "$0")
if [ "$1" = auth ]; then
  echo '[{"host":"https://forgejo.example.test","user":"octo","active":true}]'
  exit 0
fi
echo "$*" >> "$here/gt-calls"
ok() { echo "HTTP/1.1 200" >&2; echo "Link: <x>; rel=last" >&2; cat; exit 0; }
case "$*" in
  *"--method PUT"* | *"--method DELETE"*) echo '{}' | ok ;;
  */user) echo '{"login":"octo"}' | ok ;;
  */repos/acme/app) echo '{"permissions":{"push":true,"admin":true}}' | ok ;;
  */pulls/4)
    # The permissions and the first read, then what is asked to be replaced.
    echo read >> "$here/reads"
    if [ "$(wc -l < "$here/reads")" -gt "$(cat "$here/whole")" ]; then
      cat "$here/then" | ok
    else
      echo '{"labels":[{"id":1,"name":"bug"},{"id":9,"name":"team/alpha"}]}' | ok
    fi ;;
  */orgs/acme/labels*) echo '[{"id":9,"name":"team/alpha"}]' | ok ;;
  */repos/acme/app/labels*) echo '[{"id":1,"name":"bug"}]' | ok ;;
  *) echo "HTTP/1.1 404" >&2; echo '{}'; exit 1 ;;
esac
"##;
    let input = json!({
        "host": HOST, "projectId": "app", "repository": "acme/app", "number": 4,
        "labels": ["team/alpha"], "applied": false,
    });
    // Unreadable from the first read on, and then only once they are replaced.
    for whole in ["1", "2"] {
        for then in ["{}", r#"{"labels":null}"#, r#"{"labels":[{"name":"bug"}]}"#] {
            let fake = Fake::start().await?;
            let home = fake.dir.path();
            program(home, GT)?;
            std::fs::write(home.join("whole"), whole)?;
            std::fs::write(home.join("then"), then)?;
            let refused = listing(&fake)?.act("setLabels", &input).await;
            let refused = refused.expect_err(then);
            let wanted = "Forgejo returned an invalid response.";
            assert_eq!(refused["detail"], wanted, "{whole} {then}");
            let calls = std::fs::read_to_string(home.join("gt-calls"))?;
            assert!(!calls.contains("--method PUT"), "{whole} {then}: {calls}");
        }
    }
    // And written when the answers are whole.
    let fake = Fake::start().await?;
    let home = fake.dir.path();
    program(home, GT)?;
    std::fs::write(home.join("whole"), "9")?;
    listing(&fake)?.act("setLabels", &input).await.unwrap();
    let calls = std::fs::read_to_string(home.join("gt-calls"))?;
    assert!(calls.contains("--method PUT"), "{calls}");
    Ok(())
}

/// Another port is another server: an account on one is not asked, and writes
/// nothing, for a project on the other.
#[tokio::test]
async fn a_project_on_another_port_is_asked_nowhere() -> anyhow::Result<()> {
    const GT: &str = r##"#!/bin/sh
here=$(dirname "$0")
if [ "$1" = auth ]; then
  echo '[{"host":"https://forgejo.example.test:3000","user":"octo","active":true}]'
  exit 0
fi
echo "$*" >> "$here/gt-calls"
ok() { echo "HTTP/1.1 200" >&2; echo "Link: <x>; rel=last" >&2; cat; exit 0; }
case "$*" in
  *"--method PUT"* | *"--method DELETE"*) echo '{}' | ok ;;
  */user) echo '{"login":"octo"}' | ok ;;
  */repos/acme/app) echo '{"permissions":{"push":true,"admin":true}}' | ok ;;
  */pulls/4) echo '{"labels":[{"id":1,"name":"bug"}]}' | ok ;;
  */orgs/acme/labels*) echo '[]' | ok ;;
  */repos/acme/app/labels*) echo '[{"id":1,"name":"bug"}]' | ok ;;
  *) echo "HTTP/1.1 404" >&2; echo '{}'; exit 1 ;;
esac
"##;
    // As a client that names no host asks: the project's own says which.
    let input = json!({
        "projectId": "app", "repository": "acme/app", "number": 4,
        "labels": ["bug"], "applied": false,
    });
    for (port, asked) in [(4000, false), (3000, true)] {
        let fake = Fake::start().await?;
        let home = fake.dir.path();
        program(home, GT)?;
        let remote = format!("https://forgejo.example.test:{port}/acme/app.git");
        let listing = listing_of(&fake, &remote)?;
        let written = listing.act("setLabels", &input).await;
        assert_eq!(written.is_ok(), asked, "{port}: {written:?}");
        let read = listing.detail(&input).await;
        let listed = listing.list(&json!({ "state": "open" })).await;
        assert!(listed.is_ok(), "{port}");
        let calls = std::fs::read_to_string(home.join("gt-calls")).unwrap_or_default();
        assert_eq!(!calls.is_empty(), asked, "{port}: {calls}");
        let written = ["--method PUT", "--method DELETE"].map(|how| calls.contains(how));
        assert_eq!(written.contains(&true), asked, "{port}: {calls}");
        if !asked {
            assert!(read.is_err(), "{port}");
        }
    }
    Ok(())
}

/// Forgejo keeps no ticks, so they are kept here, against the blob the diff
/// says the head has.
#[tokio::test]
async fn a_ticked_file_is_dismissed_when_the_head_of_it_changes() -> anyhow::Result<()> {
    let patch = |blob: &str| {
        format!(
            "diff --git a/src/a.rs b/src/a.rs\nindex 111..{blob} 100644\n\
             --- a/src/a.rs\n+++ b/src/a.rs\n@@ -1 +1 @@\n-a\n+b\n"
        )
    };
    let case = json!({ "asked": [
        { "method": "GET", "path": "repos/acme/app/pulls/4.diff", "reply": { "text": patch("222") } },
        { "method": "GET", "path": "user", "reply": { "body": { "login": "octo" } } },
    ]});
    let fake = Fake::start().await?;
    replay(fake.dir.path(), &case)?;
    let state = tempfile::tempdir()?;
    let store = Store::open(Options::new(StateDir::new(state.path()))).await?;
    let listing = Arc::into_inner(listing(&fake)?).expect("just made");
    let listing = Arc::new(listing.with_store(store.clone()));
    let mut input = json!({
        "provider": "forgejo",
        "host": HOST,
        "projectId": "app",
        "repository": "acme/app",
        "number": 4,
    });
    input["files"] = json!([{ "path": "src/a.rs", "viewed": true }]);
    listing.set_files_viewed(&input).await.expect("kept");
    // The head has moved on.
    std::fs::write(fake.dir.path().join("reply-0"), patch("333"))?;
    // A head's blobs are held for a minute: a new listing reads them again.
    let later = Arc::into_inner(self::listing(&fake)?).expect("just made");
    let listing = later.with_store(store);
    let read = listing.files_viewed(&input).await.expect("read");
    assert_eq!(
        read["files"],
        json!([{ "path": "src/a.rs", "state": "dismissed" }])
    );
    Ok(())
}

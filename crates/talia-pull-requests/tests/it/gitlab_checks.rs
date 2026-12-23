//! A GitLab merge request's pipeline as its checks, over a scripted `glab`
//! that says what upstream's was told (`upstream/gitlab_checks.mjs`), and a
//! watch of one.

use std::collections::{BTreeSet, HashMap};
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::Want;
use talia_git::{GitDriver, GitSettings};
use talia_prims::{SystemClock, SystemRandom, Uuids};
use talia_pull_requests::{Fingerprint, Listing, ReadFailure, WatchHost};
use talia_shell::ProjectShells;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::fake::Fake;
use crate::list::Projects;
use crate::watch::Server;

/// Answers each command from a file of `$here`, keeping what it was asked. A
/// missing file is a 404, an empty one a `glab` that is signed out.
const GLAB: &str = r#"#!/bin/sh
here=$(dirname "$0")
answer() {
  [ -f "$here/$1" ] || { echo "404 Not Found" >&2; exit 1; }
  [ -s "$here/$1" ] || { echo "run: glab auth login" >&2; exit 1; }
  cat "$here/$1"
}
case "$*" in
  "api graphql"*)
    body=$(cat)
    case "$body" in
      *"stages(first"*) printf '%s\n' "$body" >> "$here/queries"; answer stages ;;
      *userNotesCount*) printf '%s\n' "$body" >> "$here/queries"; answer print ;;
      *headPipeline*) answer states ;;
      *diffStatsSummary*) answer stats ;;
      *userPermissions*) answer labels ;;
      *) echo '{"data":{}}' ;;
    esac ;;
  *"/bridges?"*) echo "$2" >> "$here/bridges-asked"; answer bridges ;;
  *"/merge_requests?"*) answer list ;;
  *"/notes?"* | *"/discussions?"* | *"/commits?"* | *"/award_emoji"*) echo '[]' ;;
  "api projects/"*"/merge_requests/"*) answer mr ;;
  *"?license=false") if [ -f "$here/settings" ]; then answer settings; else echo '{}'; fi ;;
  "api user") answer user ;;
  *) echo "404 Not Found: $*" >&2; exit 1 ;;
esac
"#;

/// The file [`GLAB`] answers a command of upstream's from.
fn file_of(asked: &Value) -> Option<&'static str> {
    let path = asked["args"]
        .as_array()?
        .iter()
        .filter_map(Value::as_str)
        .find(|arg| *arg == "graphql" || *arg == "user" || arg.starts_with("projects/"))?;
    if path == "graphql" {
        let body = asked["stdin"].as_str()?;
        return [
            ("stages(first", "stages"),
            ("userNotesCount", "print"),
            ("headPipeline", "states"),
            ("diffStatsSummary", "stats"),
            ("userPermissions", "labels"),
        ]
        .into_iter()
        .find_map(|(marker, file)| body.contains(marker).then_some(file));
    }
    match path {
        "user" => Some("user"),
        path if path.contains("/bridges?") => Some("bridges"),
        path if path.contains("/merge_requests?") => Some("list"),
        path if path.contains("/merge_requests/") => Some("mr"),
        path if path.ends_with("?license=false") => Some("settings"),
        _ => None,
    }
}

fn say(home: &Path, file: &str, reply: &Value) -> std::io::Result<()> {
    let path = home.join(file);
    if reply["fail"] == true {
        return match std::fs::remove_file(path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        };
    }
    let text = match reply["signedOut"] == true {
        true => String::new(),
        false => reply.to_string(),
    };
    std::fs::write(path, text)
}

/// A project on gitlab.com whose `glab` is [`GLAB`] in `home`.
fn listing(fake: &Fake, home: &Path) -> anyhow::Result<Arc<Listing>> {
    let glab = home.join("glab");
    std::fs::write(&glab, GLAB)?;
    std::fs::set_permissions(&glab, std::fs::Permissions::from_mode(0o755))?;
    let project = serde_json::from_value(json!({
        "id": "project:1",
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
    let settings = GitSettings::new(
        env.iter()
            .map(|(name, value)| (name.into(), value.into()))
            .collect(),
    );
    let uuids = Uuids::new(Arc::new(SystemRandom), Arc::new(SystemClock::new()));
    let listing = Listing::new(
        fake.github(),
        GitDriver::new(settings, Arc::new(uuids)),
        Want::ready(shells),
        Arc::new(SystemClock::new()),
    )
    .with_gitlab(env);
    Ok(Arc::new(listing))
}

fn lines(home: &Path, file: &str) -> Vec<String> {
    let text = std::fs::read_to_string(home.join(file)).unwrap_or_default();
    text.lines().map(str::to_owned).collect()
}

/// What of an answer the recorder kept.
fn kept(method: &str, found: &Value) -> Value {
    match method {
        "detail" | "checks" => json!({ "state": found["state"], "checks": found["checks"] }),
        "list" => found["entries"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|row| json!({ "number": row["number"], "checksState": row["checksState"] }))
            .collect(),
        _ => found.clone(),
    }
}

/// How a client tells one failure from another.
fn told(error: &Value) -> Value {
    json!({ "_tag": error["_tag"], "reason": error["reason"], "operation": error["operation"] })
}

#[tokio::test]
async fn a_pipeline_reads_as_upstream_reads_it() -> anyhow::Result<()> {
    let cases: Vec<Value> =
        serde_json::from_str(include_str!("../upstream/expected/gitlab_checks.json"))?;
    let fake = Fake::start().await?;
    for case in &cases {
        let (name, method) = (&case["name"], case["method"].as_str().unwrap());
        let dir = tempfile::tempdir()?;
        let home = dir.path();
        let asked = case["asked"].as_array().unwrap();
        for one in asked {
            if let Some(file) = file_of(one) {
                say(home, file, &one["reply"])?;
            }
        }
        // Who is signed out from the start is so for the merge request too.
        if asked.iter().all(|one| one["reply"]["signedOut"] == true) && !asked.is_empty() {
            say(home, "mr", &json!({ "signedOut": true }))?;
        }
        let listing = listing(&fake, home)?;
        let input = &case["input"];
        let mut input = input.clone();
        if input["projectId"].is_string() {
            input["projectId"] = json!("project:1");
        }
        let said = match method {
            "detail" => listing.detail(&input).await,
            "checks" => listing.checks(&input).await,
            "list" => listing.list(&input).await,
            _ => {
                let read = listing.watch_fingerprint(&input).await;
                read.map(|print| {
                    print.map_or(Value::Null, |print| {
                        json!({
                            "status": print.status,
                            "remarks": print.remarks,
                            "coversDetail": print.covers_detail,
                        })
                    })
                })
                .map_err(|error| error.wire())
            }
        };
        let upstream = &case["answer"];
        match said {
            Ok(found) => assert_eq!(kept(method, &found), upstream["ok"], "{name}"),
            // Only the watcher reads a failed fingerprint, which reads none.
            Err(_) if method == "watchFingerprint" => {
                assert!(upstream["error"].is_object(), "{name}")
            }
            Err(error) => assert_eq!(told(&error), told(&upstream["error"]), "{name}"),
        }
        // The pipeline's own questions, to the byte.
        let queries: Vec<&str> = asked
            .iter()
            .filter(|one| matches!(file_of(one), Some("stages" | "print")))
            .filter_map(|one| one["stdin"].as_str())
            .collect();
        let ours = std::fs::read_to_string(home.join("queries")).unwrap_or_default();
        // A query has lines of its own; a body ends where it closes.
        assert_eq!(
            ours,
            queries
                .iter()
                .map(|one| format!("{one}\n"))
                .collect::<String>(),
            "{name}"
        );
        let bridges: BTreeSet<String> = asked
            .iter()
            .filter(|one| file_of(one) == Some("bridges"))
            .flat_map(|one| one["args"].as_array().unwrap())
            .filter_map(Value::as_str)
            .filter(|arg| arg.contains("/bridges?"))
            .map(str::to_owned)
            .collect();
        let ours: BTreeSet<String> = lines(home, "bridges-asked").into_iter().collect();
        assert_eq!(ours, bridges, "{name}");
    }
    Ok(())
}

/// The server's host for a watch, over the listing alone.
pub(crate) struct Read(pub(crate) Arc<Listing>);

#[async_trait]
impl WatchHost for Read {
    async fn detail(&self, reference: &Value) -> Result<Value, ReadFailure> {
        self.0.invalidate();
        Ok(self.0.detail(reference).await.expect("a detail"))
    }

    async fn activity(&self, reference: &Value, _: Option<&Value>) -> Result<Value, ReadFailure> {
        Ok(self.0.activity(reference).await.expect("a conversation"))
    }

    async fn thread_comments(&self, _input: &Value) -> Result<Value, ReadFailure> {
        Ok(json!({ "comments": [], "nextCursor": null, "hasMore": false }))
    }

    async fn fingerprint(&self, reference: &Value) -> Result<Option<Fingerprint>, ReadFailure> {
        self.0.watch_fingerprint(reference).await
    }

    async fn checks(&self, reference: &Value) -> Result<Value, ReadFailure> {
        self.0.watch_checks(reference).await
    }

    async fn invalidate(&self, _reference: &Value) {
        self.0.invalidate();
    }

    async fn moved(&self, _reference: &Value) {}

    async fn changes(&self, _: &Value, _: mpsc::Sender<()>, _: CancellationToken) {}
}

/// GitLab with one merge request whose head is `sha` and whose one job is
/// `job` in `status`.
fn pipeline(home: &Path, sha: &str, job: &str, status: &str) -> std::io::Result<()> {
    let mr = json!({
        "iid": 4, "title": "Change", "state": "opened", "sha": sha,
        "web_url": "https://gitlab.com/acme/group/app/-/merge_requests/4",
        "source_branch": "feature", "target_branch": "main",
        "merge_status": "can_be_merged", "detailed_merge_status": "mergeable",
        "created_at": "2026-01-01T00:00:00.000Z", "updated_at": "2026-01-02T00:00:00.000Z",
        "author": { "id": 1, "username": "octo" },
        "head_pipeline": { "id": 9, "project_id": 7, "status": status },
    });
    say(home, "mr", &mr)?;
    say(home, "user", &json!({ "id": 1, "username": "octo" }))?;
    let stages = json!({ "data": { "project": { "mergeRequest": { "headPipeline": {
        "path": "/p/9",
        "project": { "id": "gid://gitlab/Project/7" },
        "stages": { "nodes": [{ "name": "test", "status": status, "jobs": { "nodes": [
            { "id": "gid://gitlab/Ci::Build/1", "name": job, "status": status },
        ] } }] },
    } } } } });
    say(home, "stages", &stages)?;
    let print = json!({ "data": { "project": { "mergeRequest": {
        "state": "opened", "mergeStatusEnum": "CAN_BE_MERGED", "conflicts": false,
        "diffHeadSha": sha, "userPermissions": { "updateMergeRequest": true },
        "headPipeline": { "id": "9", "status": status },
        "userNotesCount": 0, "notes": { "nodes": [] },
    } } } });
    say(home, "print", &print)
}

#[tokio::test]
async fn a_watch_of_a_merge_request_tells_of_its_pipeline() -> anyhow::Result<()> {
    let fake = Fake::start().await?;
    let dir = tempfile::tempdir()?;
    let home = dir.path();
    let (first, second) = ("a".repeat(40), "b".repeat(40));
    pipeline(home, &first, "unit", "RUNNING")?;
    let listing = listing(&fake, home)?;
    let server = Server::on("gitlab.com", "acme/group/app", &[4]);
    server.watch(4).await;
    let watcher = server.over(Arc::new(Read(Arc::clone(&listing))));
    watcher.sweep().await;
    watcher.checks().await;
    assert_eq!(server.told(), Vec::<String>::new());

    // A job fails: the wake comes between sweeps, and names it.
    pipeline(home, &first, "unit", "FAILED")?;
    watcher.checks().await;
    let told = server.told();
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(told[0].contains("test / unit"), "{told:?}");

    // A new head has checks of its own, and none of the old head's.
    pipeline(home, &second, "lint", "FAILED")?;
    watcher.sweep().await;
    let told = server.told();
    assert_eq!(told.len(), 2, "{told:?}");
    assert!(told[1].contains("test / lint"), "{told:?}");
    assert!(!told[1].contains("test / unit"), "{told:?}");
    Ok(())
}

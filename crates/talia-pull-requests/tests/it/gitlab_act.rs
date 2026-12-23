//! What a person does on a GitLab, over a scripted `glab` that answers only
//! what upstream's was asked (`upstream/gitlab_act.mjs`), and notes what it
//! was run with.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::sync::Arc;

use anyhow::Result;
use serde_json::{Value, json};
use talia_app::Want;
use talia_git::{GitDriver, GitSettings};
use talia_prims::{SystemClock, SystemRandom, Uuids};
use talia_pull_requests::Listing;
use talia_shell::ProjectShells;
use talia_store::{Error, Options, StateDir, Store};

use crate::fake::Fake;
use crate::list::Projects;

/// Answers a command and its standard input with what was recorded for them.
const GLAB: &str = r#"#!/bin/sh
here=$(dirname "$0")
in="$here/in-$$"
case " $* " in *" --input "*) cat > "$in" ;; *) : > "$in" ;; esac
printf '%s\t%s\n' "$*" "$(cat "$in")" >> "$here/log"
echo "${GITLAB_TOKEN:-none}" >> "$here/tokens"
printf '%s' "$*" > "$in.args"
for args in "$here"/ask-*.args; do
  ask=${args%.args}
  cmp -s "$args" "$in.args" && cmp -s "$ask.stdin" "$in" || continue
  if [ -f "$ask.missing" ]; then echo '404 Not Found (HTTP 404)' >&2; exit 1; fi
  if [ -f "$ask.refused" ]; then echo 'the host refused' >&2; exit 1; fi
  cat "$ask.reply"; exit 0
done
echo "not asked upstream: $*" >&2
exit 1
"#;

/// Upstream's arguments as talia gives them: `glab mr` is told the project by
/// its page, not by its bare path, which it could take for a host and a path.
fn as_talia(args: &Value) -> String {
    let mut args: Vec<String> = args
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a.as_str().unwrap().to_owned())
        .collect();
    if let Some(at) = args.iter().position(|a| a == "--repo") {
        args[at + 1] = format!("https://gitlab.com/{}", args[at + 1]);
    }
    args.join(" ")
}

/// Writes `asked` for the script to answer, the first of two alike winning.
fn stand_in(home: &Path, asked: &[Value]) -> Result<()> {
    for (at, one) in asked.iter().enumerate().rev() {
        let ask = |kind: &str| home.join(format!("ask-{at:03}.{kind}"));
        std::fs::write(ask("args"), as_talia(&one["args"]))?;
        std::fs::write(ask("stdin"), one["stdin"].as_str().unwrap_or_default())?;
        match &one["reply"]["fail"] {
            Value::String(_) => std::fs::write(ask("missing"), "")?,
            Value::Bool(true) => std::fs::write(ask("refused"), "")?,
            _ => std::fs::write(ask("reply"), one["reply"].to_string())?,
        }
    }
    let glab = home.join("glab");
    std::fs::write(&glab, GLAB)?;
    std::fs::set_permissions(&glab, std::fs::Permissions::from_mode(0o755))?;
    Ok(())
}

/// The commands that change something, as (arguments, standard input).
fn writes(home: &Path) -> Vec<(String, String)> {
    let log = std::fs::read_to_string(home.join("log")).unwrap_or_default();
    log.lines()
        .filter_map(|line| line.split_once('\t'))
        .filter(|(args, stdin)| {
            if args.starts_with("api graphql ") {
                stdin.starts_with(r#"{"query":"mutation"#)
            } else {
                !args.starts_with("api ") || args.contains(" --method ")
            }
        })
        .map(|(args, stdin)| (args.to_owned(), stdin.to_owned()))
        .collect()
}

fn expected_writes(case: &Value) -> Vec<(String, String)> {
    let writes = case["writes"].as_array().unwrap();
    writes
        .iter()
        .map(|one| {
            let stdin = one["stdin"].as_str().unwrap_or_default();
            (as_talia(&one["args"]), stdin.to_owned())
        })
        .collect()
}

/// A listing of one project of a GitLab, whose `glab` is in `home`.
fn listing(fake: &Fake, home: &Path, store: Option<Store>) -> Result<Arc<Listing>> {
    listing_on(fake, home, "gitlab.com", None, store)
}

fn listing_on(
    fake: &Fake,
    home: &Path,
    host: &str,
    token: Option<&str>,
    store: Option<Store>,
) -> Result<Arc<Listing>> {
    let project = serde_json::from_value(json!({
        "id": "app",
        "title": "app",
        "workspaceRoot": home,
        "repositoryIdentity": {
            "canonicalKey": format!("{host}/acme/group/app"),
            "locator": {
                "source": "git-remote",
                "remoteName": "origin",
                "remoteUrl": format!("git@{host}:acme/group/app.git"),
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
    let mut env = HashMap::from([
        (
            "PATH".to_owned(),
            format!("{}:/usr/bin:/bin", home.display()),
        ),
        ("HOME".to_owned(), home.to_string_lossy().into_owned()),
    ]);
    if let Some(token) = token {
        env.insert("GITLAB_TOKEN".to_owned(), token.to_owned());
    }
    let settings = GitSettings::new(env.iter().map(|(n, v)| (n.into(), v.into())).collect());
    let uuids = Uuids::new(Arc::new(SystemRandom), Arc::new(SystemClock::new()));
    let git = GitDriver::new(settings, Arc::new(uuids));
    let listing = Listing::new(
        fake.github(),
        git,
        Want::ready(shells),
        Arc::new(SystemClock::new()),
    )
    .with_gitlab(env);
    Ok(Arc::new(match store {
        Some(store) => listing.with_ticks(store),
        None => listing,
    }))
}

/// Runs one recorded call, as `{ok}` or `{error}` without what causes it.
async fn said(listing: &Arc<Listing>, method: &str, input: &Value, checks: &[Value]) -> Value {
    let done = match method {
        "listStats" => listing.list_stats(input).await,
        "list" => listing.list(input).await,
        "checkLogs" => listing.check_logs(input, checks).await,
        "rerunChecks" => listing.rerun_checks(input, checks).await,
        "labelCandidates" | "reviewerCandidates" => listing.choices(method, input).await,
        "filesViewed" => listing.files_viewed(input).await,
        "setFilesViewed" => listing.set_files_viewed(input).await.map(|()| Value::Null),
        _ => listing.act(method, input).await.map(|_| Value::Null),
    };
    match done {
        Ok(found) => json!({ "ok": found }),
        Err(error) => json!({ "error": error }),
    }
}

/// An answer without the cause of a refusal, which no page shows.
fn plain(mut answer: Value) -> Value {
    if let Some(error) = answer["error"].as_object_mut() {
        error.remove("cause");
    }
    let entries = answer.pointer_mut("/ok/entries");
    for entry in entries.and_then(Value::as_array_mut).into_iter().flatten() {
        entry["observedAt"] = json!(0);
    }
    answer
}

#[tokio::test]
async fn what_is_done_on_a_gitlab_asks_and_answers_as_upstream_does() -> Result<()> {
    let cases: Vec<Value> =
        serde_json::from_str(include_str!("../upstream/expected/gitlab_act.json"))?;
    let mut wrong = String::new();
    for case in &cases {
        let fake = Fake::start().await?;
        let home = fake.dir.path().to_owned();
        stand_in(&home, case["asked"].as_array().unwrap())?;
        let listing = listing(&fake, &home, None)?;
        let method = case["method"].as_str().unwrap();
        // As the page has them: the job each is, talia reads itself.
        let checks = case["checks"].as_array().map_or(&[][..], Vec::as_slice);
        let answer = said(&listing, method, &case["input"], checks).await;
        let (answer, expected) = (plain(answer), plain(case["answer"].clone()));
        let name = &case["name"];
        if answer != expected {
            let log = std::fs::read_to_string(home.join("log")).unwrap_or_default();
            writeln!(wrong, "{name}: {answer}\n  expected {expected}\n{log}")?;
        }
        if writes(&home) != expected_writes(case) {
            let (ours, theirs) = (writes(&home), expected_writes(case));
            writeln!(wrong, "{name} wrote {ours:#?}\n  expected {theirs:#?}")?;
        }
    }
    assert!(wrong.is_empty(), "{wrong}");
    Ok(())
}

#[tokio::test]
async fn a_long_list_of_a_gitlab_project_carries_on_as_upstream_does() -> Result<()> {
    let pages: Vec<Value> =
        serde_json::from_str(include_str!("../upstream/expected/gitlab_pages.json"))?;
    let fake = Fake::start().await?;
    let home = fake.dir.path().to_owned();
    let asked: Vec<Value> = pages
        .iter()
        .flat_map(|page| page["asked"].as_array().unwrap().clone())
        .collect();
    stand_in(&home, &asked)?;
    let listing = listing(&fake, &home, None)?;
    for page in &pages {
        let answer = said(&listing, "list", &page["input"], &[]).await;
        let expected = page["answer"].clone();
        for field in ["entries", "nextCursors", "truncated", "errors"] {
            let (ours, theirs) = (plain(answer.clone()), plain(expected.clone()));
            assert_eq!(ours["ok"][field], theirs["ok"][field], "{field}: {answer}");
        }
    }
    Ok(())
}

#[tokio::test]
async fn ticked_files_of_a_merge_request_are_kept_as_upstream_keeps_them() -> Result<()> {
    let steps: Vec<Value> =
        serde_json::from_str(include_str!("../upstream/expected/gitlab_viewed.json"))?;
    let fake = Fake::start().await?;
    let home = fake.dir.path().to_owned();
    let mut asked: Vec<Value> = steps
        .iter()
        .flat_map(|step| step["asked"].as_array().unwrap().clone())
        .collect();
    // Upstream holds what the head has of a file for a minute; here it is
    // asked again, of the ticks that are left.
    let mut left = asked
        .iter()
        .rev()
        .find(|one| {
            one["stdin"]
                .as_str()
                .is_some_and(|body| body.contains("blobs("))
        })
        .expect("the head was read")
        .clone();
    let mut body: Value = serde_json::from_str(left["stdin"].as_str().unwrap())?;
    body["variables"]["paths"] = json!(["b.ts", "gone.ts"]);
    left["stdin"] = json!(talia_json::stringify(&body));
    left["reply"] = json!({ "data": { "project": { "repository": { "blobs": {
        "nodes": [{ "path": "b.ts", "oid": "oid-of-b.ts" }],
    } } } } });
    asked.push(left);
    stand_in(&home, &asked)?;
    let state = tempfile::tempdir()?;
    let store = Store::open(Options::new(StateDir::new(state.path()))).await?;
    let listing = listing(&fake, &home, Some(store.clone()))?;
    for step in &steps {
        let method = step["method"].as_str().unwrap();
        let answer = said(&listing, method, &step["input"], &[]).await;
        assert_eq!(plain(answer), plain(step["answer"].clone()), "{step}");
        let rows = store.read(|conn| -> Result<Vec<Value>, Error> {
            let mut rows = conn.prepare(
                "SELECT provider, host, repository, number, viewer, path, revision
                 FROM pull_request_files_viewed ORDER BY path",
            )?;
            let found = rows.query_map([], |row| {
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
            Ok(found.collect::<Result<_, _>>()?)
        });
        assert_eq!(json!(rows.await?), step["rows"], "{step}");
    }
    Ok(())
}

/// The environment's token is gitlab.com's: no write to another GitLab, and no
/// read before one, carries it there.
#[tokio::test]
async fn the_token_of_gitlab_com_is_not_sent_with_a_write_to_another_host() -> Result<()> {
    let cases: Vec<Value> =
        serde_json::from_str(include_str!("../upstream/expected/gitlab_act.json"))?;
    let fake = Fake::start().await?;
    let home = fake.dir.path().to_owned();
    let asked: Vec<Value> = cases
        .iter()
        .flat_map(|case| case["asked"].as_array().unwrap().clone())
        .collect();
    stand_in(&home, &asked)?;
    let listing = listing_on(
        &fake,
        &home,
        "gitlab.example.com",
        Some("not-a-real-token"),
        None,
    )?;
    let input = json!({
        "provider": "gitlab",
        "host": "gitlab.example.com",
        "projectId": "app",
        "repository": "acme/group/app",
        "number": 4,
        "body": "Looks good.\nShip it.",
    });
    listing.act("comment", &input).await.expect("posted");
    let checks = [json!({ "name": "one", "status": "failure", "url": null })];
    listing.check_logs(&input, &checks).await.expect("answered");
    let sent = std::fs::read_to_string(home.join("tokens"))?;
    assert!(!sent.is_empty());
    assert!(sent.lines().all(|token| token == "none"), "{sent}");
    Ok(())
}

/// GraphQL may refuse the whole document rather than one mutation of it, and
/// still answers 200.
#[tokio::test]
async fn a_mutation_gitlab_refuses_as_a_whole_is_not_said_to_have_worked() -> Result<()> {
    let cases: Vec<Value> =
        serde_json::from_str(include_str!("../upstream/expected/gitlab_act.json"))?;
    let case = cases
        .iter()
        .find(|case| case["name"] == "changes asked for")
        .expect("recorded");
    let mut asked = case["asked"].as_array().unwrap().clone();
    for one in &mut asked {
        let body = one["stdin"].as_str().unwrap_or_default();
        if body.starts_with(r#"{"query":"mutation"#) {
            one["reply"] = json!({ "data": null, "errors": [{ "message": "Not allowed." }] });
        }
    }
    let fake = Fake::start().await?;
    let home = fake.dir.path().to_owned();
    stand_in(&home, &asked)?;
    let listing = listing(&fake, &home, None)?;
    let answer = said(&listing, "submitReview", &case["input"], &[]).await;
    assert_eq!(answer["error"]["detail"], "GitLab refused it: Not allowed.");
    // Nothing after the refused one was sent.
    assert_eq!(writes(&home).len(), 1);
    Ok(())
}

/// The head is slow to say what it holds of a file: the read waits there.
const SLOW_GLAB: &str = r#"#!/bin/sh
here=$(dirname "$0")
case "$*" in
  "api user") echo '{"username":"octo"}' ;;
  "api graphql"*)
    cat > /dev/null
    if [ ! -e "$here/once" ]; then touch "$here/once"; echo > "$here/asked"; read go < "$here/go"; fi
    echo '{"data":{"project":{"repository":{"blobs":{"nodes":[{"path":"a.ts","oid":"x"}]}}}}}' ;;
  *) echo '{"diff_refs":{"base_sha":"a","head_sha":"b","start_sha":"a"}}' ;;
esac
"#;

#[tokio::test]
async fn a_read_of_the_ticks_begun_before_a_write_is_not_held() -> Result<()> {
    let fake = Fake::start().await?;
    let home = fake.dir.path().to_owned();
    let glab = home.join("glab");
    std::fs::write(&glab, SLOW_GLAB)?;
    std::fs::set_permissions(&glab, std::fs::Permissions::from_mode(0o755))?;
    let made = std::process::Command::new("mkfifo")
        .args([home.join("asked"), home.join("go")])
        .status()?;
    assert!(made.success());
    let state = tempfile::tempdir()?;
    let store = Store::open(Options::new(StateDir::new(state.path()))).await?;
    let listing = listing(&fake, &home, Some(store))?;
    let mut input = json!({
        "provider": "gitlab",
        "host": "gitlab.com",
        "projectId": "app",
        "repository": "acme/group/app",
        "number": 4,
    });
    let read = input.clone();
    input["files"] = json!([{ "path": "a.ts", "viewed": true, "revision": "x" }]);
    listing.set_files_viewed(&input).await.expect("kept");

    let reading = tokio::spawn({
        let (listing, read) = (listing.clone(), read.clone());
        async move { listing.files_viewed(&read).await }
    });
    // It has the ticks and is asking about the head.
    let asked = home.join("asked");
    tokio::task::spawn_blocking(move || std::fs::read_to_string(asked)).await??;
    input["files"] = json!([{ "path": "a.ts", "viewed": false }]);
    listing.set_files_viewed(&input).await.expect("unticked");
    let go = home.join("go");
    tokio::task::spawn_blocking(move || std::fs::write(go, "\n")).await??;

    let before = reading.await?.expect("read");
    assert_eq!(
        before["files"],
        json!([{ "path": "a.ts", "state": "viewed" }])
    );
    let after = listing.files_viewed(&read).await.expect("read");
    assert_eq!(after["files"], json!([]));
    Ok(())
}

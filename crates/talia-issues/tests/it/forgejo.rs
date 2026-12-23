//! The issues of projects on Forgejo, as `tests/upstream/forgejo.mjs` recorded
//! them from upstream: each step must answer the same bytes, having asked the
//! server what upstream asked. `gt` is scripted; there is no `fj`.

use std::collections::{BTreeSet, HashMap};
use std::fmt::Write as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::sync::Arc;

use anyhow::Result;
use serde_json::{Value, json};
use talia_issues::{IssueService, forgejo_issues};
use talia_prims::{ManualClock, SystemClock};

use crate::gitlab::{answer, written};
use crate::projects::Projects;

const HOST: &str = "forgejo.example.test";

/// A `gt` that answers what upstream was answered in this step, and notes each
/// request.
fn program(home: &Path, step: &Value) -> Result<()> {
    let mut replies = String::new();
    let mut known = BTreeSet::new();
    for (at, one) in step["asked"].as_array().into_iter().flatten().enumerate() {
        let (method, path) = (
            one["method"].as_str().unwrap(),
            one["path"].as_str().unwrap(),
        );
        if !known.insert((method, path)) {
            continue;
        }
        let reply = &one["reply"];
        let status = reply["status"].as_u64().unwrap_or(200);
        std::fs::write(home.join(format!("reply-{at}")), reply["body"].to_string())?;
        let mut headers = format!("echo \"HTTP/1.1 {status}\" >&2;");
        if let Some(more) = reply["more"].as_bool() {
            let rel = if more { "next" } else { "last" };
            write!(headers, " echo \"link: <x>; rel={rel}\" >&2;")?;
        }
        if let Some(total) = reply["total"].as_u64() {
            write!(headers, " echo \"x-total-count: {total}\" >&2;")?;
        }
        let exit = i32::from(status >= 300);
        writeln!(
            replies,
            "  \"{method} {path}\") {headers} cat \"$here/reply-{at}\"; exit {exit} ;;"
        )?;
    }
    // A request upstream did not get to, one of those side by side with a
    // failing one, is refused as the failing ones are. Where the step fails
    // over what a reply says instead, it is answered with nothing: a refusal
    // could arrive first and be the error.
    let mut failures = step["asked"].as_array().into_iter().flatten();
    let failure = failures.find(|one| one["reply"]["fail"].is_string());
    let (status, body, exit) = match failure {
        Some(one) => (
            one["reply"]["status"].as_u64().unwrap_or(500),
            one["reply"]["body"].to_string(),
            1,
        ),
        None if step["answer"]["error"].is_object() => (200, "[]".to_owned(), 0),
        None => (404, String::new(), 1),
    };
    std::fs::write(home.join("refused"), body)?;
    let script = format!(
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
printf '%s %s %s\n' "$method" "$path" "$body" >> "$here/asked"
case "$method $path" in
{replies}  *) echo "HTTP/1.1 {status}" >&2; cat "$here/refused"; exit {exit} ;;
esac
"#
    );
    let gt = home.join("gt");
    std::fs::write(&gt, script)?;
    std::fs::set_permissions(&gt, std::fs::Permissions::from_mode(0o755))?;
    Ok(())
}

/// Each request of a step once, as `method path body`.
fn meant(step: &Value) -> BTreeSet<String> {
    let asked = step["asked"].as_array().into_iter().flatten();
    asked
        .map(|one| {
            let body = one.get("body").map(Value::to_string).unwrap_or_default();
            let method = one["method"].as_str().unwrap();
            format!("{method} {} {body}", one["path"].as_str().unwrap())
        })
        .collect()
}

fn projects(recorded: &Value, home: &Path) -> Result<Projects> {
    let mut listed = Vec::new();
    for project in recorded["projects"].as_array().unwrap() {
        let id = project["id"].as_str().unwrap();
        let folder = home.join(id);
        std::fs::create_dir(&folder)?;
        let shell = json!({
            "id": id,
            "title": format!("Project {id}"),
            "workspaceRoot": folder,
            "repositoryIdentity": project["repositoryIdentity"],
            "defaultModelSelection": null,
            "scripts": [],
            "createdAt": "2026-01-01T00:00:00.000Z",
            "updatedAt": "2026-01-01T00:00:00.000Z",
        });
        listed.push(serde_json::from_value(shell)?);
    }
    Ok(Projects {
        listed,
        looked_up: Vec::new(),
    })
}

#[tokio::test]
async fn each_step_on_forgejo_answers_and_asks_as_upstream() -> Result<()> {
    let recorded: Value = serde_json::from_str(include_str!("../upstream/expected/forgejo.json"))?;
    let mut wrong = Vec::new();
    for (index, step) in recorded["steps"].as_array().unwrap().iter().enumerate() {
        let method = step["method"].as_str().unwrap();
        let asked = step["asked"].as_array().unwrap();
        let missing = asked.iter().any(|one| one["reply"]["fail"] == "missing");
        let home = tempfile::tempdir()?;
        if !missing {
            program(home.path(), step)?;
        }
        let env = HashMap::from([
            (
                "PATH".to_owned(),
                format!("{}:/usr/bin:/bin", home.path().display()),
            ),
            (
                "HOME".to_owned(),
                home.path().to_string_lossy().into_owned(),
            ),
        ]);
        let service = IssueService::new(
            Arc::new(projects(&recorded, home.path())?),
            vec![forgejo_issues(env, Arc::new(SystemClock::new()))],
            Arc::new(ManualClock::at(1_800_000_000_000)),
        );
        let said = answer(&service, method, step["input"].clone()).await;
        let (said, meant_answer) = (written(said), written(step["answer"].clone()));
        if said != meant_answer {
            wrong.push(format!(
                "step {index} {method}\n  talia    {said}\n  upstream {meant_answer}"
            ));
        }
        let made = std::fs::read_to_string(home.path().join("asked")).unwrap_or_default();
        let made: BTreeSet<String> = made.lines().map(str::to_owned).collect();
        let meant = match missing {
            true => BTreeSet::new(),
            false => meant(step),
        };
        // Of the reads side by side, how many start before one has failed is a
        // matter of timing. What is written is not.
        let failed = step["answer"]["error"].is_object()
            || asked.iter().any(|one| one["reply"]["fail"].is_string());
        let writes = |all: &BTreeSet<String>| -> Vec<String> {
            let writes = all.iter().filter(|one| !one.starts_with("GET "));
            writes.cloned().collect()
        };
        let same = match failed {
            true => writes(&made) == writes(&meant) && made.is_empty() == meant.is_empty(),
            false => made == meant,
        };
        if !same {
            wrong.push(format!(
                "step {index} {method} asked\n  talia    {:#?}\n  upstream {:#?}",
                made.difference(&meant).collect::<Vec<_>>(),
                meant.difference(&made).collect::<Vec<_>>()
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    Ok(())
}

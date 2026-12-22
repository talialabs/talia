//! The pages of a project on Forgejo, over a scripted `gt`.

use std::collections::{BTreeSet, HashMap};
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::sync::Arc;

use serde_json::{Value, json};
use talia_app::Want;
use talia_git::{GitDriver, GitSettings};
use talia_prims::{SystemClock, SystemRandom, Uuids};
use talia_pull_requests::Listing;
use talia_shell::ProjectShells;

use crate::fake::Fake;
use crate::list::Projects;

const HOST: &str = "forgejo.example.test";

fn program(home: &Path, script: &str) -> anyhow::Result<()> {
    let gt = home.join("gt");
    std::fs::write(&gt, script)?;
    std::fs::set_permissions(&gt, std::fs::Permissions::from_mode(0o755))?;
    Ok(())
}

/// A `gt` that answers what upstream's was answered in one case when the
/// expectations were recorded (`upstream/forgejo.mjs`), and notes each call.
fn replay(home: &Path, case: &Value) -> anyhow::Result<()> {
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
        replies.push_str(&format!(
            "  \"{method} {path}\") echo \"HTTP/1.1 {status}\" >&2; \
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

fn listing(fake: &Fake) -> anyhow::Result<Listing> {
    let home = fake.dir.path();
    let project = serde_json::from_value(json!({
        "id": "app",
        "title": "app",
        "workspaceRoot": home,
        "repositoryIdentity": {
            "canonicalKey": format!("{HOST}/acme/app"),
            "locator": {
                "source": "git-remote",
                "remoteName": "origin",
                "remoteUrl": format!("https://{HOST}/acme/app.git"),
            },
            "provider": "forgejo",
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
    let settings = GitSettings::new(
        env.iter()
            .map(|(name, value)| (name.into(), value.into()))
            .collect(),
    );
    let uuids = Uuids::new(Arc::new(SystemRandom), Arc::new(SystemClock::new()));
    let git = GitDriver::new(settings, Arc::new(uuids));
    let listing = Listing::new(
        fake.github(),
        git,
        Want::ready(shells),
        Arc::new(SystemClock::new()),
    );
    Ok(listing.with_forgejo(env))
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
            ok["providers"][0]["actions"] = json!([]);
            for entry in ok["entries"].as_array_mut().into_iter().flatten() {
                entry["observedAt"] = json!(0);
            }
        }
        "detail" => {
            for key in ["capabilities", "viewerPermissions", "workspaceRoot"] {
                ok[key] = Value::Null;
            }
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
            "labelCandidates" => listing.choices(method, input).await,
            _ => listing.act(method, input).await.map(|_| Value::Null),
        };
        let said = match said {
            Ok(found) => json!({ "ok": found }),
            Err(error) => json!({ "error": error }),
        };
        if method == "detail" && said.get("ok").is_some() {
            // Labels are all talia writes there.
            let (ours, theirs) = (&said["ok"], &case["answer"]["ok"]);
            assert_eq!(ours["capabilities"]["actions"], json!([]), "{name}");
            let labels = &ours["viewerPermissions"]["labels"];
            assert_eq!(labels, &theirs["viewerPermissions"]["labels"], "{name}");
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

/// An HTTP failure, a `gt` of some other make, and no `gt` at all.
#[tokio::test]
async fn a_server_that_cannot_be_asked_is_said_so() -> anyhow::Result<()> {
    let signed_out = "#!/bin/sh\nif [ \"$1\" = auth ]; then echo '[]'; exit 0; fi\nexit 1\n";
    let other = "#!/bin/sh\nexit 2\n";
    let detail = json!({
        "host": HOST, "projectId": "app", "repository": "acme/app", "number": 4,
    });
    for (script, wanted) in [
        (Some(signed_out), "cli-unauthenticated"),
        (Some(other), "The `gt` on this server's PATH is not"),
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

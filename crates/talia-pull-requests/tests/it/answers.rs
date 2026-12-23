//! Whose answers are held, for how long and across what, against upstream's
//! service step by step (`record.sh answers`): what each step asks GitHub,
//! under which login, and what it answers.

use std::os::unix::fs::PermissionsExt;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::Want;
use talia_contracts_rpc::PullRequestRef;
use talia_kernel::{Cause, ProjectFolders};
use talia_model::ProjectId;
use talia_pull_requests::github::{GhProcess, GitHub, GitHubConfig, HostSettings};
use talia_pull_requests::{Kept, Listing, Summaries};
use talia_shell::ProjectShells;

use crate::branch::{git, git_driver};
use crate::fake::{Answer, Fake, Seen};
use crate::list::{Projects, project};

/// `gh` with two logins, `octo` the active one.
const GH: &str = r#"#!/bin/sh
case "$1 $2" in
  "auth token")
    case "$*" in
      *"--user "*) for last; do :; done; echo "token-$last" ;;
      *) echo token-octo ;;
    esac ;;
  "config get") echo octo ;;
  *) exit 1 ;;
esac
"#;

/// The login Settings choose.
#[derive(Clone, Default)]
struct Chosen(Arc<Mutex<Option<String>>>);

impl HostSettings for Chosen {
    fn github(&self) -> (Value, Value) {
        let chosen = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let settings = match chosen.as_deref() {
            Some(login) => json!({ "hosts": { "github.com": { "account": login } } }),
            None => Value::Null,
        };
        (settings, Value::Null)
    }
}

struct Folder(String);

#[async_trait]
impl ProjectFolders for Folder {
    async fn workspace_root(&self, _: &ProjectId) -> Result<Option<String>, Cause> {
        Ok(Some(self.0.clone()))
    }
}

/// One run of the server.
struct Run {
    listing: Arc<Listing>,
    summaries: Summaries,
}

fn run(fake: &Fake, chosen: &Chosen, checkout: &std::path::Path) -> anyhow::Result<Run> {
    let github = GitHub::new(GitHubConfig {
        gh: GhProcess {
            program: fake.dir.path().join("gh").into(),
            env: fake.env(),
            cwd: fake.dir.path().to_owned(),
        },
        clock: Arc::new(fake.clock.clone()),
        settings: Arc::new(chosen.clone()),
        endpoints: Arc::new(fake.endpoints()),
    });
    let clock = Arc::new(fake.clock.clone());
    let directory = fake.dir.path().join("caches/pull-requests");
    let kept = Arc::new(Kept::new(directory, clock.clone()));
    let shells: Arc<dyn ProjectShells> = Arc::new(Projects(vec![project("app", "Acme/App")?]));
    let git = git_driver(fake.dir.path());
    let listing = Listing::new(
        github.clone(),
        git.clone(),
        Want::ready(shells),
        clock.clone(),
    );
    let folder = Folder(checkout.display().to_string());
    let summaries = Summaries::new(git, github, Want::ready(Arc::new(folder)), clock);
    Ok(Run {
        listing: Arc::new(listing.with_kept(kept.clone())),
        summaries: summaries.with_kept(kept),
    })
}

/// A request as `login path-or-operation`.
fn named(login: &str, path: &str, body: &Value) -> String {
    match body["query"].as_str() {
        Some(query) => {
            let name = query.split(['(', '{']).next().unwrap_or_default();
            let name = name.split_whitespace().last().unwrap_or_default();
            format!("{login} {name}")
        }
        None => format!("{login} {path}"),
    }
}

fn login_of(seen: &Seen) -> String {
    let sent = seen.header("authorization").unwrap_or_default();
    sent.replace("Bearer token-", "")
}

/// GitHub's names are alike in any case, and talia asks a summary by the
/// remote's, which it lowercases.
fn same(recorded: &Value, sent: &Value) -> bool {
    recorded["query"] == sent["query"]
        && recorded["variables"].to_string().to_lowercase()
            == sent["variables"].to_string().to_lowercase()
}

/// Answers a step's requests with what upstream was answered for them.
fn replay(exchanges: Value) -> impl FnMut(&Seen) -> Option<Answer> {
    move |seen| {
        let login = login_of(seen);
        let found = exchanges.as_array()?.iter().find(|exchange| {
            let request = &exchange["request"];
            exchange["login"] == login.as_str()
                && request["path"] == seen.path.as_str()
                && same(&request["body"], &seen.body)
        })?;
        let body = &found["reply"]["body"];
        Some(Answer {
            status: found["reply"]["status"].as_u64().unwrap_or(200) as u16,
            headers: Vec::new(),
            body: body
                .as_str()
                .map_or_else(|| body.to_string(), str::to_owned),
        })
    }
}

/// The parts of an answer the recorder noted.
fn said(method: &str, answer: &Value) -> Value {
    match method {
        "detail" => json!({ "title": answer["title"], "viewer": answer["viewer"] }),
        "summary" => json!({ "title": answer["title"] }),
        "stack" => json!({ "title": answer["layers"][0]["title"] }),
        _ => json!({ "patch": answer["patch"] }),
    }
}

/// What is kept is its owner's alone, and names no token.
fn owners_alone(directory: &std::path::Path) -> anyhow::Result<()> {
    let mode = |path: &std::path::Path| {
        let found = path.metadata()?.permissions().mode();
        Ok::<_, std::io::Error>(found & 0o777)
    };
    assert_eq!(mode(directory)?, 0o700);
    let mut files = 0;
    for entry in std::fs::read_dir(directory)? {
        let path = entry?.path();
        assert_eq!(mode(&path)?, 0o600);
        assert!(!std::fs::read_to_string(&path)?.contains("token-"));
        files += 1;
    }
    assert_eq!(files, 2, "a summary and a stack");
    Ok(())
}

#[tokio::test]
async fn answers_are_held_for_their_login_as_upstream_holds_them() -> anyhow::Result<()> {
    let recorded: Vec<Value> =
        serde_json::from_str(include_str!("../upstream/expected/answers.json"))?;
    let fake = Fake::start().await?;
    let gh = fake.dir.path().join("gh");
    std::fs::write(&gh, GH)?;
    std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755))?;
    let checkout = tempfile::tempdir()?;
    git(checkout.path(), &["init", "-q"]);
    let origin = "https://github.com/Acme/App.git";
    git(checkout.path(), &["remote", "add", "origin", origin]);
    let chosen = Chosen::default();
    let mut server = run(&fake, &chosen, checkout.path())?;

    for step in &recorded {
        let name = step["step"].as_str().unwrap_or_default();
        match name {
            "later" => {
                let seconds = step["seconds"].as_u64().unwrap_or_default();
                fake.clock.advance(Duration::from_secs(seconds)).await;
                continue;
            }
            "account" => {
                let login = step["login"].as_str().map(str::to_owned);
                *chosen.0.lock().unwrap_or_else(PoisonError::into_inner) = login;
                continue;
            }
            "edited" => continue,
            "restart" => {
                server = run(&fake, &chosen, checkout.path())?;
                continue;
            }
            _ => {}
        }
        fake.server.handle(replay(step["exchanges"].clone()));
        let input = &step["input"];
        let method = step["method"].as_str().unwrap_or_default();
        let answer = match name {
            "a refresh of one" => {
                let one = json!({ "projectId": "app", "repository": "Acme/App", "number": 7 });
                server.listing.forget_named(&one).await;
                let one: PullRequestRef = serde_json::from_value(one)?;
                server.summaries.invalidate(Some(&one));
                None
            }
            "the settings change" => {
                server.listing.invalidate();
                server.summaries.invalidate(None);
                None
            }
            _ => Some(match method {
                "detail" => server.listing.detail(input).await,
                "diff" => server.listing.diff(input).await,
                "stack" => server.listing.stack(input).await,
                _ => {
                    let reference: PullRequestRef = serde_json::from_value(input.clone())?;
                    let read = server.summaries.summary(&reference, true).await;
                    read.map_err(|failure| failure.wire())
                }
            }),
        };
        if let Some(answer) = answer {
            let answer = answer.map_err(|error| anyhow::anyhow!("{name}: {error}"))?;
            assert_eq!(said(method, &answer), step["answer"], "{name}");
        }
        server.listing.settled().await;
        let mut asked: Vec<String> = fake
            .server
            .take_seen()
            .iter()
            .map(|seen| named(&login_of(seen), &seen.path, &seen.body))
            .collect();
        let exchanges = step["exchanges"].as_array().into_iter().flatten();
        let mut upstream: Vec<String> = exchanges
            .map(|exchange| {
                let request = &exchange["request"];
                let login = exchange["login"].as_str().unwrap_or_default();
                let path = request["path"].as_str().unwrap_or_default();
                named(login, path, &request["body"])
            })
            .collect();
        asked.sort();
        upstream.sort();
        assert_eq!(asked, upstream, "{name}");
        if name == "a stack" {
            owners_alone(&fake.dir.path().join("caches/pull-requests"))?;
        }
    }

    Ok(())
}

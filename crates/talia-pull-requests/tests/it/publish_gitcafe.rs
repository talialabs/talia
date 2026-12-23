//! `GitCafe` in discovery and in publishing, against what upstream ran and
//! asked (`upstream/gitcafe_publish.mjs`). `cafe` is a script of the test's own
//! and the requests are answered here; no host is reached.

use std::collections::VecDeque;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_prims::ManualClock;
use talia_pull_requests::{
    Api, Call, Discovery, Failure, Http, HttpRequest, HttpResponse, LoginSettings, Logins, Output,
    Repositories, Tools, Unreachable,
};

use talia_pull_requests::github::HostSettings;

use crate::branch::git;
use crate::fake::Fake;
use crate::forgejo::program;
use crate::publish::{detail, driver, lines};

fn recorded() -> anyhow::Result<Value> {
    let text = include_str!("../upstream/expected/gitcafe_publish.json");
    Ok(serde_json::from_str(text)?)
}

/// No program and no variable of the login's own.
struct Nothing;

#[async_trait]
impl Tools for Nothing {
    async fn run(&self, _: Call) -> Result<Output, Failure> {
        Err(Failure::Missing)
    }

    fn env(&self, _: &str) -> Option<String> {
        None
    }
}

/// The token saved in Settings.
struct Saved(Value);

impl LoginSettings for Saved {
    fn host(&self, _: &str) -> (Value, Value) {
        let providers = json!({ "vault": { "label": "Vault" } });
        (json!({ "token": self.0 }), providers)
    }
}

struct Unasked;

#[async_trait]
impl Http for Unasked {
    async fn send(&self, _: HttpRequest) -> Result<HttpResponse, Unreachable> {
        Err(Unreachable)
    }
}

struct Empty;

impl HostSettings for Empty {
    fn github(&self) -> (Value, Value) {
        (Value::Null, Value::Null)
    }
}

/// Answers `--version`, notes the token it is asked with and says `stdout`,
/// `stderr` and `code`.
const CAFE: &str = r#"#!/bin/sh
here=$(dirname "$0")
[ "$1" = --version ] && { echo cafe 1.2.3; exit 0; }
printf '%s|%s\n' "$*" "$CAFE_TOKEN" >> "$here/ran"
cat "$here/out"
cat "$here/err" >&2
exit "$(cat "$here/code")"
"#;

async fn listed(
    fake: &Fake,
    folder: &Path,
    saved: Value,
    said: &Value,
) -> anyhow::Result<(Value, String)> {
    // `program` writes `gt`.
    program(folder, CAFE)?;
    std::fs::rename(folder.join("gt"), folder.join("cafe"))?;
    for tool in ["cat", "dirname"] {
        std::os::unix::fs::symlink(format!("/usr/bin/{tool}"), folder.join(tool))?;
    }
    let text = |key: &str| said[key].as_str().unwrap_or_default().to_owned();
    std::fs::write(folder.join("out"), text("stdout"))?;
    std::fs::write(folder.join("err"), text("stderr"))?;
    let code = said["code"].as_i64().unwrap_or(0).to_string();
    std::fs::write(folder.join("code"), code)?;
    let env = vec![
        ("PATH".into(), folder.as_os_str().to_owned()),
        ("HOME".into(), folder.as_os_str().to_owned()),
    ];
    let clock = Arc::new(fake.clock.clone());
    let logins = Logins::new(
        Arc::new(Nothing),
        Arc::new(Saved(saved)),
        clock.clone(),
        "/server".to_owned(),
    );
    let api = Arc::new(Api {
        http: Arc::new(Unasked),
        logins,
    });
    let discovery = Discovery::new(
        fake.github(),
        Arc::new(Empty),
        env,
        folder.to_owned(),
        clock,
    );
    let all = discovery.with_hosted(api).discover().await;
    let rows = all["sourceControlProviders"].as_array();
    let row = rows
        .into_iter()
        .flatten()
        .find(|row| row["kind"] == "gitcafe");
    let row = row.ok_or_else(|| anyhow::anyhow!("no GitCafe row"))?;
    let ran = std::fs::read_to_string(folder.join("ran")).unwrap_or_default();
    Ok((row["auth"].clone(), ran))
}

#[tokio::test]
async fn discovery_names_the_account_as_upstream_does() -> anyhow::Result<()> {
    let fake = Fake::start().await?;
    let recorded = recorded()?;
    let cases = recorded["accounts"].as_array().into_iter().flatten();
    for case in cases {
        let name = &case["name"];
        let folder = tempfile::tempdir()?;
        let (auth, ran) = listed(&fake, folder.path(), case["saved"].clone(), case).await?;
        assert_eq!(auth["status"], case["auth"]["status"], "{name}");
        for key in ["account", "host", "detail"] {
            assert_eq!(auth[key]["value"], case["auth"][key], "{name}: {key}");
        }
        // Upstream hands the token to `--version` too, which needs none.
        let theirs = case["ran"].as_array().into_iter().flatten();
        let theirs: String = theirs
            .filter(|run| run["args"] != "--version")
            .map(|run| {
                let text = |key: &str| run[key].as_str().unwrap_or_default();
                format!("{}|{}\n", text("args"), text("token"))
            })
            .collect();
        assert_eq!(ran, theirs, "{name}");
    }
    Ok(())
}

#[tokio::test]
async fn discovery_tells_of_a_secret_and_never_of_the_token() -> anyhow::Result<()> {
    let fake = Fake::start().await?;
    let folder = tempfile::tempdir()?;
    let reference = json!({ "provider": "vault", "ref": "item" });
    let said = json!({ "stdout": "" });
    let (auth, _) = listed(&fake, folder.path(), reference, &said).await?;
    assert_eq!(auth["status"], "unauthenticated");
    let detail = auth["detail"]["value"].as_str().unwrap_or_default();
    assert!(
        detail.starts_with("Could not read the credential from"),
        "{detail}"
    );

    // A `cafe` that repeats the token it was given.
    let folder = tempfile::tempdir()?;
    let message = json!({ "schemaVersion": 1, "error": {
        "code": "HTTP_ERROR", "message": "saved-token is refused", "status": 401,
    } });
    let said = json!({ "stderr": message.to_string(), "code": 4 });
    let (auth, _) = listed(&fake, folder.path(), json!("saved-token"), &said).await?;
    assert_eq!(auth["detail"]["value"], "[redacted] is refused");
    Ok(())
}

/// `CAFE_TOKEN`, and the host it is for.
struct Environment(&'static str);

#[async_trait]
impl Tools for Environment {
    async fn run(&self, _: Call) -> Result<Output, Failure> {
        Err(Failure::Missing)
    }

    fn env(&self, name: &str) -> Option<String> {
        match name {
            "CAFE_TOKEN" => Some("test-token".to_owned()),
            "CAFE_HOST" => Some(self.0.to_owned()),
            _ => None,
        }
    }
}

/// Gives the recorded answers in their order, the last of a repository that is
/// never admitted for good.
struct Replay {
    answers: Mutex<VecDeque<Value>>,
    seen: Mutex<Vec<Value>>,
}

#[async_trait]
impl Http for Replay {
    async fn send(&self, request: HttpRequest) -> Result<HttpResponse, Unreachable> {
        let mut asked = json!({
            "method": request.method,
            "url": request.url,
            "authorization": request.authorization.expose(),
        });
        if let Some(mut sent) = request.body {
            let key = sent["requestKey"].as_str().unwrap_or_default();
            if key.len() == 36 && key.as_bytes()[14] == b'4' {
                sent["requestKey"] = json!("<uuid>");
            }
            asked["sent"] = sent;
        }
        self.seen.lock().map_err(|_| Unreachable)?.push(asked);
        let mut answers = self.answers.lock().map_err(|_| Unreachable)?;
        let reply = match answers.len() {
            1 => answers.front().cloned(),
            _ => answers.pop_front(),
        };
        let reply = reply.ok_or(Unreachable)?;
        let status = u16::try_from(reply["status"].as_u64().unwrap_or(0));
        let status = status.map_err(|_| Unreachable)?;
        if status == 0 {
            return Err(Unreachable);
        }
        Ok(HttpResponse {
            status,
            headers: Vec::new(),
            body: reply["body"].as_str().unwrap_or_default().into(),
        })
    }
}

#[tokio::test]
async fn a_publish_asks_what_upstream_asks() -> anyhow::Result<()> {
    let fake = Fake::start().await?;
    let recorded = recorded()?;
    let cases = recorded["publish"].as_array().into_iter().flatten();
    // Upstream says one thing of every refusal; talia says when the repository
    // may be there, and how far GitCafe got with it.
    let unsure = [
        "the server fails",
        "an answer that cannot be read",
        "a connection that is lost",
        "a look that fails",
    ];
    for (index, case) in cases.enumerate() {
        let name = case["name"].as_str().unwrap_or_default();
        let home = fake.dir.path().join(format!("cafe-{index}"));
        let app = home.join("app");
        std::fs::create_dir_all(&app)?;
        git(&app, &["init", "-q", "-b", "main"]);
        if let Some(remote) = case["remote"].as_str() {
            git(&app, &["remote", "add", "origin", remote]);
        }
        let before = lines(&app, &["remote", "-v"]);
        let asked = case["asked"].as_array().cloned().unwrap_or_default();
        let http = Arc::new(Replay {
            answers: Mutex::new(asked.iter().map(|one| one["reply"].clone()).collect()),
            seen: Mutex::default(),
        });
        let staging = |key: &str| {
            case[key]
                .as_str()
                .is_some_and(|url| url.contains("staging"))
        };
        let host = match staging("remote") || staging("repository") {
            true => "staging.git.cafe",
            false => "git.cafe",
        };
        let clock = ManualClock::default();
        let logins = Logins::new(
            Arc::new(Environment(host)),
            Arc::new(Saved(Value::Null)),
            Arc::new(clock.clone()),
            "/server".to_owned(),
        );
        let api = Arc::new(Api {
            http: Arc::clone(&http) as Arc<dyn Http>,
            logins,
        });
        let repositories = Repositories::new(
            driver(&home, &home),
            fake.github(),
            home.clone(),
            home.clone(),
            None,
        )
        .with_clock(Arc::new(clock.clone()))
        .with_hosted(api);
        let input = json!({
            "cwd": app,
            "provider": "gitcafe",
            "repository": case["repository"],
            "visibility": case["visibility"],
        });

        let publishing = tokio::spawn(async move { repositories.publish(&input).await });
        // Two sleeps wait between two looks: the pause and the time limit.
        while !publishing.is_finished() {
            match clock.sleepers() {
                2.. => clock.advance(Duration::from_millis(500)).await,
                _ => tokio::task::yield_now().await,
            }
        }
        let done = publishing.await?;

        let mut seen = http
            .seen
            .lock()
            .map(|seen| seen.clone())
            .unwrap_or_default();
        if let Some(requests) = case["requests"].as_u64() {
            assert_eq!(seen.len() as u64, requests, "{name}");
            seen.truncate(asked.len());
        }
        let theirs: Vec<Value> = asked
            .into_iter()
            .map(|mut one| {
                if let Some(one) = one.as_object_mut() {
                    one.remove("reply");
                }
                one
            })
            .collect();
        assert_eq!(seen, theirs, "{name}");
        if let Some(made) = case["published"].get("ok") {
            let done = done.map_err(|error| anyhow::anyhow!("{name}: {error}"))?;
            // Nothing is committed, so nothing is pushed.
            assert_eq!(done["status"], "remote_added", "{name}");
            assert_eq!(done["remoteUrl"], made["sshUrl"], "{name}");
            for key in ["nameWithOwner", "url", "sshUrl"] {
                assert_eq!(done["repository"][key], made[key], "{name}: {key}");
            }
            assert!(
                !lines(&app, &["remote", "-v"])
                    .join(" ")
                    .contains("test-token")
            );
            continue;
        }
        let said = detail(done);
        let theirs = case["published"]["detail"].as_str().unwrap_or_default();
        if unsure.contains(&name) {
            assert!(
                said.contains("may already have been made"),
                "{name}: {said}"
            );
        } else if theirs.starts_with("GitCafe repository ") {
            assert_eq!(said, theirs, "{name}");
        } else {
            let generic = "The source control operation could not be completed.";
            assert_eq!(said, generic, "{name}");
        }
        assert_eq!(lines(&app, &["remote", "-v"]), before, "{name}");
    }
    Ok(())
}

/// Upstream would add and push to whatever the answer names.
#[tokio::test]
async fn an_answer_about_another_repository_is_pushed_nowhere() -> anyhow::Result<()> {
    let fake = Fake::start().await?;
    let home = fake.dir.path().join("other");
    let app = home.join("app");
    std::fs::create_dir_all(&app)?;
    git(&app, &["init", "-q", "-b", "main"]);
    let made = json!({ "repoId": "r1", "state": "complete", "owner": "someone", "name": "else" });
    let http = Arc::new(Replay {
        answers: Mutex::new([json!({ "status": 201, "body": made.to_string() })].into()),
        seen: Mutex::default(),
    });
    let logins = Logins::new(
        Arc::new(Environment("git.cafe")),
        Arc::new(Saved(Value::Null)),
        Arc::new(fake.clock.clone()),
        "/server".to_owned(),
    );
    let repositories = Repositories::new(
        driver(&home, &home),
        fake.github(),
        home.clone(),
        home.clone(),
        None,
    )
    .with_hosted(Arc::new(Api { http, logins }));
    let input = json!({
        "cwd": app,
        "provider": "gitcafe",
        "repository": "acme/new",
        "visibility": "private",
    });

    let said = detail(repositories.publish(&input).await);

    assert!(
        said.starts_with("GitCafe answered with someone/else where acme/new was asked for"),
        "{said}"
    );
    assert!(lines(&app, &["remote"]).is_empty());
    Ok(())
}

//! Publishing and starring against what upstream's server answered and asked
//! GitHub (`record.sh publish`): a local server in GitHub's place, bare
//! repositories on disk to push to, and an `ssh` that turns everyone away.

use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::sync::Arc;

use serde_json::{Value, json};
use talia_git::{GitDriver, GitSettings};
use talia_prims::{SystemClock, SystemRandom, Uuids};
use talia_pull_requests::Repositories;

use crate::branch::git;
use crate::fake::{Answer, Fake};

/// Git as the server runs it, with `bin` before the machine's own.
fn driver(home: &Path, bin: &Path) -> GitDriver {
    let path = format!("{}:/usr/bin:/bin", bin.display());
    let environment = [
        ("PATH", path.as_str()),
        ("HOME", &home.to_string_lossy()),
        ("GIT_CONFIG_NOSYSTEM", "1"),
        ("GIT_CONFIG_GLOBAL", "/dev/null"),
    ]
    .map(|(name, value)| (name.into(), value.into()));
    let settings = GitSettings::new(environment.into_iter().collect());
    let uuids = Uuids::new(Arc::new(SystemRandom), Arc::new(SystemClock::new()));
    GitDriver::new(settings, Arc::new(uuids))
}

/// The bare repositories the recorder's GitHub made for what it was asked.
fn make_remotes(case: &Value) {
    for request in case["requests"].as_array().unwrap() {
        let Some(url) = request["reply"]["html_url"].as_str() else {
            continue;
        };
        if !url.ends_with("nowhere.git") {
            std::fs::create_dir_all(url).unwrap();
            git(Path::new(url), &["init", "-q", "--bare"]);
        }
    }
}

/// A checkout with one commit on `main` and no remote, then the case's own
/// changes.
fn checkout(folder: &Path, setup: &Value) {
    std::fs::create_dir(folder).unwrap();
    git(folder, &["init", "-q", "-b", "main"]);
    git(folder, &["config", "user.name", "Test"]);
    git(folder, &["config", "user.email", "test@localhost"]);
    git(folder, &["commit", "-q", "--allow-empty", "-m", "First"]);
    for line in setup.as_array().into_iter().flatten() {
        let line = line.as_str().unwrap();
        let done = std::process::Command::new("/bin/sh")
            .args(["-c", line])
            .current_dir(folder)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            // The recorder's sandbox starts repositories on `main`.
            .env("GIT_CONFIG_COUNT", "1")
            .env("GIT_CONFIG_KEY_0", "init.defaultBranch")
            .env("GIT_CONFIG_VALUE_0", "main")
            .output()
            .unwrap();
        assert!(done.status.success(), "{line}: {done:?}");
    }
}

fn lines(folder: &Path, args: &[&str]) -> Vec<String> {
    let done = std::process::Command::new("git")
        .args(args)
        .current_dir(folder)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .unwrap();
    let out = String::from_utf8(done.stdout).unwrap();
    out.lines().map(str::to_owned).collect()
}

#[tokio::test]
async fn publishing_and_stars_answer_as_upstream_does() -> anyhow::Result<()> {
    let recorded: Vec<Value> =
        serde_json::from_str(include_str!("../upstream/expected/publish.json"))?;
    let fake = Fake::start().await?;
    let dir = fake.dir.path().join("cases");
    std::fs::create_dir_all(dir.join("remotes"))?;
    let bin = dir.join("bin");
    std::fs::create_dir(&bin)?;
    let ssh = bin.join("ssh");
    std::fs::write(
        &ssh,
        "#!/bin/sh\necho 'git@github.com: Permission denied (publickey).' >&2\nexit 255\n",
    )?;
    std::fs::set_permissions(&ssh, std::fs::Permissions::from_mode(0o755))?;
    let home = fake.dir.path().to_owned();
    let repositories =
        Repositories::new(driver(&home, &bin), fake.github(), home.clone(), home, None);
    let text = dir.to_string_lossy().into_owned();

    for (index, case) in recorded.iter().enumerate() {
        let name = case["name"].as_str().unwrap();
        let method = case["method"].as_str().unwrap();
        if method.contains("signIn") {
            continue;
        }
        let case: Value = serde_json::from_str(&case.to_string().replace("{dir}", &text))?;
        let cwd = dir.join(format!("case-{index}"));
        checkout(&cwd, &case["setup"]);
        make_remotes(&case);
        for request in case["requests"].as_array().unwrap() {
            fake.server.queue(Answer {
                status: u16::try_from(request["status"].as_u64().unwrap())?,
                headers: Vec::new(),
                body: match &request["reply"] {
                    Value::Null => String::new(),
                    reply => reply.to_string(),
                },
            });
        }
        let mut input = case["input"].clone();
        let answer = match method {
            "sourceControl.publishRepository" => {
                input["cwd"] = json!(cwd.to_str().unwrap());
                repositories.publish(&input).await
            }
            "sourceControl.publishHost" => Ok(repositories.publish_host(&input).await),
            "sourceControl.appAccess" => Ok(json!({ "status": "signed-out" })),
            "sourceControl.starred" => Ok(json!(repositories.starred(&input).await)),
            "sourceControl.star" => Ok(json!(repositories.star(&input).await)),
            other => panic!("{other}"),
        };
        let answer = match answer {
            Ok(done) => json!({ "ok": done }),
            Err(error) => json!({ "error": error }),
        };
        assert_eq!(answer, case["answer"], "{name}");

        let seen: Vec<Value> = fake
            .server
            .take_seen()
            .into_iter()
            .map(|seen| json!([seen.method, seen.path, seen.body]))
            .collect();
        let asked = case["requests"].as_array().unwrap().iter();
        let asked: Vec<Value> = asked
            .map(|request| json!([request["method"], request["path"], request["body"]]))
            .collect();
        assert_eq!(seen, asked, "{name}");
        assert!(!fake.server.drop_queued(), "{name}");

        if let Some(after) = case.get("after") {
            let remotes = lines(&cwd, &["remote", "-v"]);
            assert_eq!(json!(remotes), after["remotes"], "{name}");
            let tracked = lines(&cwd, &["config", "--get-regexp", "^branch\\."]);
            assert_eq!(json!(tracked), after["tracked"], "{name}");
        }
    }
    Ok(())
}

/// Upstream's own repository is answered as starred without asking, so that
/// the app does not ask talia's users for a star.
#[tokio::test]
async fn upstreams_repository_counts_as_starred() -> anyhow::Result<()> {
    let fake = Fake::start().await?;
    let home = fake.dir.path().to_owned();
    let driver = driver(&home, &home);
    let repositories = Repositories::new(driver, fake.github(), home.clone(), home, None);
    let input =
        json!({ "provider": "github", "host": "github.com", "repository": "PingDotGG/t3code" });
    assert!(repositories.starred(&input).await);
    assert!(fake.server.seen().is_empty());
    Ok(())
}

/// A `glab` that logs what it was asked, with the host and token it got, and
/// answers from the files beside it.
const GLAB: &str = r#"#!/bin/sh
here=$(dirname "$0")
echo "$*|${GITLAB_HOST-}|${GITLAB_TOKEN-}" >> "$here/glab-calls"
case "$*" in
  "config get host") [ -f "$here/config" ] && cat "$here/config" || exit 1 ;;
  "auth status") cat "$here/status-out"; cat "$here/status-err" >&2; exit "$(cat "$here/status-code")" ;;
  *namespaces/*) echo '{"id":9}' ;;
  *"--method POST projects "*) [ -f "$here/made" ] && cat "$here/made" || exit 1 ;;
  *) exit 1 ;;
esac
"#;

/// Repositories whose `glab` is [`GLAB`] in `dir`.
fn with_glab(fake: &Fake, dir: &Path, env: &Value) -> anyhow::Result<Repositories> {
    let glab = dir.join("glab");
    std::fs::write(&glab, GLAB)?;
    std::fs::set_permissions(&glab, std::fs::Permissions::from_mode(0o755))?;
    let path = format!("{}:/usr/bin:/bin", dir.display());
    let mut set = std::collections::HashMap::from([("PATH".to_owned(), path)]);
    for (name, value) in env.as_object().into_iter().flatten() {
        set.insert(name.clone(), value.as_str().unwrap_or_default().to_owned());
    }
    let repositories = Repositories::new(
        driver(dir, dir),
        fake.github(),
        dir.to_owned(),
        dir.to_owned(),
        None,
    );
    Ok(repositories.with_gitlab(set))
}

/// The made-up `glab`'s calls so far, each as argv, host and token.
fn calls(dir: &Path) -> Vec<Value> {
    let log = dir.join("glab-calls");
    let text = std::fs::read_to_string(&log).unwrap_or_default();
    let _ = std::fs::remove_file(log);
    text.lines()
        .map(|line| json!(line.split('|').collect::<Vec<_>>()))
        .collect()
}

/// Which GitLab is named for a checkout, and what is then asked of it, as
/// upstream does (`record.sh publish_gitlab`). One difference: with no host
/// confirmed talia makes nothing.
#[tokio::test]
async fn a_gitlab_publish_goes_to_the_host_that_was_named() -> anyhow::Result<()> {
    let recorded: Vec<Value> =
        serde_json::from_str(include_str!("../upstream/expected/publish_gitlab.json"))?;
    let fake = Fake::start().await?;
    for (index, case) in recorded.iter().enumerate() {
        let name = case["name"].as_str().unwrap();
        let dir = fake.dir.path().join(format!("gitlab-{index}"));
        std::fs::create_dir_all(&dir)?;
        let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
        if let Some(config) = case["config"].as_str() {
            std::fs::write(dir.join("config"), config)?;
        }
        std::fs::write(dir.join("status-out"), text(&case["status"]["stdout"]))?;
        std::fs::write(dir.join("status-err"), text(&case["status"]["stderr"]))?;
        std::fs::write(dir.join("status-code"), case["status"]["code"].to_string())?;
        let bare = dir.join("made.git");
        std::fs::create_dir(&bare)?;
        git(&bare, &["init", "-q", "--bare"]);
        if case.get("create").is_none() {
            let made = json!({
                "path_with_namespace": "group/made",
                "web_url": bare,
                "ssh_url_to_repo": bare,
            });
            std::fs::write(dir.join("made"), made.to_string())?;
        }
        let repositories = with_glab(&fake, &dir, &case["env"])?;
        let cwd = dir.join("app");
        checkout(&cwd, &Value::Null);
        for remote in case["remotes"].as_array().unwrap() {
            let (name, url, push) = (text(&remote[0]), text(&remote[1]), text(&remote[2]));
            git(&cwd, &["remote", "add", &name, &url]);
            if push != url {
                git(&cwd, &["remote", "set-url", "--push", &name, &push]);
            }
        }
        let asked = json!({ "cwd": cwd, "provider": "gitlab" });
        let host = repositories.publish_host(&asked).await;
        assert_eq!(host, json!({ "host": case["host"] }), "{name}");
        assert_eq!(json!(calls(&dir)), case["hostAsked"], "{name}");

        let mut input = asked;
        for key in ["repository", "visibility", "expectedHost"] {
            if let Some(value) = case.get(key) {
                input[key] = value.clone();
            }
        }
        let before = lines(&cwd, &["remote", "-v"]);
        let done = repositories.publish(&input).await;
        let asked = calls(&dir);
        if case.get("expectedHost").is_none() {
            let refused = done.expect_err(name);
            assert!(
                refused["detail"]
                    .as_str()
                    .is_some_and(|detail| detail.starts_with("Which GitLab")),
                "{name}: {refused}"
            );
            assert!(asked.is_empty(), "{name}: {asked:?}");
        } else {
            assert_eq!(json!(asked), case["asked"], "{name}");
            match case["published"]["refused"].as_str() {
                None => {
                    let done = done.map_err(|error| anyhow::anyhow!("{name}: {error}"))?;
                    assert_eq!(done["status"], "pushed", "{name}: {done}");
                    continue;
                }
                Some(why) => {
                    let refused = done.expect_err(name);
                    let detail = text(&refused["detail"]);
                    let unconfirmed =
                        detail.starts_with("The GitLab destination could not be confirmed.");
                    assert_eq!(unconfirmed, why == "unconfirmed", "{name}: {detail}");
                }
            }
        }
        // Refused: no remote was added and nothing was pushed.
        assert_eq!(lines(&cwd, &["remote", "-v"]), before, "{name}");
        assert!(lines(&bare, &["for-each-ref"]).is_empty(), "{name}");
    }
    Ok(())
}

#[tokio::test]
async fn publishing_to_a_provider_without_it_says_so() -> anyhow::Result<()> {
    let fake = Fake::start().await?;
    let dir = fake.dir.path().to_owned();
    let repositories = with_glab(&fake, &dir, &Value::Null)?;
    let input = json!({ "cwd": dir, "provider": "bitbucket", "repository": "a/b" });
    let refused = repositories.publish(&input).await.expect_err("not built");
    assert!(
        refused["detail"]
            .as_str()
            .is_some_and(|detail| detail.starts_with("Publishing to this provider is not built"))
    );
    Ok(())
}

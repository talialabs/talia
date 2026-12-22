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
            "sourceControl.publishHost" => Ok(json!({ "host": null })),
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

/// Publishing to GitLab makes the project in its group, adds it and pushes. A
/// destination named by a client cannot be confirmed, and other providers are
/// said not to be built.
#[tokio::test]
async fn a_project_is_published_to_gitlab() -> anyhow::Result<()> {
    let fake = Fake::start().await?;
    let dir = fake.dir.path().to_owned();
    let remote = dir.join("made.git");
    std::fs::create_dir(&remote)?;
    git(&remote, &["init", "-q", "--bare"]);
    let made = json!({
        "path_with_namespace": "group/made",
        "web_url": remote,
        "ssh_url_to_repo": remote,
    });
    std::fs::write(dir.join("made"), made.to_string())?;
    let glab = dir.join("glab");
    std::fs::write(
        &glab,
        r#"#!/bin/sh
here=$(dirname "$0")
echo "$*" >> "$here/glab-calls"
case "$*" in
  "api namespaces/group") echo '{"id":9}' ;;
  "api --method POST projects "*) cat "$here/made" ;;
  *) exit 1 ;;
esac
"#,
    )?;
    std::fs::set_permissions(&glab, std::fs::Permissions::from_mode(0o755))?;
    let path = format!("{}:/usr/bin:/bin", dir.display());
    let env = std::collections::HashMap::from([("PATH".to_owned(), path)]);
    let repositories = Repositories::new(
        driver(&dir, &dir),
        fake.github(),
        dir.clone(),
        dir.clone(),
        None,
    )
    .with_gitlab(env);
    let cwd = dir.join("app");
    checkout(&cwd, &Value::Null);
    let mut input = json!({
        "cwd": cwd,
        "provider": "gitlab",
        "repository": "group/made",
        "visibility": "private",
    });

    let done = repositories.publish(&input).await;
    let done = done.map_err(|error| anyhow::anyhow!("{error}"))?;
    assert_eq!(done["status"], "pushed", "{done}");
    assert_eq!(done["repository"]["nameWithOwner"], "group/made");
    assert_eq!(
        std::fs::read_to_string(dir.join("glab-calls"))?,
        "api namespaces/group\napi --method POST projects --raw-field path=made \
         --raw-field name=made --raw-field visibility=private --raw-field namespace_id=9\n"
    );

    input["expectedHost"] = json!("gitlab.com");
    let refused = repositories.publish(&input).await.expect_err("unconfirmed");
    assert!(refused["detail"].as_str().is_some_and(|detail| {
        detail.starts_with("The GitLab destination could not be confirmed.")
    }));
    input["provider"] = json!("bitbucket");
    let refused = repositories.publish(&input).await.expect_err("not built");
    assert!(
        refused["detail"]
            .as_str()
            .is_some_and(|detail| detail.starts_with("Publishing to this provider is not built"))
    );
    Ok(())
}

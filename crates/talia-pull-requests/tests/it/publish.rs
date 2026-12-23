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
use talia_pull_requests::github::HostSettings;

use crate::branch::git;
use crate::fake::{Answer, Fake};
use crate::forgejo::{program, replay};

/// Git as the server runs it, with `bin` before the machine's own.
pub fn driver(home: &Path, bin: &Path) -> GitDriver {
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

pub fn lines(folder: &Path, args: &[&str]) -> Vec<String> {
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
  *namespaces/*) [ -f "$here/group" ] && cat "$here/group" || echo '{"id":9,"full_path":"Group"}' ;;
  *"--method POST projects "*) [ -f "$here/made" ] && cat "$here/made" && exit 0; cat "$here/made-err" >&2; exit 1 ;;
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
/// upstream does (`record.sh publish_gitlab`).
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
        // With none confirmed talia differs, which the next test covers.
        if case.get("expectedHost").is_none() {
            continue;
        }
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
        // Refused: no remote was added and nothing was pushed.
        assert_eq!(lines(&cwd, &["remote", "-v"]), before, "{name}");
        assert!(lines(&bare, &["for-each-ref"]).is_empty(), "{name}");
    }
    Ok(())
}

const CORP: &str = "gitlab.corp.example";

fn signed_in(host: &str) -> String {
    format!("{host}\n  \u{2713} Logged in to {host} as someone (config)\n")
}

/// A folder to publish from, whose `glab` is signed in as `status` says, has
/// `config` as its host and answers the request that makes a project.
struct Publish {
    repositories: Repositories,
    dir: std::path::PathBuf,
    bare: std::path::PathBuf,
}

impl Publish {
    fn new(
        fake: &Fake,
        name: &str,
        status: &str,
        config: &str,
        env: &Value,
    ) -> anyhow::Result<Self> {
        let dir = fake.dir.path().join(name);
        std::fs::create_dir_all(&dir)?;
        std::fs::write(dir.join("config"), config)?;
        std::fs::write(dir.join("status-out"), "")?;
        std::fs::write(dir.join("status-err"), status)?;
        std::fs::write(dir.join("status-code"), "0")?;
        std::fs::write(dir.join("made-err"), "")?;
        let bare = dir.join("made.git");
        std::fs::create_dir(&bare)?;
        git(&bare, &["init", "-q", "--bare"]);
        let made = json!({
            "path_with_namespace": "group/made",
            "web_url": bare,
            "ssh_url_to_repo": bare,
        });
        std::fs::write(dir.join("made"), made.to_string())?;
        checkout(&dir.join("app"), &Value::Null);
        let repositories = with_glab(fake, &dir, env)?;
        Ok(Self {
            repositories,
            dir,
            bare,
        })
    }

    /// Publishes as `expected` confirms, or as New project does without it.
    async fn publish(&self, expected: Option<&str>) -> Result<Value, Value> {
        let mut input = json!({
            "cwd": self.dir.join("app"),
            "provider": "gitlab",
            "repository": "group/made",
            "visibility": "private",
        });
        if let Some(expected) = expected {
            input["expectedHost"] = json!(expected);
        }
        self.repositories.publish(&input).await
    }

    /// What was asked of GitLab's API.
    fn asked(&self) -> Vec<String> {
        calls(&self.dir)
            .iter()
            .filter_map(|call| call[0].as_str().map(str::to_owned))
            .filter(|argv| argv.starts_with("api "))
            .collect()
    }

    fn untouched(&self) {
        assert!(lines(&self.dir.join("app"), &["remote", "-v"]).is_empty());
        assert!(lines(&self.bare, &["for-each-ref"]).is_empty());
    }
}

pub fn detail(answer: Result<Value, Value>) -> String {
    let refused = answer.expect_err("refused");
    refused["detail"].as_str().unwrap_or_default().to_owned()
}

/// New project names no host. It goes to the one of the account that was
/// shown, pinned on every call, or nowhere.
#[tokio::test]
async fn a_new_project_goes_to_the_accounts_gitlab_or_nowhere() -> anyhow::Result<()> {
    let fake = Fake::start().await?;
    let one = Publish::new(&fake, "one", &signed_in(CORP), CORP, &Value::Null)?;
    let done = one.publish(None).await;
    let done = done.map_err(|error| anyhow::anyhow!("{error}"))?;
    assert_eq!(done["status"], "pushed", "{done}");
    let made = one.asked();
    assert_eq!(made.len(), 2, "{made:?}");
    for argv in made {
        assert!(
            argv.starts_with(&format!("api --hostname {CORP} ")),
            "{argv}"
        );
    }

    // The account shown is gitlab.com's, `glab` would take the other host.
    let two = signed_in("gitlab.com") + &signed_in(CORP);
    let two = Publish::new(&fake, "two", &two, CORP, &Value::Null)?;
    let refused = detail(two.publish(None).await);
    assert!(
        refused.contains("Publish repository in the Git menu"),
        "{refused}"
    );
    assert!(two.asked().is_empty());
    two.untouched();
    Ok(())
}

#[tokio::test]
async fn a_configured_host_that_is_a_url_is_named_as_a_host() -> anyhow::Result<()> {
    let fake = Fake::start().await?;
    let url = format!("https://{CORP}/");
    let env = json!({ "GITLAB_HOST": url });
    let one = Publish::new(&fake, "url", &signed_in(CORP), &url, &env)?;
    let asked = json!({ "cwd": one.dir.join("app"), "provider": "gitlab" });
    let named = one.repositories.publish_host(&asked).await;
    assert_eq!(named, json!({ "host": CORP }));
    assert!(one.publish(Some(CORP)).await.is_ok());
    Ok(())
}

#[tokio::test]
async fn a_group_read_as_another_is_refused() -> anyhow::Result<()> {
    let fake = Fake::start().await?;
    let one = Publish::new(&fake, "group", &signed_in(CORP), CORP, &Value::Null)?;
    let other = r#"{"id":9,"full_path":"someone/else"}"#;
    std::fs::write(one.dir.join("group"), other)?;
    assert!(one.publish(Some(CORP)).await.is_err());
    let asked = one.asked();
    assert!(!asked.iter().any(|argv| argv.contains("POST")), "{asked:?}");
    one.untouched();
    Ok(())
}

/// A request to make a project that got no clear answer may have made it.
#[tokio::test]
async fn an_unclear_answer_says_the_project_may_be_there() -> anyhow::Result<()> {
    let fake = Fake::start().await?;
    let cases = [
        (
            "taken",
            None,
            "glab: has already been taken (HTTP 400)",
            false,
        ),
        ("forbidden", None, "glab: 403 Forbidden (HTTP 403)", false),
        ("gateway", None, "glab: 502 Bad Gateway (HTTP 502)", true),
        ("cut", None, "read: connection reset by peer", true),
        ("page", Some("<html>busy</html>"), "", true),
    ];
    for (name, made, error, unsure) in cases {
        let one = Publish::new(&fake, name, &signed_in(CORP), CORP, &Value::Null)?;
        std::fs::remove_file(one.dir.join("made"))?;
        if let Some(made) = made {
            std::fs::write(one.dir.join("made"), made)?;
        }
        std::fs::write(one.dir.join("made-err"), error)?;
        let said = detail(one.publish(Some(CORP)).await);
        let may = format!("may already have been made on {CORP}");
        assert_eq!(said.contains(&may), unsure, "{name}: {said}");
        one.untouched();
    }
    Ok(())
}

#[tokio::test]
async fn publishing_to_a_provider_without_it_says_so() -> anyhow::Result<()> {
    let fake = Fake::start().await?;
    let dir = fake.dir.path().to_owned();
    let repositories = with_glab(&fake, &dir, &Value::Null)?;
    let input = json!({ "cwd": dir, "provider": "gitcafe", "repository": "a/b" });
    let refused = repositories.publish(&input).await.expect_err("not built");
    assert!(
        refused["detail"]
            .as_str()
            .is_some_and(|detail| detail.starts_with("Publishing to this provider is not built"))
    );
    Ok(())
}

/// Repositories whose `gt` is the one in `home`, with nothing to commit in
/// `home/app`.
fn with_gt(fake: &Fake, home: &Path) -> anyhow::Result<Repositories> {
    let cwd = home.join("app");
    std::fs::create_dir_all(&cwd)?;
    git(&cwd, &["init", "-q"]);
    let env = std::collections::HashMap::from([
        (
            "PATH".to_owned(),
            format!("{}:/usr/bin:/bin", home.display()),
        ),
        ("HOME".to_owned(), home.to_string_lossy().into_owned()),
    ]);
    let repositories = Repositories::new(
        driver(home, home),
        fake.github(),
        home.to_owned(),
        home.to_owned(),
        None,
    );
    Ok(repositories.with_hosts(env, Arc::new(NoSettings)))
}

pub struct NoSettings;

impl HostSettings for NoSettings {
    fn github(&self) -> (Value, Value) {
        (Value::Null, Value::Null)
    }
}

/// The API requests the made-up `gt` got, each as method, path and body.
fn gt_calls(home: &Path) -> Vec<Value> {
    let log = std::fs::read_to_string(home.join("gt-calls")).unwrap_or_default();
    log.lines()
        // Discovery also asks `gt` for its version.
        .filter(|line| line.starts_with("GET ") || line.starts_with("POST "))
        .map(|line| {
            let mut parts = line.splitn(3, ' ');
            let (method, path) = (parts.next().unwrap(), parts.next().unwrap());
            let body = parts.next().filter(|body| !body.is_empty());
            let body = body.map(|body| serde_json::from_str::<Value>(body).unwrap());
            json!([method, path, body])
        })
        .collect()
}

async fn published(repositories: &Repositories, home: &Path, asked: &str) -> Result<Value, Value> {
    let input = json!({
        "cwd": home.join("app"),
        "provider": "forgejo",
        "repository": asked,
        "visibility": "private",
    });
    repositories.publish(&input).await
}

/// What a publish asks a Forgejo server, as upstream does (`record.sh
/// publish_forgejo`). Where the answer leaves it open whether the repository
/// was made, talia says so and upstream does not.
#[tokio::test]
async fn a_forgejo_publish_asks_what_upstream_asks() -> anyhow::Result<()> {
    let recorded: Vec<Value> =
        serde_json::from_str(include_str!("../upstream/expected/publish_forgejo.json"))?;
    let fake = Fake::start().await?;
    for (index, case) in recorded.iter().enumerate() {
        let name = case["name"].as_str().unwrap();
        let home = fake.dir.path().join(format!("forgejo-{index}"));
        std::fs::create_dir_all(&home)?;
        replay(&home, case)?;
        let repositories = with_gt(&fake, &home)?;
        let input = json!({
            "cwd": home.join("app"),
            "provider": "forgejo",
            "repository": case["repository"],
            "visibility": case["visibility"],
        });
        let done = repositories.publish(&input).await;
        let asked = case["asked"].as_array().unwrap();
        let asked: Vec<Value> = asked
            .iter()
            .map(|one| json!([one["method"], one["path"], one["body"]]))
            .collect();
        assert_eq!(gt_calls(&home), asked, "{name}");
        if let Some(made) = case["published"].get("ok") {
            let done = done.map_err(|error| anyhow::anyhow!("{name}: {error}"))?;
            assert_eq!(done["status"], "remote_added", "{name}");
            assert_eq!(done["remoteUrl"], made["sshUrl"], "{name}");
            for key in ["nameWithOwner", "url", "sshUrl"] {
                assert_eq!(done["repository"][key], made[key], "{name}");
            }
            continue;
        }
        let detail = detail(done);
        let open = case["refused"] == 500 || case.get("text").is_some();
        assert_eq!(
            detail.contains("may already have been made on forgejo.example.test"),
            open,
            "{name}: {detail}"
        );
        assert!(lines(&home.join("app"), &["remote"]).is_empty(), "{name}");
    }
    Ok(())
}

const A: &str = "https://a.example.test";
const B: &str = "https://b.example.test";

/// A `gt` signed in to `servers`, whose default is B. Each API call is noted
/// with its address; a repository it makes is cloned from `bare`.
fn gt_on(home: &Path, servers: &[&str], slow: bool, bare: &Path) -> anyhow::Result<()> {
    let accounts: Vec<Value> = servers
        .iter()
        .map(|server| json!({ "host": server, "user": "octo", "active": true, "verified": true }))
        .collect();
    std::fs::write(home.join("accounts"), Value::from(accounts).to_string())?;
    let made = json!({ "full_name": "octo/made", "clone_url": bare, "ssh_url": bare });
    std::fs::write(home.join("made"), made.to_string())?;
    let slow = match slow {
        true => "case \"$*\" in *--verify*) echo 'context deadline exceeded' >&2; exit 1;; esac",
        false => "",
    };
    program(
        home,
        &format!(
            r#"#!/bin/sh
here=$(dirname "$0")
{slow}
case "$1" in
version) echo 'gt 2.0.0';;
config) echo {B};;
auth) cat "$here/accounts";;
api)
  for url; do :; done
  echo "$url" >> "$here/asked-api"
  echo "HTTP/1.1 200" >&2
  case "$url" in */api/v1/user) echo '{{"login":"octo"}}';; *) cat "$here/made";; esac;;
esac
"#
        ),
    )
}

/// A bare repository under `home`, and a commit in `home/app` to push there.
pub fn to_push(home: &Path) -> anyhow::Result<std::path::PathBuf> {
    let bare = home.join("made.git");
    std::fs::create_dir_all(&bare)?;
    git(&bare, &["init", "-q", "--bare"]);
    let cwd = home.join("app");
    let commit = ["commit", "-q", "--allow-empty", "-m", "one"];
    let who = ["-c", "user.name=a", "-c", "user.email=a@example.test"];
    git(&cwd, &[&who[..], &commit[..]].concat());
    Ok(bare)
}

/// A name alone goes to the server discovery shows, chosen as upstream chooses
/// it; only between servers with none shown is it refused.
#[tokio::test]
async fn a_forgejo_publish_goes_to_the_server_shown() -> anyhow::Result<()> {
    let fake = Fake::start().await?;
    let under = "https://a.example.test:3000/forge";
    let full = "https://a.example.test:3000/forge/octo/made";
    // Name, `gt`'s servers, whether it is slow, what was asked, where it goes.
    type Case<'a> = (&'a str, &'a [&'a str], bool, &'a str, Option<&'a str>);
    let cases: [Case; 7] = [
        ("one", &[A], false, "made", Some(A)),
        ("default", &[A, B], false, "made", Some(B)),
        (
            "url",
            &[A, B],
            false,
            "https://a.example.test/octo/made",
            Some(A),
        ),
        ("slow", &[A], true, "made", Some(A)),
        ("slow-two", &[A, B], true, "made", None),
        ("path", &[under], false, "made", Some(under)),
        ("full-path", &[under], false, full, Some(under)),
    ];
    for (name, servers, slow, asked, goes) in cases {
        let home = fake.dir.path().join(name);
        std::fs::create_dir_all(&home)?;
        let repositories = with_gt(&fake, &home)?;
        let bare = to_push(&home)?;
        gt_on(&home, servers, slow, &bare)?;
        let done = published(&repositories, &home, asked).await;
        let Some(server) = goes else {
            let told = detail(done);
            assert!(told.contains("full server URL"), "{name}: {told}");
            assert!(!home.join("asked-api").exists(), "{name}");
            continue;
        };
        let done = done.map_err(|error| anyhow::anyhow!("{name}: {error}"))?;
        assert_eq!(done["status"], "pushed", "{name}: {done}");
        assert!(!lines(&bare, &["for-each-ref"]).is_empty(), "{name}");
        for url in std::fs::read_to_string(home.join("asked-api"))?.lines() {
            let below = format!("{server}/api/v1/");
            assert!(url.starts_with(&below), "{name}: {url}");
        }
    }
    Ok(())
}

/// `fj` on one server and `gt` on another: upstream shows and uses `fj`'s.
/// Its server is asked over HTTPS, which no stand-in here speaks, so the
/// publish ends there, with `gt`'s server never asked.
#[tokio::test]
async fn a_forgejo_publish_with_fj_and_gt_goes_to_fj_s_server() -> anyhow::Result<()> {
    let fake = Fake::start().await?;
    let home = fake.dir.path().join("both");
    std::fs::create_dir_all(&home)?;
    let repositories = with_gt(&fake, &home)?;
    let bare = to_push(&home)?;
    gt_on(&home, &[B], false, &bare)?;
    let folder = home.join(".local/share/forgejo-cli");
    std::fs::create_dir_all(&folder)?;
    let keys = json!({ "hosts": { "a.example.test": { "type": "Application", "token": "x" } } });
    std::fs::write(folder.join("keys.json"), keys.to_string())?;
    let fj = home.join("fj");
    std::fs::write(
        &fj,
        "#!/bin/sh\necho \"$@\" >> \"$(dirname \"$0\")/fj-calls\"\n",
    )?;
    std::fs::set_permissions(&fj, std::fs::Permissions::from_mode(0o755))?;

    let told = detail(published(&repositories, &home, "octo/made").await);

    assert!(!told.contains("full server URL"), "{told}");
    let asked = std::fs::read_to_string(home.join("fj-calls"))?;
    assert!(
        asked.contains("--host https://a.example.test whoami"),
        "{asked}"
    );
    assert!(!home.join("asked-api").exists());
    Ok(())
}

/// The repository is there although the remote could not be added: the reader
/// is told where, since publishing again would find the name taken.
#[tokio::test]
async fn a_repository_that_got_no_remote_is_said_to_be_there() -> anyhow::Result<()> {
    let fake = Fake::start().await?;
    let home = fake.dir.path().join("no-remote");
    std::fs::create_dir_all(&home)?;
    let repositories = with_gt(&fake, &home)?;
    let bare = to_push(&home)?;
    gt_on(&home, &[A], false, &bare)?;
    let input = json!({
        "cwd": home.join("app"),
        "provider": "forgejo",
        "repository": "made",
        "visibility": "private",
        "remoteName": "no such..name",
    });

    let told = detail(repositories.publish(&input).await);

    let made = format!("was made at {}", bare.display());
    assert!(told.contains(&made), "{told}");
    assert!(told.contains("name taken"), "{told}");
    Ok(())
}

/// Work of a private repository is refused before anything is made, and goes
/// once the user says that it may be seen there.
#[tokio::test]
async fn private_work_is_refused_before_a_repository_is_made() -> anyhow::Result<()> {
    let fake = Fake::start().await?;
    let home = fake.dir.path().join("private");
    std::fs::create_dir_all(&home)?;
    let repositories = with_gt(&fake, &home)?;
    let bare = to_push(&home)?;
    gt_on(&home, &[A], false, &bare)?;
    let app = home.join("app");
    let url = "https://source.tanstack.com/acme/app.private.git";
    git(&app, &["remote", "add", "origin", url]);
    git(&app, &["branch", "-M", "mine"]);
    git(&app, &["update-ref", "refs/remotes/origin/main", "HEAD"]);

    let told = detail(published(&repositories, &home, "made").await);

    assert!(told.starts_with("No repository was made. "), "{told}");
    assert!(told.contains("acme/app.private"), "{told}");
    // `origin` is taken, so that is its name.
    let set = "`git config branch.mine.pushRemote origin-1`";
    assert!(told.contains(set), "{told}");
    let made = |calls: Vec<Value>| calls.iter().filter(|call| call[0] == "POST").count();
    assert_eq!(made(gt_calls(&home)), 0);
    assert_eq!(lines(&app, &["remote"]), ["origin"]);

    git(&app, &["config", "branch.mine.pushRemote", "origin-1"]);
    let done = published(&repositories, &home, "made").await;

    let done = done.map_err(|error| anyhow::anyhow!("{error}"))?;
    assert_eq!(done["status"], "pushed", "{done}");
    assert_eq!(done["remoteName"], "origin-1", "{done}");
    assert_eq!(made(gt_calls(&home)), 1);
    Ok(())
}

/// What a publish asks Bitbucket, as upstream does (`record.sh
/// publish_bitbucket`), and what the reader is told when it may have been made.
#[tokio::test]
async fn a_bitbucket_publish_asks_what_upstream_asks() -> anyhow::Result<()> {
    let recorded: Vec<Value> =
        serde_json::from_str(include_str!("../upstream/expected/publish_bitbucket.json"))?;
    let fake = Fake::start().await?;
    let home = fake.dir.path().to_owned();
    let cwd = home.join("app");
    std::fs::create_dir_all(&cwd)?;
    git(&cwd, &["init", "-q"]);
    let env = std::collections::HashMap::from([
        (
            "T3CODE_BITBUCKET_API_BASE_URL".to_owned(),
            format!("{}/2.0", fake.base),
        ),
        (
            "T3CODE_BITBUCKET_ACCESS_TOKEN".to_owned(),
            "invented".to_owned(),
        ),
    ]);
    let repositories = Repositories::new(
        driver(&home, &home),
        fake.github(),
        home.clone(),
        home.clone(),
        None,
    )
    .with_hosts(env, Arc::new(NoSettings));
    for case in &recorded {
        let name = case["name"].as_str().unwrap();
        for one in case["asked"].as_array().unwrap() {
            let reply = &one["reply"];
            let text = reply["text"].as_str().map(str::to_owned);
            fake.server.queue(Answer {
                status: u16::try_from(reply["status"].as_u64().unwrap())?,
                headers: Vec::new(),
                body: text.unwrap_or_else(|| reply["body"].to_string()),
            });
        }
        let done = repositories
            .publish(&json!({
                "cwd": cwd,
                "provider": "bitbucket",
                "repository": case["repository"],
                "visibility": case["visibility"],
            }))
            .await;
        let sent: Vec<Value> = fake
            .server
            .take_seen()
            .iter()
            .map(|seen| {
                let path = seen.path.strip_prefix("/2.0").unwrap_or(&seen.path);
                json!([seen.method, path, seen.body])
            })
            .collect();
        let asked = case["asked"].as_array().unwrap();
        let asked: Vec<Value> = asked
            .iter()
            .map(|one| json!([one["method"], one["path"], one["body"]]))
            .collect();
        assert_eq!(sent, asked, "{name}");
        if let Some(made) = case["published"].get("ok") {
            let done = done.map_err(|error| anyhow::anyhow!("{name}: {error}"))?;
            for key in ["nameWithOwner", "url", "sshUrl"] {
                assert_eq!(done["repository"][key], made[key], "{name}");
            }
            continue;
        }
        let detail = detail(done);
        if let Some(told) = case["published"]["refused"].as_str() {
            assert_eq!(detail, told, "{name}");
        }
        let open = case["status"] == 500 || case.get("text").is_some();
        assert_eq!(
            detail.contains("may already have been made"),
            open,
            "{name}: {detail}"
        );
    }
    Ok(())
}

/// A repository Bitbucket made is pushed to.
#[tokio::test]
async fn a_new_bitbucket_repository_is_pushed_to() -> anyhow::Result<()> {
    let fake = Fake::start().await?;
    let home = fake.dir.path().join("pushed");
    std::fs::create_dir_all(&home)?;
    with_gt(&fake, &home)?;
    let bare = to_push(&home)?;
    let env = std::collections::HashMap::from([
        (
            "T3CODE_BITBUCKET_API_BASE_URL".to_owned(),
            format!("{}/2.0", fake.base),
        ),
        (
            "T3CODE_BITBUCKET_ACCESS_TOKEN".to_owned(),
            "invented".to_owned(),
        ),
    ]);
    let repositories = Repositories::new(
        driver(&home, &home),
        fake.github(),
        home.clone(),
        home.clone(),
        None,
    )
    .with_hosts(env, Arc::new(NoSettings));
    let made = json!({ "full_name": "acme/made", "links": {
        "html": { "href": bare },
        "clone": [{ "name": "https", "href": bare }, { "name": "ssh", "href": bare }],
    } });
    fake.server.queue(Answer {
        status: 200,
        headers: Vec::new(),
        body: made.to_string(),
    });
    let input = json!({
        "cwd": home.join("app"),
        "provider": "bitbucket",
        "repository": "acme/made",
        "visibility": "private",
    });

    let done = repositories.publish(&input).await;

    let done = done.map_err(|error| anyhow::anyhow!("{error}"))?;
    assert_eq!(done["status"], "pushed", "{done}");
    assert!(!lines(&bare, &["for-each-ref"]).is_empty());
    Ok(())
}

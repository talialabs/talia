//! Cloning against what upstream's server answered (`record.sh clone`), and the
//! lookup of a GitHub repository against a local server in GitHub's place.

use std::ffi::OsString;
use std::sync::Arc;

use serde_json::{Value, json};
use talia_git::{GitDriver, GitSettings};
use talia_prims::{SystemClock, SystemRandom, Uuids};
use talia_pull_requests::Repositories;

use crate::branch::{git, git_driver};
use crate::fake::{Answer, Chosen, Fake};

fn repositories(fake: &Fake) -> Repositories {
    let home = fake.dir.path().to_owned();
    Repositories::new(git_driver(&home), fake.github(), home.clone(), home, None)
}

#[tokio::test]
async fn a_clone_is_made_and_refused_as_upstream_does() -> anyhow::Result<()> {
    let recorded: Vec<Value> =
        serde_json::from_str(include_str!("../upstream/expected/clone.json"))?;
    let fake = Fake::start().await?;
    let repositories = repositories(&fake);
    let dir = fake.dir.path().join("cases");
    std::fs::create_dir_all(dir.join("full"))?;
    std::fs::write(dir.join("full/kept"), "x\n")?;
    std::fs::write(dir.join("file"), "x\n")?;
    let source = dir.join("source");
    std::fs::create_dir(&source)?;
    git(&source, &["init", "-q", "--bare"]);
    let text = dir.to_string_lossy().into_owned();
    for case in recorded {
        let name = case["name"].as_str().unwrap();
        let fill = |value: &Value| {
            serde_json::from_str::<Value>(&value.to_string().replace("{dir}", &text))
        };
        let input = fill(&case["input"])?;
        let answer = match case["method"].as_str() {
            Some("clone") => repositories.clone_repository(&input).await,
            _ => repositories.lookup(&input).await,
        };
        let answer = match answer {
            Ok(done) => json!({ "ok": done }),
            Err(error) => json!({ "error": error }),
        };
        assert_eq!(answer, fill(&case["answer"])?, "{name}");
    }
    assert!(dir.join("made/here/.git").is_dir());
    Ok(())
}

#[tokio::test]
async fn a_github_repository_is_looked_up_by_name() -> anyhow::Result<()> {
    let fake = Fake::start().await?;
    let repositories = repositories(&fake);
    let found = json!({
        "full_name": "Acme/Widget",
        "html_url": "https://github.com/Acme/Widget",
        "ssh_url": "git@github.com:Acme/Widget.git",
    });
    let expected = json!({
        "provider": "github",
        "nameWithOwner": "Acme/Widget",
        "url": "https://github.com/Acme/Widget",
        "sshUrl": "git@github.com:Acme/Widget.git",
    });
    let asked = |repository: &str| json!({ "provider": "github", "repository": repository });
    let paths = || {
        let seen = fake.server.take_seen();
        seen.into_iter().map(|s| s.path).collect::<Vec<_>>()
    };

    fake.server.queue(Answer::ok(&found));
    assert_eq!(
        repositories.lookup(&asked(" acme/widget ")).await,
        Ok(expected.clone())
    );
    assert_eq!(paths(), ["/repos/acme/widget"]);

    // A name of its own is one of the viewer's repositories.
    fake.server.queue(Answer::ok(&json!({ "login": "acme" })));
    fake.server.queue(Answer::ok(&found));
    assert_eq!(
        repositories.lookup(&asked("widget.git")).await,
        Ok(expected)
    );
    assert_eq!(paths(), ["/user", "/repos/acme/widget"]);

    fake.server.queue(Answer {
        status: 404,
        headers: Vec::new(),
        body: json!({ "message": "Not Found" }).to_string(),
    });
    let error = repositories.lookup(&asked("acme/gone")).await.unwrap_err();
    // The error the method is declared to answer, as upstream maps it.
    assert_eq!(error["_tag"], "SourceControlRepositoryError");
    assert_eq!(error["operation"], "lookupRepository");
    assert_eq!(
        error["detail"],
        "Repository acme/gone was not found. Check the owner and name and try again."
    );

    let error = repositories.lookup(&asked("a/b/c/d")).await.unwrap_err();
    assert_eq!(error["detail"], "Repositories are named owner/name.");
    Ok(())
}

/// Upstream reads the repository inside `withRepositoryAccount`, and whose name
/// a bare one is under before it, so as the host's own login.
#[tokio::test]
async fn a_repository_to_clone_is_looked_up_as_the_login_chosen_for_it() -> anyhow::Result<()> {
    let fake = Fake::start().await?;
    let chosen = Chosen::default();
    chosen.choose(json!({ "acme/widget": "worker", "octo/tool": "hubot" }));
    let home = fake.dir.path().to_owned();
    let github = fake.github_as(&chosen)?;
    let repositories = Repositories::new(git_driver(&home), github, home.clone(), home, None);
    fake.server.handle(|seen| {
        Some(Answer::ok(&match seen.path.as_str() {
            "/user" => json!({ "login": "octo", "id": 1 }),
            path => json!({
                "full_name": path.trim_start_matches("/repos/"),
                "html_url": "https://github.com/x/y",
                "ssh_url": "git@github.com:x/y.git",
            }),
        }))
    });
    for repository in ["acme/widget", "other/thing", "tool"] {
        let asked = json!({ "provider": "github", "repository": repository });
        let found = repositories.lookup(&asked).await;
        assert!(found.is_ok(), "{found:?}");
    }
    let seen = fake.server.take_seen();
    let asked: Vec<_> = seen.iter().map(|s| (s.login(), s.path.as_str())).collect();
    let expected = [
        ("worker", "/repos/acme/widget"),
        ("octo", "/repos/other/thing"),
        ("octo", "/user"),
        ("hubot", "/repos/octo/tool"),
    ];
    assert_eq!(asked, expected);
    Ok(())
}

/// An ssh that answers nothing: the clock is paused, so the two minutes pass at
/// once.
#[tokio::test(start_paused = true)]
async fn a_clone_that_runs_out_of_time_says_so() -> anyhow::Result<()> {
    let fake = Fake::start().await?;
    let home = fake.dir.path().to_owned();
    let environment = [
        ("PATH", "/usr/bin:/bin".into()),
        ("HOME", home.clone().into_os_string()),
        ("GIT_CONFIG_NOSYSTEM", "1".into()),
        ("GIT_SSH_COMMAND", "sleep 60 #".into()),
        ("GIT_SSH_VARIANT", "simple".into()),
    ];
    let environment = environment.map(|(name, value): (&str, OsString)| (name.into(), value));
    let uuids = Uuids::new(Arc::new(SystemRandom), Arc::new(SystemClock::new()));
    let git = GitDriver::new(
        GitSettings::new(environment.into_iter().collect()),
        Arc::new(uuids),
    );
    let repositories = Repositories::new(git, fake.github(), home.clone(), home.clone(), None);
    let asked = json!({
        "remoteUrl": "git@host.invalid:a/b.git",
        "destinationPath": home.join("there").to_string_lossy(),
    });
    let error = repositories.clone_repository(&asked).await.unwrap_err();
    assert_eq!(error["detail"], "The clone timed out after 2m.");
    Ok(())
}

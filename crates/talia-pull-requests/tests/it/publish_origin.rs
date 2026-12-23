//! Publishing to Cursor Origin, and whose account discovery names, against what
//! upstream asked (`record.sh publish_origin`), with an `origin` of our own and
//! a local server in the place of Cursor's API.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use talia_prims::clock::Sleep;
use talia_prims::{Clock, ManualClock};
use talia_pull_requests::{Discovery, Repositories};

use crate::branch::git;
use crate::fake::{Answer, Fake};
use crate::forgejo::program;
use crate::publish::{NoSettings, detail, driver, lines, to_push};

/// Hands out the token of the line for its turn, notes its arguments, and says
/// who is signed in.
const ORIGIN: &str = r#"#!/bin/sh
here=$(dirname "$0")
echo "$*" >> "$here/asked"
case "$*" in
  --version) echo 'origin 0.4.0' ;;
  "auth status --json") cat "$here/status" ;;
  "auth token")
    n=$(cat "$here/turn" 2>/dev/null || echo 1)
    echo $((n + 1)) > "$here/turn"
    [ -f "$here/exit" ] && { cat "$here/token-$n"; exit 1; }
    [ -f "$here/token-$n" ] || { echo 'Error: not authenticated' >&2; exit 1; }
    cat "$here/token-$n" ;;
  *) exit 9 ;;
esac
"#;

/// Stands still, but for the wait between two tries, which is over at once.
struct Tries(ManualClock, Mutex<Vec<Duration>>);

impl Clock for Tries {
    fn now_millis(&self) -> i64 {
        self.0.now_millis()
    }

    fn monotonic(&self) -> Duration {
        self.0.monotonic()
    }

    fn sleep(&self, duration: Duration) -> Sleep {
        if duration > Duration::from_secs(1) {
            return self.0.sleep(duration);
        }
        self.1.lock().unwrap().push(duration);
        Box::pin(std::future::ready(()))
    }
}

/// A folder `home/app` to publish from, and the `origin` in `home`.
struct Origin {
    home: PathBuf,
    env: HashMap<String, String>,
    clock: Arc<Tries>,
}

impl Origin {
    fn new(fake: &Fake, name: &str, tokens: &Value) -> anyhow::Result<Self> {
        let home = fake.dir.path().join(name);
        std::fs::create_dir_all(home.join("app"))?;
        git(&home.join("app"), &["init", "-q", "-b", "main"]);
        // `program` writes `gt`.
        program(&home, ORIGIN)?;
        std::fs::rename(home.join("gt"), home.join("origin"))?;
        for (turn, token) in tokens.as_array().unwrap().iter().enumerate() {
            if let Some(token) = token.as_str() {
                let file = home.join(format!("token-{}", turn + 1));
                std::fs::write(file, format!("{token}\n"))?;
            }
        }
        let path = format!("{}:/usr/bin:/bin", home.display());
        let env = HashMap::from([
            ("PATH".to_owned(), path),
            ("HOME".to_owned(), home.to_string_lossy().into_owned()),
        ]);
        let clock = Arc::new(Tries(fake.clock.clone(), Mutex::default()));
        Ok(Self { home, env, clock })
    }

    fn app(&self) -> PathBuf {
        self.home.join("app")
    }

    fn repositories(&self, fake: &Fake) -> Repositories {
        let home = &self.home;
        let github = fake.github();
        Repositories::new(driver(home, home), github, home.clone(), home.clone(), None)
            .with_clock(self.clock.clone())
            .with_hosts(self.env.clone(), Arc::new(NoSettings))
            .with_origin_api(fake.base.clone())
    }

    async fn publish(
        &self,
        fake: &Fake,
        repository: &str,
        visibility: &str,
    ) -> Result<Value, Value> {
        let input = json!({
            "cwd": self.app(),
            "provider": "cursor-origin",
            "repository": repository,
            "visibility": visibility,
        });
        self.repositories(fake).publish(&input).await
    }

    fn programs(&self) -> Vec<String> {
        let log = std::fs::read_to_string(self.home.join("asked")).unwrap_or_default();
        log.lines().map(str::to_owned).collect()
    }
}

fn queue(fake: &Fake, answers: &Value) {
    for answer in answers.as_array().unwrap() {
        let text = answer["text"].as_str().map(str::to_owned);
        fake.server.queue(Answer {
            status: u16::try_from(answer["status"].as_u64().unwrap_or(200)).unwrap(),
            headers: Vec::new(),
            body: text.unwrap_or_else(|| answer["body"].to_string()),
        });
    }
}

/// What the API was asked, as the recorder notes it.
fn sent(fake: &Fake) -> Value {
    let seen = fake.server.take_seen();
    let seen = seen.iter().map(|seen| {
        let mut asked = json!({
            "method": seen.method,
            "path": seen.path,
            "authorization": seen.header("authorization"),
        });
        if seen.body != Value::Null {
            asked["body"] = seen.body.clone();
        }
        asked
    });
    seen.collect()
}

/// What Origin is asked, with whose token, and what the reader is told.
/// Upstream words most of these failures and then shows its one sentence for
/// all of them; talia shows the words where they help.
#[tokio::test]
async fn an_origin_publish_asks_what_upstream_asks() -> anyhow::Result<()> {
    let recorded: Value =
        serde_json::from_str(include_str!("../upstream/expected/publish_origin.json"))?;
    let fake = Fake::start().await?;
    let unsure = ["the server fails", "an answer that cannot be read"];
    let worded = [
        "public",
        "too many parts",
        "a blank part",
        "no namespace",
        "a list that is none",
        "never private",
        "too many requests before it is private",
        "signed out before it is private",
    ];
    for (index, case) in recorded["publish"].as_array().unwrap().iter().enumerate() {
        let name = case["name"].as_str().unwrap();
        // No answer at all is another test's.
        if case["answers"][0]["status"] == 0 {
            continue;
        }
        let origin = Origin::new(&fake, &format!("origin-{index}"), &case["tokens"])?;
        queue(&fake, &case["answers"]);

        let done = origin
            .publish(
                &fake,
                // The server trims before the handler.
                case["repository"].as_str().unwrap().trim(),
                case["visibility"].as_str().unwrap(),
            )
            .await;

        assert_eq!(sent(&fake), case["asked"], "{name}");
        assert_eq!(json!(origin.programs()), case["programs"], "{name}");
        assert!(!fake.server.drop_queued(), "{name}");
        let patches = case["asked"].as_array().unwrap().iter();
        let patches = patches.filter(|one| one["method"] == "PATCH").count();
        let waits = origin.clock.1.lock().unwrap().len();
        if name.ends_with("third try") || name == "never private" {
            assert_eq!((patches, waits), (3, 2), "{name}");
        } else {
            assert_eq!(waits, 0, "{name}");
        }
        if let Some(made) = case["published"].get("ok") {
            let done = done.map_err(|error| anyhow::anyhow!("{name}: {error}"))?;
            assert_eq!(done["status"], "remote_added", "{name}");
            for key in ["nameWithOwner", "url", "sshUrl"] {
                assert_eq!(done["repository"][key], made[key], "{name}");
            }
            let remote = lines(&origin.app(), &["remote", "get-url", "origin"]);
            assert_eq!(json!(remote), json!([made["url"]]), "{name}");
            continue;
        }
        let detail = detail(done);
        let told = match name {
            _ if unsure.contains(&name) => "The repository may already have been made,",
            _ if worded.contains(&name) => case["published"]["detail"].as_str().unwrap(),
            _ => "The source control operation could not be completed.",
        };
        assert!(detail.contains(told), "{name}: {detail}");
        assert!(lines(&origin.app(), &["remote"]).is_empty(), "{name}");
    }
    Ok(())
}

#[tokio::test]
async fn an_origin_that_cannot_be_reached_is_said_to_be_unclear() -> anyhow::Result<()> {
    let mut fake = Fake::start().await?;
    let origin = Origin::new(&fake, "origin-lost", &json!(["one"]))?;
    // Nothing listens here once the listener is gone.
    let closed = std::net::TcpListener::bind("127.0.0.1:0")?.local_addr()?;
    fake.base = format!("http://{closed}");
    let told = detail(origin.publish(&fake, "octo/made", "private").await);
    assert!(told.contains("may already have been made"), "{told}");
    Ok(())
}

/// A 408 or an answer that names no repository leaves open whether there is one.
#[tokio::test]
async fn an_origin_answer_that_says_nothing_is_said_to_be_unclear() -> anyhow::Result<()> {
    let fake = Fake::start().await?;
    let answers = [json!({ "status": 408, "body": {} }), json!({ "body": {} })];
    for (index, answer) in answers.into_iter().enumerate() {
        let origin = Origin::new(&fake, &format!("origin-nothing-{index}"), &json!(["one"]))?;
        queue(&fake, &json!([answer]));
        let told = detail(origin.publish(&fake, "octo/made", "private").await);
        assert!(told.contains("may already have been made"), "{told}");
        assert_eq!(sent(&fake).as_array().unwrap().len(), 1);
    }
    Ok(())
}

/// Only one line from an `origin` that is content is a token.
#[tokio::test]
async fn an_origin_that_prints_no_token_sends_nothing() -> anyhow::Result<()> {
    let fake = Fake::start().await?;
    for (folder, token, fails) in [
        ("origin-lines", "invented-one\ninvented-two", false),
        ("origin-exit", "invented-one", true),
    ] {
        let origin = Origin::new(&fake, folder, &json!([token]))?;
        if fails {
            std::fs::write(origin.home.join("exit"), "")?;
        }
        let told = detail(origin.publish(&fake, "octo/made", "private").await);
        assert_eq!(told, "The source control operation could not be completed.");
        assert_eq!(sent(&fake), json!([]), "{folder}");
    }
    Ok(())
}

/// A repository that Origin says is still open to others is asked again, and
/// is not pushed to.
#[tokio::test]
async fn an_origin_repository_that_stays_open_is_not_pushed_to() -> anyhow::Result<()> {
    let fake = Fake::start().await?;
    let origin = Origin::new(&fake, "origin-open", &json!(["one"]))?;
    let bare = to_push(&origin.home)?;
    let made = json!({ "name": "made", "cloneUrl": bare, "visibility": "internal" });
    let made = json!({ "body": made });
    queue(&fake, &json!([made, made, made, made]));
    let told = detail(origin.publish(&fake, "octo/made", "private").await);
    assert!(told.contains("could not make it private"), "{told}");
    assert_eq!(sent(&fake).as_array().unwrap().len(), 4);
    assert!(lines(&bare, &["for-each-ref"]).is_empty());
    Ok(())
}

/// A client that leaves drops its request; the repository becomes private all
/// the same.
#[tokio::test]
async fn an_origin_repository_becomes_private_without_its_client() -> anyhow::Result<()> {
    let fake = Fake::start().await?;
    let origin = Origin::new(&fake, "origin-left", &json!(["one"]))?;
    let (asked, mut requests) = tokio::sync::mpsc::unbounded_channel();
    fake.server.handle(move |seen| {
        let _ = asked.send(seen.method.to_string());
        Some(Answer {
            status: 200,
            headers: Vec::new(),
            body: json!({ "name": "made" }).to_string(),
        })
    });
    tokio::select! {
        biased;
        first = requests.recv() => assert_eq!(first.as_deref(), Some("POST")),
        done = origin.publish(&fake, "octo/made", "private") => panic!("{done:?}"),
    }
    // The publish is dropped here.
    assert_eq!(requests.recv().await.as_deref(), Some("PATCH"));
    Ok(())
}

/// `.` and `..` would be another address of the API.
#[tokio::test]
async fn an_origin_publish_stays_below_its_address() -> anyhow::Result<()> {
    let fake = Fake::start().await?;
    let origin = Origin::new(&fake, "origin-dots", &json!(["one"]))?;
    for asked in ["../made", "octo/..", ".", ""] {
        let told = detail(origin.publish(&fake, asked, "private").await);
        assert!(told.contains("owner/name"), "{asked}: {told}");
    }
    assert_eq!(sent(&fake), json!([]));
    Ok(())
}

/// The token goes to the API's own address and into nothing else.
#[tokio::test]
async fn an_origin_token_goes_to_the_api_alone() -> anyhow::Result<()> {
    let fake = Fake::start().await?;
    let elsewhere = Fake::start().await?;
    let origin = Origin::new(&fake, "origin-moved", &json!(["invented-token"]))?;
    fake.server.queue(Answer {
        status: 307,
        headers: vec![("location".into(), format!("{}/x", elsewhere.base))],
        body: String::new(),
    });

    let told = detail(origin.publish(&fake, "octo/made", "private").await);

    assert!(!told.contains("invented-token"), "{told}");
    assert!(elsewhere.server.seen().is_empty());
    let config = std::fs::read_to_string(origin.app().join(".git/config"))?;
    assert!(!config.contains("invented-token"));
    assert_eq!(origin.programs(), ["auth token"]);
    Ok(())
}

#[tokio::test]
async fn a_new_origin_repository_is_pushed_to() -> anyhow::Result<()> {
    let fake = Fake::start().await?;
    let origin = Origin::new(&fake, "origin-pushed", &json!(["one"]))?;
    let bare = to_push(&origin.home)?;
    let made = json!({ "name": "made", "fullName": "octo/made", "cloneUrl": bare });
    queue(&fake, &json!([{ "body": made }, { "body": made }]));

    let done = origin.publish(&fake, "octo/made", "private").await;

    let done = done.map_err(|error| anyhow::anyhow!("{error}"))?;
    assert_eq!(done["status"], "pushed", "{done}");
    assert_eq!(lines(&bare, &["for-each-ref"]).len(), 1);
    Ok(())
}

/// Origin is pushed to over HTTPS alone, so a sign-in that git lacks is no
/// matter of SSH keys, which upstream names here.
#[tokio::test]
async fn a_push_origin_turns_down_is_not_called_ssh() -> anyhow::Result<()> {
    let fake = Fake::start().await?;
    let git_host = Fake::start().await?;
    let origin = Origin::new(&fake, "origin-refused", &json!(["one"]))?;
    to_push(&origin.home)?;
    let url = format!("{}/octo/made.git", git_host.base);
    let made = json!({ "name": "made", "fullName": "octo/made", "cloneUrl": url });
    queue(&fake, &json!([{ "body": made }, { "body": made }]));
    git_host.server.handle(|_| {
        Some(Answer {
            status: 401,
            headers: vec![("www-authenticate".into(), "Basic realm=\"x\"".into())],
            body: String::new(),
        })
    });

    let told = detail(origin.publish(&fake, "octo/made", "private").await);

    assert!(told.starts_with("Created octo/made"), "{told}");
    assert!(told.contains("Git could not authenticate"), "{told}");
    assert!(!told.contains("SSH"), "{told}");
    Ok(())
}

/// The account is named by what owns its repositories, not by an address.
#[tokio::test]
async fn an_origin_account_is_named_by_its_namespace() -> anyhow::Result<()> {
    let recorded: Value =
        serde_json::from_str(include_str!("../upstream/expected/publish_origin.json"))?;
    let fake = Fake::start().await?;
    for (index, case) in recorded["accounts"].as_array().unwrap().iter().enumerate() {
        let name = case["name"].as_str().unwrap();
        let origin = Origin::new(&fake, &format!("account-{index}"), &case["tokens"])?;
        std::fs::write(origin.home.join("status"), case["status"].as_str().unwrap())?;
        queue(&fake, &case["answers"]);
        // Its own folder alone: this machine's tools must not run.
        for tool in ["cat", "dirname"] {
            std::os::unix::fs::symlink(format!("/usr/bin/{tool}"), origin.home.join(tool))?;
        }
        let home = origin.home.as_os_str().to_owned();
        let env = vec![("PATH".into(), home.clone()), ("HOME".into(), home)];
        let discovery = Discovery::new(
            fake.github(),
            Arc::new(NoSettings),
            env,
            origin.home.clone(),
            origin.clock.clone(),
        )
        .with_origin_api(fake.base.clone());

        let listed = discovery.discover().await;

        let rows = listed["sourceControlProviders"].as_array().unwrap();
        let row = rows.iter().find(|row| row["kind"] == "cursor-origin");
        let auth = &row.unwrap()["auth"];
        assert_eq!(auth["status"], case["auth"]["status"], "{name}");
        for key in ["account", "host", "detail"] {
            assert_eq!(auth[key]["value"], case["auth"][key], "{name}: {key}");
        }
        assert_eq!(sent(&fake), case["asked"], "{name}");
    }
    Ok(())
}

/// Add project: where a repository on Origin is cloned from, by its name or an
/// address of it, and what the reader is told where that fails.
#[tokio::test]
async fn an_origin_repository_is_looked_up_to_be_cloned() -> anyhow::Result<()> {
    let fake = Fake::start().await?;
    let origin = Origin::new(
        &fake,
        "origin-lookup",
        &json!(["one", "two", "three", "four"]),
    )?;
    let repositories = origin.repositories(&fake);
    let asked = |repository: &str| json!({ "provider": "cursor-origin", "repository": repository, "cwd": origin.app() });
    let paths = || {
        let seen = fake.server.take_seen();
        seen.into_iter()
            .map(|one| format!("{} {}", one.method, one.path))
            .collect::<Vec<_>>()
    };
    let answered = |status: u16, body: Value| {
        fake.server.queue(Answer {
            status,
            headers: Vec::new(),
            body: body.to_string(),
        });
    };

    let url = "https://origin.cursor.com/Octo/Made.git";
    for name in [
        " octo/made ",
        "https://cursor.com/codebase/octo/made/pull/4",
    ] {
        let found = json!({ "name": "Made", "fullName": "Octo/Made", "cloneUrl": url });
        answered(200, found);
        assert_eq!(
            repositories.lookup(&asked(name)).await,
            Ok(json!({
                "provider": "cursor-origin",
                "nameWithOwner": "Octo/Made",
                "url": url,
                "sshUrl": url,
            })),
            "{name}"
        );
        assert_eq!(paths(), ["GET /v1/origin/repos/octo/made"], "{name}");
    }

    answered(404, json!({ "message": "not found" }));
    let remote = "https://origin.cursor.com/octo/none.git";
    let refused = detail(repositories.lookup(&asked(remote)).await);
    assert_eq!(
        refused,
        "Repository octo/none was not found. Check the owner and name and try again."
    );
    assert_eq!(paths(), ["GET /v1/origin/repos/octo/none"]);

    answered(403, json!({ "message": "forbidden" }));
    let refused = detail(repositories.lookup(&asked("octo/theirs")).await);
    assert_eq!(
        refused,
        "Your Cursor account does not have access to octo/theirs on Origin. Ask the repository \
         owner for access and try again."
    );
    paths();

    for name in ["made", "octo/made/more", "https://github.com/octo/made"] {
        let refused = detail(repositories.lookup(&asked(name)).await);
        assert_eq!(
            refused, "Specify an Origin repository as owner/name or a Cursor Origin URL.",
            "{name}"
        );
    }
    assert!(paths().is_empty());

    // Signed out: there is no token to ask with.
    let origin = Origin::new(&fake, "origin-signed-out", &json!([]))?;
    let input = json!({
        "provider": "cursor-origin", "repository": "octo/made", "cwd": origin.app(),
    });
    let refused = detail(origin.repositories(&fake).lookup(&input).await);
    assert_eq!(
        refused,
        "The source control operation could not be completed."
    );
    assert!(paths().is_empty());
    Ok(())
}

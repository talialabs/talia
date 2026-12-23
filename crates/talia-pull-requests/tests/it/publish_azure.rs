//! Publishing to Azure DevOps against what upstream asked `az` (`record.sh
//! publish_azure`), with an `az` of our own that notes what it is asked.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{Value, json};
use talia_pull_requests::Repositories;

use crate::branch::git;
use crate::fake::Fake;
use crate::forgejo::program;
use crate::publish::{NoSettings, detail, driver, lines, to_push};

/// Notes its arguments, one a line, and standard input where an argument reads
/// it, then gives the next answer.
const AZ: &str = r#"#!/bin/sh
here=$(dirname "$0")
{
  printf '%s\n' "$@"
  case "$*" in *@-*) printf '<<'; cat; echo;; esac
  echo ----
} >> "$here/asked"
n=$(cat "$here/turn" 2>/dev/null || echo 0)
echo $((n + 1)) > "$here/turn"
cat "$here/out-$n"
cat "$here/err-$n" >&2
exit "$(cat "$here/code-$n")"
"#;

/// A folder `home/app` to publish from, and the `az` in `home`.
struct Shop {
    home: PathBuf,
    repositories: Repositories,
}

impl Shop {
    fn new(fake: &Fake, name: &str, replies: &[Value]) -> anyhow::Result<Self> {
        let home = fake.dir.path().join(name);
        let app = home.join("app");
        std::fs::create_dir_all(&app)?;
        git(&app, &["init", "-q", "-b", "main"]);
        // `program` writes `gt`.
        program(&home, AZ)?;
        std::fs::rename(home.join("gt"), home.join("az"))?;
        for (turn, reply) in replies.iter().enumerate() {
            let text = |key: &str| reply[key].as_str().unwrap_or_default().to_owned();
            std::fs::write(home.join(format!("out-{turn}")), text("stdout"))?;
            std::fs::write(home.join(format!("err-{turn}")), text("stderr"))?;
            let code = reply["code"].as_i64().unwrap_or(0).to_string();
            std::fs::write(home.join(format!("code-{turn}")), code)?;
        }
        // Its own folder alone: a real `az` of this machine must not run.
        for tool in ["cat", "dirname"] {
            std::os::unix::fs::symlink(format!("/usr/bin/{tool}"), home.join(tool))?;
        }
        let env = HashMap::from([
            ("PATH".to_owned(), home.to_string_lossy().into_owned()),
            ("HOME".to_owned(), home.to_string_lossy().into_owned()),
        ]);
        let repositories = Repositories::new(
            driver(&home, &home),
            fake.github(),
            home.clone(),
            home.clone(),
            None,
        );
        Ok(Self {
            repositories: repositories.with_hosts(env, Arc::new(NoSettings)),
            home,
        })
    }

    fn app(&self) -> PathBuf {
        self.home.join("app")
    }

    async fn publish(&self, repository: &str, visibility: &str) -> Result<Value, Value> {
        let input = json!({
            "cwd": self.app(),
            "provider": "azure-devops",
            "repository": repository,
            "visibility": visibility,
        });
        self.repositories.publish(&input).await
    }

    /// Every run of `az`: its arguments, and what it read.
    fn asked(&self) -> Vec<Value> {
        let log = std::fs::read_to_string(self.home.join("asked")).unwrap_or_default();
        let runs = log.split_terminator("----\n");
        runs.map(|run| {
            let (args, stdin) = match run.split_once("<<") {
                Some((args, stdin)) => (args, Some(stdin.trim_end_matches('\n'))),
                None => (run, None),
            };
            let mut asked = json!({ "args": args.lines().collect::<Vec<_>>() });
            if let Some(stdin) = stdin {
                asked["stdin"] = json!(stdin);
            }
            asked
        })
        .collect()
    }
}

fn is_untouched(app: &Path) -> bool {
    lines(app, &["remote"]).is_empty()
}

/// What `az` is asked, and what the reader is told: upstream has one sentence
/// for every failure, talia says when the repository may be there and when
/// `az` knows no organization.
#[tokio::test]
async fn an_azure_publish_asks_what_upstream_asks() -> anyhow::Result<()> {
    let recorded: Vec<Value> =
        serde_json::from_str(include_str!("../upstream/expected/publish_azure.json"))?;
    let fake = Fake::start().await?;
    let unsure = [
        "the server fails",
        "the server says that it failed",
        "the connection is lost",
        "an answer that cannot be read",
        "an answer without addresses",
    ];
    let placeless = ["no organization is known", "no project is known"];
    for (index, case) in recorded.iter().enumerate() {
        let name = case["name"].as_str().unwrap();
        let replies = case["replies"].as_array().unwrap();
        let shop = Shop::new(&fake, &format!("azure-{index}"), replies)?;
        let app = shop.app();
        for remote in case["remotes"].as_array().unwrap() {
            let [name, url] = [&remote[0], &remote[1]].map(|text| text.as_str().unwrap());
            git(&app, &["remote", "add", name, url]);
        }
        let before = lines(&app, &["remote", "-v"]);

        let done = shop
            .publish(
                // The server trims before the handler.
                case["repository"].as_str().unwrap().trim(),
                case["visibility"].as_str().unwrap(),
            )
            .await;

        assert_eq!(json!(shop.asked()), case["asked"], "{name}");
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
        let told = match name {
            _ if unsure.contains(&name) => "The repository may already have been made;",
            _ if placeless.contains(&name) => "Azure CLI does not know which organization",
            _ => "The source control operation could not be completed.",
        };
        assert!(detail.contains(told), "{name}: {detail}");
        assert_eq!(lines(&app, &["remote", "-v"]), before, "{name}");
    }
    Ok(())
}

/// What names no place in Azure DevOps is not sent to one upstream would pick,
/// and no part of it, which can be a password, becomes an argument.
#[tokio::test]
async fn an_azure_publish_to_no_clear_place_asks_nothing() -> anyhow::Result<()> {
    let fake = Fake::start().await?;
    let shop = Shop::new(&fake, "azure-nowhere", &[])?;
    for asked in [
        "acme/Shop/made",
        "https://dev.azure.com/acme/made",
        "https://octo:hunter2@elsewhere.example.test/made",
        "octo:hunter2@elsewhere.example.test/made",
        "https://dev.azure.com/acme/Shop/_git/made?token=hunter2",
    ] {
        let told = detail(shop.publish(asked, "private").await);
        assert!(told.contains("project/repository"), "{asked}: {told}");
        assert!(!told.contains("hunter2"), "{told}");
    }
    assert_eq!(shop.asked(), [] as [Value; 0]);
    assert!(is_untouched(&shop.app()));

    // `publishHost` is GitLab's alone: the dialog knows this one by itself.
    let input = json!({ "cwd": shop.app(), "provider": "azure-devops" });
    let host = shop.repositories.publish_host(&input).await;
    assert_eq!(host, json!({ "host": null }));
    Ok(())
}

#[tokio::test]
async fn a_new_azure_repository_is_pushed_to() -> anyhow::Result<()> {
    let fake = Fake::start().await?;
    let bare = fake.dir.path().join("azure-pushed/made.git");
    let made = json!({
        "name": "made",
        "project": { "name": "Shop" },
        "webUrl": bare,
        "remoteUrl": bare,
        "sshUrl": bare,
    });
    let reply = json!({ "stdout": made.to_string() });
    let shop = Shop::new(&fake, "azure-pushed", &[reply])?;
    assert_eq!(to_push(&shop.home)?, bare);

    let done = shop.publish("Shop/made", "private").await;

    let done = done.map_err(|error| anyhow::anyhow!("{error}"))?;
    assert_eq!(done["status"], "pushed", "{done}");
    assert_eq!(done["repository"]["nameWithOwner"], "Shop/made");
    assert_eq!(lines(&bare, &["for-each-ref"]).len(), 1);
    Ok(())
}

/// `az` takes no visibility, so what is asked to be private is not pushed to
/// where everyone sees it.
#[tokio::test]
async fn a_private_publish_into_a_public_azure_project_is_not_pushed() -> anyhow::Result<()> {
    let fake = Fake::start().await?;
    for (visibility, pushed) in [("private", false), ("public", true)] {
        let folder = format!("azure-open-{visibility}");
        let bare = fake.dir.path().join(&folder).join("made.git");
        let made = json!({
            "name": "made",
            "project": { "name": "Shop", "visibility": "public" },
            "webUrl": bare,
            "remoteUrl": bare,
            "sshUrl": bare,
        });
        let reply = json!({ "stdout": made.to_string() });
        let shop = Shop::new(&fake, &folder, &[reply])?;
        to_push(&shop.home)?;

        let done = shop.publish("Shop/made", visibility).await;

        assert_eq!(lines(&bare, &["for-each-ref"]).len(), usize::from(pushed));
        if pushed {
            assert_eq!(done.unwrap()["status"], "pushed");
            continue;
        }
        let told = detail(done);
        assert!(
            told.starts_with("Created Shop/made, but its project"),
            "{told}"
        );
        assert!(told.contains("Nothing was pushed."), "{told}");
        let add = format!("`git remote add origin {}`", bare.display());
        assert!(told.contains(&add), "{told}");
        assert!(is_untouched(&shop.app()));
    }
    Ok(())
}

/// Which failures say that nothing was made.
#[tokio::test]
async fn a_failed_az_is_sorted_by_whether_it_asked() -> anyhow::Result<()> {
    let fake = Fake::start().await?;
    let refused = "The source control operation could not be completed.";
    let unsure = "The repository may already have been made;";
    let failed = |stderr: &str| json!({ "stderr": stderr, "code": 1 });
    let much = json!({ "stdout": "x".repeat(9 * 1024 * 1024) });
    let cases = [
        (
            failed("ERROR: TF30063: You are not allowed to access x."),
            refused,
        ),
        (
            failed("ERROR: TF246018: The database operation exceeded the timeout limit."),
            unsure,
        ),
        (failed("ERROR: VS403000: The request timed out."), unsure),
        (much, unsure),
    ];
    for (index, (reply, told)) in cases.into_iter().enumerate() {
        let shop = Shop::new(&fake, &format!("azure-sorted-{index}"), &[reply])?;
        let detail = detail(shop.publish("Shop/made", "private").await);
        assert!(detail.contains(told), "{index}: {detail}");
        assert!(is_untouched(&shop.app()), "{index}");
    }

    let shop = Shop::new(&fake, "azure-unstarted", &[])?;
    let plain = std::os::unix::fs::PermissionsExt::from_mode(0o644);
    std::fs::set_permissions(shop.home.join("az"), plain)?;
    let told = detail(shop.publish("Shop/made", "private").await);
    assert_eq!(told, refused);
    Ok(())
}

/// A project's id goes into the next command: only one that is a UUID.
#[tokio::test]
async fn an_azure_project_id_that_is_none_goes_nowhere() -> anyhow::Result<()> {
    let fake = Fake::start().await?;
    let reply = json!({ "stdout": json!({ "id": "@file" }).to_string() });
    let shop = Shop::new(&fake, "azure-id", &[reply])?;
    let told = detail(shop.publish("@Shop/@made", "private").await);
    assert_eq!(told, "The source control operation could not be completed.");
    let asked = shop.asked();
    assert_eq!(asked.len(), 1, "{asked:?}");
    assert_eq!(asked[0]["args"][1], "project");
    Ok(())
}

#[tokio::test]
async fn an_azure_publish_without_az_makes_nothing() -> anyhow::Result<()> {
    let fake = Fake::start().await?;
    let shop = Shop::new(&fake, "azure-missing", &[])?;
    std::fs::remove_file(shop.home.join("az"))?;
    let told = detail(shop.publish("Shop/made", "private").await);
    assert_eq!(told, "The source control operation could not be completed.");
    assert!(is_untouched(&shop.app()));
    Ok(())
}

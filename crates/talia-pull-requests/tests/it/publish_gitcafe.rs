//! `GitCafe` in discovery and in publishing, against what upstream ran and
//! asked (`upstream/gitcafe_publish.mjs`). `cafe` is a script of the test's own
//! and the requests are answered here; no host is reached.

use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_pull_requests::{
    Api, Call, Discovery, Failure, Http, HttpRequest, HttpResponse, LoginSettings, Logins, Output,
    Tools, Unreachable,
};

use talia_pull_requests::github::HostSettings;

use crate::fake::Fake;
use crate::forgejo::program;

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

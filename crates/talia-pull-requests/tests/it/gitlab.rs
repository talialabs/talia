//! Merge requests of a checkout on GitLab, over a scripted `glab`.

use std::collections::HashMap;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{Value, json};
use talia_git::{GitDriver, GitSettings};
use talia_kernel::PullRequestCreation as _;
use talia_prims::{SystemClock, SystemRandom, Uuids};
use talia_pull_requests::BranchLookup;

use crate::fake::Fake;

/// Writes what it was run with, and lists one merge request once one was
/// opened. A fork's merge request names its project only by id.
const GLAB: &str = r#"#!/bin/sh
here=$(dirname "$0")
{ echo "$*"; echo "token=${GITLAB_TOKEN:-none}"; } >> "$here/glab-calls"
case "$*" in
  "mr list"*)
    if [ -f "$here/opened" ]; then cat "$here/listed"; else echo '[]'; fi ;;
  "api projects/:fullpath") echo '{"id":7,"path":"app","default_branch":"trunk"}' ;;
  "api --method POST"*)
    cat > "$here/description"; touch "$here/opened"; echo '{}' ;;
  *) echo "no such command" >&2; exit 1 ;;
esac
"#;

fn driver(env: &HashMap<String, String>) -> GitDriver {
    let settings = GitSettings::new(
        env.iter()
            .map(|(name, value)| (name.into(), value.into()))
            .collect(),
    );
    let uuids = Uuids::new(Arc::new(SystemRandom), Arc::new(SystemClock::new()));
    GitDriver::new(settings, Arc::new(uuids))
}

fn git(folder: &Path, args: &[&str]) {
    let done = std::process::Command::new("git")
        .args(args)
        .current_dir(folder)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_AUTHOR_NAME", "A")
        .env("GIT_AUTHOR_EMAIL", "a@example.test")
        .env("GIT_COMMITTER_NAME", "A")
        .env("GIT_COMMITTER_EMAIL", "a@example.test")
        .output()
        .unwrap();
    assert!(done.status.success(), "{args:?}: {done:?}");
}

struct Checkout {
    fake: Fake,
    folder: PathBuf,
    lookup: BranchLookup,
}

async fn checkout(remote: &str, token: Option<&str>) -> anyhow::Result<Checkout> {
    let fake = Fake::start().await?;
    let home = fake.dir.path().to_owned();
    let glab = home.join("glab");
    std::fs::write(&glab, GLAB)?;
    std::fs::set_permissions(&glab, std::fs::Permissions::from_mode(0o755))?;
    let folder = home.join("app");
    std::fs::create_dir(&folder)?;
    git(&folder, &["init", "-q", "-b", "feature"]);
    git(&folder, &["commit", "-q", "--allow-empty", "-m", "one"]);
    git(&folder, &["remote", "add", "origin", remote]);
    let mut env = HashMap::from([
        (
            "PATH".to_owned(),
            format!("{}:/usr/bin:/bin", home.display()),
        ),
        ("HOME".to_owned(), home.to_string_lossy().into_owned()),
        ("GIT_CONFIG_GLOBAL".to_owned(), "/dev/null".to_owned()),
    ]);
    if let Some(token) = token {
        env.insert("GITLAB_TOKEN".to_owned(), token.to_owned());
    }
    let lookup = BranchLookup::new(driver(&env), fake.github(), env);
    Ok(Checkout {
        fake,
        folder,
        lookup,
    })
}

fn calls(checkout: &Checkout) -> Vec<String> {
    let calls = checkout.fake.dir.path().join("glab-calls");
    let text = std::fs::read_to_string(calls).unwrap_or_default();
    text.lines().map(str::to_owned).collect()
}

fn listed(source_project_id: i64) -> Value {
    json!([{
        "iid": 4,
        "title": "Say more",
        "web_url": "https://gitlab.com/group/app/-/merge_requests/4",
        "source_branch": "feature",
        "target_branch": "trunk",
        "state": "opened",
        "draft": true,
        "source_project_id": source_project_id,
        "target_project_id": 7
    }])
}

#[tokio::test]
async fn a_merge_request_is_opened_and_then_found() -> anyhow::Result<()> {
    let checkout = checkout("git@gitlab.com:group/app.git", Some("not-a-real-token")).await?;
    let home = checkout.fake.dir.path();
    std::fs::write(home.join("listed"), listed(7).to_string())?;
    let cwd = checkout.folder.to_string_lossy().into_owned();
    let lookup = &checkout.lookup;

    let base = lookup.default_branch(&cwd).await.unwrap();
    assert_eq!(base.as_deref(), Some("trunk"));
    let head = lookup.published_head(&cwd, "feature", None, None).await;
    let none = lookup.open_pull_request(&cwd, &head, None).await.unwrap();
    assert_eq!(none, None);
    lookup
        .create_pull_request(&cwd, &head, "trunk", "Say more", "Why.\n")
        .await
        .unwrap();
    let found = lookup.open_pull_request(&cwd, &head, Some("trunk")).await;
    let found = found.unwrap().expect("the merge request");
    assert_eq!(found.number, 4);
    assert_eq!(found.url, "https://gitlab.com/group/app/-/merge_requests/4");
    assert!(found.draft);
    assert_eq!(std::fs::read_to_string(home.join("description"))?, "Why.\n");

    let calls = calls(&checkout);
    let posted = "api --method POST projects/:fullpath/merge_requests --raw-field \
                  source_branch=feature --raw-field target_branch=trunk --raw-field \
                  title=Say more --field description=@-";
    assert!(calls.iter().any(|call| call == posted), "{calls:#?}");
    // The token is `gitlab.com`'s, and so is the checkout.
    assert!(calls.contains(&"token=not-a-real-token".to_owned()));
    Ok(())
}

#[tokio::test]
async fn a_token_does_not_reach_another_host() -> anyhow::Result<()> {
    let checkout = checkout(
        "git@gitlab.example.com:group/app.git",
        Some("not-a-real-token"),
    )
    .await?;
    let cwd = checkout.folder.to_string_lossy().into_owned();
    checkout.lookup.default_branch(&cwd).await.unwrap();
    // An empty token, so `glab` uses that host's own login.
    assert_eq!(calls(&checkout), ["api projects/:fullpath", "token=none"]);
    Ok(())
}

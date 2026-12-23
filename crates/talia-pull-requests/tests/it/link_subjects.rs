//! Linked pull requests and issues against upstream's providers
//! (`tests/upstream/link-subjects.mjs`): what is read at all, what GitHub and
//! `glab` are asked, and what is taken out of the answer.

use std::collections::HashMap;
use std::os::unix::fs::PermissionsExt as _;
use std::sync::Arc;

use serde_json::{Value, json};
use talia_git::{GitDriver, GitSettings};
use talia_kernel::LinkSubjects as _;
use talia_prims::{SystemClock, SystemRandom, Uuids};
use talia_pull_requests::LinkReader;

use crate::fake::{Answer, Fake};

/// Notes its arguments and prints the file `answer`, if there is one.
const GLAB: &str = r#"#!/bin/sh
here=$(dirname "$0")
for argument in "$@"; do printf '%s\n' "$argument"; done >> "$here/glab-calls"
echo "token=${GITLAB_TOKEN:-none}" >> "$here/token"
[ -f "$here/answer" ] || { echo "404 Not Found" >&2; exit 1; }
cat "$here/answer"
"#;

#[tokio::test]
async fn linked_items_are_read_as_upstream_reads_them() -> anyhow::Result<()> {
    let cases: Vec<Value> =
        serde_json::from_str(include_str!("../upstream/expected/link-subjects.json"))?;
    let fake = Fake::start().await?;
    let dir = fake.dir.path().to_owned();
    let glab = dir.join("glab");
    std::fs::write(&glab, GLAB)?;
    std::fs::set_permissions(&glab, std::fs::Permissions::from_mode(0o755))?;
    let env = HashMap::from([
        (
            "PATH".to_owned(),
            format!("{}:/usr/bin:/bin", dir.display()),
        ),
        ("HOME".to_owned(), dir.display().to_string()),
        // Of another GitLab: it must not reach gitlab.com.
        ("GITLAB_HOST".to_owned(), "gitlab.acme.test".to_owned()),
        ("GITLAB_TOKEN".to_owned(), "secret".to_owned()),
    ]);
    let settings = GitSettings::new(
        env.iter()
            .map(|(name, value)| (name.into(), value.into()))
            .collect(),
    );
    let uuids = Uuids::new(Arc::new(SystemRandom), Arc::new(SystemClock::new()));
    let git = GitDriver::new(settings, Arc::new(uuids));
    let reader = LinkReader::new(fake.github(), env, git, Arc::new(SystemClock::new()));
    let cwd = dir.display().to_string();

    for case in &cases {
        let url = case["url"].as_str().unwrap();
        assert_eq!(json!(reader.reads(url)), case["reads"], "{url}");
        let (calls, file) = (dir.join("glab-calls"), dir.join("answer"));
        let _ = std::fs::remove_file(&calls);
        let _ = std::fs::remove_file(&file);
        let _ = std::fs::remove_file(dir.join("token"));
        fake.server.take_seen();
        fake.server.drop_queued();
        if let Some(answer) = case["answer"].as_str() {
            std::fs::write(&file, answer)?;
            fake.server.queue(Answer {
                status: 200,
                headers: Vec::new(),
                body: answer.to_owned(),
            });
        }

        let subject = reader.subject(&cwd, url).await;
        let subject = subject.map(|it| json!({ "title": it.title, "body": it.body }));
        assert_eq!(json!(subject), case["subject"], "{url}");

        let asked = &case["asked"];
        let seen: Vec<String> = fake
            .server
            .take_seen()
            .into_iter()
            .map(|s| s.path)
            .collect();
        match asked["rest"]["path"].as_str() {
            Some(path) => assert_eq!(seen, [format!("/{path}")], "{url}"),
            None => assert_eq!(seen, Vec::<String>::new(), "{url}"),
        }
        let said = std::fs::read_to_string(&calls).unwrap_or_default();
        let said: Vec<&str> = said.lines().collect();
        assert_eq!(
            json!(said),
            asked.get("args").cloned().unwrap_or(json!([])),
            "{url}"
        );
        if !said.is_empty() {
            let token = std::fs::read_to_string(dir.join("token"))?;
            assert_eq!(token, "token=none\n", "{url}");
        }
    }
    Ok(())
}

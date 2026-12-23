//! What the pull request or issue a message links says (`resolveLink` of the
//! GitHub and GitLab providers), for the thread's title.
//!
//! The address is out of a message, which anybody may have written, so only
//! the two public hosts are asked: no login goes to a host a message names.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use regex::Regex;
use serde_json::Value;
use talia_git::GitDriver;
use talia_kernel::{LinkSubject, LinkSubjects};
use talia_prims::Clock;
use talia_prims::js::encode_uri_component;
use url::Url;

use crate::github::{Context, GitHub, RestRequest};
use crate::gitlab::Glab;

const GITHUB_MAX_BYTES: usize = 1_000_000;
const GITLAB_MAX_BYTES: usize = 32_000;

#[allow(clippy::expect_used)]
fn regex(source: &str) -> Regex {
    Regex::new(source).expect("a pattern")
}

static GITHUB: LazyLock<Regex> = LazyLock::new(|| {
    regex(r"^/([A-Za-z0-9_.-]+)/([A-Za-z0-9_.-]+)/(?:pull|issues)/([1-9][0-9]*)(?:/.*)?$")
});
static GITLAB: LazyLock<Regex> =
    LazyLock::new(|| regex(r"^/(.+)/-/(merge_requests|issues)/([1-9][0-9]*)(?:/.*)?$"));

/// What an address names.
#[derive(Debug, PartialEq, Eq)]
enum Target {
    GitHub { repository: String, path: String },
    GitLab { path: String },
}

fn target(url: &str) -> Option<Target> {
    let url = Url::parse(url).ok()?;
    let plain = url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none_or(str::is_empty)
        && url.port().is_none();
    if !plain {
        return None;
    }
    match url.host_str()? {
        "github.com" => {
            let found = GITHUB.captures(url.path())?;
            let repository = format!("{}/{}", &found[1], &found[2]);
            let path = format!("repos/{repository}/issues/{}", &found[3]);
            Some(Target::GitHub { repository, path })
        }
        "gitlab.com" => {
            let found = GITLAB.captures(url.path())?;
            let project = encode_uri_component(&found[1]).ok()?;
            let path = format!("projects/{project}/{}/{}", &found[2], &found[3]);
            Some(Target::GitLab { path })
        }
        _ => None,
    }
}

/// The subject of an answer: a title, and under `body_key` a body that may be
/// null. `required` says whether the key itself must be there.
fn subject_of(answer: &str, body_key: &str, required: bool) -> Option<LinkSubject> {
    let answer: Value = serde_json::from_str(answer).ok()?;
    let title = answer.get("title")?.as_str()?.to_owned();
    let body = match answer.get(body_key) {
        Some(Value::String(body)) => Some(body.clone()),
        Some(Value::Null) => None,
        None if !required => None,
        _ => return None,
    };
    Some(LinkSubject { title, body })
}

/// Reads linked pull requests and issues with the server's GitHub client and
/// its own `glab`.
pub struct LinkReader {
    github: GitHub,
    glab: Glab,
}

impl LinkReader {
    /// `env` is what `glab` runs with.
    #[must_use]
    pub fn new(
        github: GitHub,
        env: HashMap<String, String>,
        git: GitDriver,
        clock: Arc<dyn Clock>,
    ) -> Self {
        let glab = Glab::new(env, git, clock);
        Self { github, glab }
    }
}

#[async_trait]
impl LinkSubjects for LinkReader {
    fn reads(&self, url: &str) -> bool {
        target(url).is_some()
    }

    async fn subject(&self, cwd: &str, url: &str) -> Option<LinkSubject> {
        match target(url)? {
            Target::GitHub { repository, path } => {
                let context = Context::new("github.com", "resolveLink").repository(&repository);
                let mut request = RestRequest::get(path);
                request.max_bytes = Some(GITHUB_MAX_BYTES);
                let response = self.github.rest(&context, request).await.ok()?;
                if response.truncated {
                    return None;
                }
                subject_of(&response.body, "body", false)
            }
            Target::GitLab { path } => {
                let answer = self.glab.linked(cwd, "gitlab.com", &path).await?;
                (answer.len() <= GITLAB_MAX_BYTES).then_some(())?;
                subject_of(&answer, "description", true)
            }
        }
    }
}

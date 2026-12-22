//! What the server's forge account did and can reach: `sourceControl.starred`,
//! `star` and `appAccess` (upstream `SourceControlSignIn.ts` and the GitHub
//! driver).

use hyper::Method;
use serde_json::Value;

use crate::clone::Repositories;
use crate::github::{Context, RestRequest};
use crate::remote;

/// Upstream's own repository, which the web app asks a star for. It is answered
/// as starred, so that talia's users are not asked.
const UPSTREAM: &str = "pingdotgg/t3code";

/// The path of a repository among the account's stars; `None` for what names no
/// repository. `.` and `..` would lead the URL out of it.
fn starred_path(repository: &str) -> Option<String> {
    let segments: Vec<&str> = repository.split('/').collect();
    let named = |segment: &&str| !["", ".", ".."].contains(segment);
    (segments.len() == 2 && segments.iter().all(named)).then(|| {
        let segments = segments.into_iter().map(remote::encode_component);
        format!("user/starred/{}", segments.collect::<Vec<_>>().join("/"))
    })
}

impl Repositories {
    /// `starred`: whether the account starred the repository. `false` also when
    /// the forge cannot say.
    pub async fn starred(&self, input: &Value) -> bool {
        if input["repository"]
            .as_str()
            .is_some_and(|name| name.eq_ignore_ascii_case(UPSTREAM))
        {
            return true;
        }
        self.star_request(input, Method::GET, "isRepositoryStarred")
            .await
    }

    /// `star`. `false` when the forge refused or cannot star.
    pub async fn star(&self, input: &Value) -> bool {
        self.star_request(input, Method::PUT, "starRepository")
            .await
    }

    /// Only 204 means starred.
    async fn star_request(&self, input: &Value, method: Method, operation: &str) -> bool {
        let host = input["host"].as_str().unwrap_or_default();
        let path = input["repository"].as_str().and_then(starred_path);
        let (Some("github"), Some(path)) = (input["provider"].as_str(), path) else {
            return false;
        };
        let context = Context::new(host, operation);
        let answer = self
            .github
            .rest(&context, RestRequest::new(method, path))
            .await;
        answer.is_ok_and(|answer| answer.status == 204)
    }
}

#[cfg(test)]
mod tests {
    use super::starred_path;

    #[test]
    fn only_a_repository_has_a_place_among_the_stars() {
        assert_eq!(
            starred_path("a/b c").as_deref(),
            Some("user/starred/a/b%20c")
        );
        for named in ["a", "a/b/c", "../x", "a/..", "a/", "/b"] {
            assert_eq!(starred_path(named), None, "{named}");
        }
    }
}

//! Uploads of a private GitLab project (`gitLabMedia.ts` and
//! `gitLabMediaFetch.ts`): read through the API with the login `glab` holds
//! for the upload's host.
//!
//! The address comes from text anyone can write. So only a host `glab` is
//! signed in to, or gitlab.com, is asked; the token goes to the origin of the
//! upload over https and to nothing a redirect leads to elsewhere.

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use regex::Regex;
use talia_kernel::{Cause, HostMediaAnswer, HostMediaRequest, HostMediaUrl};
use url::{Position, Url};

use super::{Fetcher, pattern, percent_decoded};
use crate::remote::encode_component;

const PUBLIC_HOST: &str = "gitlab.com";

static UPLOAD: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r"(?i)^/(?:-/project/([0-9]+)|((?:[0-9a-z_.-]+/)*[0-9a-z_.-]+))/uploads/([0-9a-f]{32})/([^/]+)$",
    )
});

/// The login `glab` keeps for a host.
#[async_trait]
pub(crate) trait Logins: Send + Sync {
    /// `None` when `glab` holds no login for `host` (`name[:port]`).
    async fn token(&self, host: &str) -> Option<Arc<str>>;
    /// Drops a token the host refused.
    async fn forget(&self, host: &str);
}

/// A project's upload, `/uploads/<secret>/<name>` below it.
struct Upload {
    origin: String,
    /// The API route that serves it to any member of the project (GitLab
    /// 17.4).
    api: String,
    segment: String,
}

fn upload(url: &Url) -> Option<Upload> {
    if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some() {
        return None;
    }
    let found = UPLOAD.captures(url.path())?;
    // `-` separates a project's path from its routes.
    if found
        .get(2)
        .is_some_and(|path| path.as_str().split('/').any(|segment| segment == "-"))
    {
        return None;
    }
    let project = found.get(1).or_else(|| found.get(2))?.as_str();
    let origin = url.origin().ascii_serialization();
    Some(Upload {
        api: format!(
            "{origin}/api/v4/projects/{}/uploads/{}/{}",
            encode_component(project),
            &found[3],
            &found[4]
        ),
        segment: found[4].to_owned(),
        origin,
    })
}

/// `gitLabMediaUrl`.
pub(crate) fn media_url(url: &str) -> Option<HostMediaUrl> {
    let url = Url::parse(url).ok()?;
    let upload = upload(&url)?;
    let decoded = percent_decoded(&upload.segment).unwrap_or_else(|| upload.segment.clone());
    let name: String = decoded
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '\\' | '/'))
        .collect();
    Some(HostMediaUrl {
        fetch_url: format!("{}{}", upload.origin, url.path()),
        file_name: match name.is_empty() {
            true => "gitlab-upload".to_owned(),
            false => name,
        },
        // The secret is made for the upload: the address never names others.
        immutable: true,
    })
}

/// The `Authorization` of `target`: the token goes to the upload's own origin,
/// scheme, host and port, and nowhere else.
fn carried(login: Option<&(String, Arc<str>)>, target: &Url) -> Option<String> {
    let (origin, token) = login?;
    (target.origin().ascii_serialization() == *origin).then(|| format!("Bearer {token}"))
}

impl Fetcher {
    /// `GitLabMediaFetch`. `None` when the client is to load the address
    /// itself.
    pub(super) async fn fetch_upload(
        &self,
        logins: &dyn Logins,
        request: &HostMediaRequest,
    ) -> Result<Option<HostMediaAnswer>, Cause> {
        let Ok(url) = Url::parse(&request.url) else {
            return Ok(None);
        };
        let Some(upload) = upload(&url) else {
            return Ok(None);
        };
        let host = &url[Position::BeforeHost..Position::AfterPort];
        let token = logins.token(host).await;
        if token.is_none() && host != PUBLIC_HOST {
            return Ok(None);
        }
        let held = token.is_some();
        let login = token.map(|token| (upload.origin.clone(), token));
        let headers = &request.headers;
        let mut response = self
            .follow(&upload.api, headers, |target| {
                carried(login.as_ref(), target)
            })
            .await?;
        if held && response.as_ref().is_some_and(|answer| answer.status == 401) {
            logins.forget(host).await;
            response = self.follow(&upload.api, headers, |_| None).await?;
        }
        if response.as_ref().is_some_and(|answer| answer.status < 400) {
            return Ok(response);
        }
        // GitLab before 17.4 has no such route.
        self.follow(&request.url, headers, |_| None).await
    }
}

#[cfg(test)]
#[path = "gitlab_tests.rs"]
mod tests;

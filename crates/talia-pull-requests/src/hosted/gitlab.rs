//! GitLab, over `glab` (`GitLabCli.getRepositoryCloneUrls`).

use serde_json::Value;
use url::Url;

use super::{Hosted, Unanswered, Urls, text};
use crate::gitlab::GlabError;
use crate::remote::encode_component;

/// `parseRepositoryLookup`: a URL names the GitLab to ask and the project's
/// path on it; anything else is a path on the one `glab` picks.
fn lookup(repository: &str) -> (Option<String>, String) {
    let asked = || (None, repository.to_owned());
    let trimmed = talia_prims::js::trim(repository);
    let lower = trimmed.to_lowercase();
    if !lower.starts_with("http://") && !lower.starts_with("https://") {
        return asked();
    }
    let Ok(url) = Url::parse(trimmed) else {
        return asked();
    };
    let Ok(path) = talia_prims::js::decode_uri_component(url.path()) else {
        return asked();
    };
    // A page below the project (`/-/…`) is not part of its path.
    let path = match path.find("/-/") {
        Some(at) => &path[..at],
        None => path.strip_suffix("/-").unwrap_or(&path),
    };
    let path = path.trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let Some(host) = url.host_str().filter(|_| !path.is_empty()) else {
        return asked();
    };
    let host = match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    };
    (Some(host), path.to_owned())
}

impl Hosted {
    pub(super) async fn gitlab(&self, cwd: &str, repository: &str) -> Result<Urls, Unanswered> {
        let (host, path) = lookup(repository);
        let path = format!("projects/{}", encode_component(&path));
        let mut args = vec!["api"];
        if let Some(host) = &host {
            args.extend(["--hostname", host]);
        }
        args.push(&path);
        // A URL says which host the call is for, which the token in the
        // environment may not be for.
        let printed = self.glab.about_host(cwd, host.as_deref(), &args).await;
        let printed = printed.map_err(|error| match error {
            GlabError::NotFound => Unanswered::not_found(repository),
            _ => Unanswered::default(),
        })?;
        let project: Value = serde_json::from_str(&printed).map_err(|_| Unanswered::default())?;
        let field = |key: &str| text(&project[key]).ok_or_else(Unanswered::default);
        field("http_url_to_repo")?;
        Ok(Urls {
            name_with_owner: field("path_with_namespace")?,
            url: field("web_url")?,
            ssh_url: field("ssh_url_to_repo")?,
        })
    }
}

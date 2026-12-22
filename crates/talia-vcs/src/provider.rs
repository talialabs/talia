//! Which forge a remote belongs to, by its host alone
//! (`SourceControlDefinitions.recognizeRemote`).

use talia_contracts_rpc::SourceControlProviderInfo;
use url::Url;

struct RemoteHost<'a> {
    url: &'a str,
    /// With the port of an HTTP remote, never with that of an SSH one.
    host: String,
    hostname: String,
}

/// `user@host:path`, and `host:path` as git also reads it.
fn scp_host(remote: &str) -> Option<&str> {
    let (before, path) = remote.split_once(':')?;
    if remote.contains("://") || before.contains('/') || remote.contains('[') {
        return None;
    }
    if before.starts_with('-') || path.starts_with('-') {
        return None;
    }
    if let Some((_, host)) = before.rsplit_once('@') {
        return (!host.is_empty()).then_some(host);
    }
    // One letter is a Windows drive, and `::` names a remote helper.
    let plain = before.chars().count() > 1
        && !before.contains(|c: char| c == '\\' || c.is_whitespace())
        && !path.starts_with(':')
        && !path.trim_matches('/').is_empty();
    plain.then_some(before)
}

fn remote_host(remote: &str) -> Option<RemoteHost<'_>> {
    let url = talia_prims::js::trim(remote);
    let host = match scp_host(url) {
        Some(host) => host.to_lowercase(),
        None => {
            let parsed = Url::parse(url).ok()?;
            let host = parsed.host_str()?.to_lowercase();
            match parsed.port().filter(|_| parsed.scheme() != "ssh") {
                Some(port) => format!("{host}:{port}"),
                None => host,
            }
        }
    };
    if host.is_empty() {
        return None;
    }
    let hostname = Url::parse(&format!("https://{host}"))
        .ok()
        .and_then(|url| url.host_str().map(str::to_lowercase))
        .unwrap_or_else(|| host.clone());
    Some(RemoteHost {
        url,
        host,
        hostname,
    })
}

/// `None` for a path on this machine.
pub(crate) fn recognize_remote(remote: &str) -> Option<SourceControlProviderInfo> {
    let RemoteHost {
        url,
        host,
        hostname,
    } = remote_host(remote)?;
    let labelled = |label: &str| hostname.split('.').any(|part| part == label);
    let at = |host: &str| format!("https://{host}");
    let (kind, name, base_url) = match hostname.as_str() {
        "git.cafe" | "staging.git.cafe" => ("gitcafe", "GitCafe", at(&hostname)),
        "source.tanstack.com" => ("tanstack-source", "TanStack Source", at(&hostname)),
        "origin.cursor.com" => (
            "cursor-origin",
            "Cursor Origin",
            "https://cursor.com/codebase".to_owned(),
        ),
        name if name == "codeberg.org" || labelled("forgejo") || labelled("gitea") => {
            let base = Url::parse(url)
                .ok()
                .filter(|url| matches!(url.scheme(), "http" | "https"))
                .map_or_else(|| at(&host), |url| url.origin().ascii_serialization());
            ("forgejo", "Forgejo", base)
        }
        "github.com" => ("github", "GitHub", at(&host)),
        name if name.ends_with(".ghe.com") || labelled("github") => {
            ("github", "GitHub Self-Hosted", at(&host))
        }
        "altssh.gitlab.com" => ("gitlab", "GitLab", at("gitlab.com")),
        "gitlab.com" => ("gitlab", "GitLab", at(&host)),
        _ if labelled("gitlab") => ("gitlab", "GitLab Self-Hosted", at(&host)),
        name if name == "dev.azure.com"
            || name.ends_with(".dev.azure.com")
            || name.ends_with(".visualstudio.com") =>
        {
            ("azure-devops", "Azure DevOps", at(&host))
        }
        name if name == "bitbucket.org" || name.ends_with(".bitbucket.org") => {
            ("bitbucket", "Bitbucket", at("bitbucket.org"))
        }
        _ if labelled("bitbucket") => ("bitbucket", "Bitbucket Self-Hosted", at(&host)),
        _ => ("unknown", host.as_str(), at(&host)),
    };
    let info = serde_json::json!({ "kind": kind, "name": name, "baseUrl": base_url });
    serde_json::from_value(info).ok()
}

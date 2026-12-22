//! Where a project's repository keeps its issues (`issueBindings` of
//! `source-control-core/src/shared/definition.ts`).

use talia_contracts::RepositoryIdentity;
use talia_prims::js::decode_uri_component;
use url::Url;

/// A tracker, the host it serves the project from and the container there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Binding {
    pub tracker: String,
    pub host: String,
    pub scope: String,
}

fn http_url(value: &str) -> Option<Url> {
    Url::parse(value)
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https"))
}

/// The part of a canonical key before the first `/`, lower case.
fn key_host(key: &str) -> Option<String> {
    let host = talia_prims::js::trim(key.split('/').next().unwrap_or_default());
    (!host.is_empty()).then(|| host.to_lowercase())
}

/// Where the issues of the repository `name` are (`issueScope`): Azure DevOps
/// keeps work items on the project, which is `organization/project` out of
/// `organization/project/_git/repository`; elsewhere they are the repository's.
fn issue_scope(tracker: &str, canonical_key: &str, name: &str) -> Option<String> {
    if tracker != "azure-devops" {
        return Some(name.to_owned());
    }
    let segments: Vec<String> = name
        .split('/')
        .filter(|part| !part.is_empty())
        .map(|part| decode_uri_component(part).unwrap_or_else(|_| part.to_owned()))
        .collect();
    let at = segments.iter().position(|part| part == "_git")?;
    if at == 2 {
        return Some(segments[..2].join("/"));
    }
    if at > 2 {
        return None;
    }
    // A shorter path is a project named after its repository, or a bare project.
    let repository = segments.get(at + 1)?;
    let host = key_host(canonical_key).unwrap_or_default();
    let legacy = host.ends_with(".visualstudio.com");
    if at == 0 {
        return legacy.then(|| repository.clone());
    }
    let first = &segments[0];
    if host == "dev.azure.com" {
        return Some(format!("{first}/{repository}"));
    }
    // Work item URLs on a legacy host leave the collection out.
    legacy.then(|| match first.to_lowercase() == "defaultcollection" {
        true => repository.clone(),
        false => first.clone(),
    })
}

/// The repository the checkout is bound to, and the one its `origin` remote
/// names when that is on the same server: a fork reads the issues of both.
/// Nothing for a repository on no known host.
pub fn git_host_bindings(identity: Option<&RepositoryIdentity>) -> Vec<Binding> {
    let Some(identity) = identity else {
        return Vec::new();
    };
    let Some(tracker) = identity.provider.as_ref().map(|kind| kind.as_str()) else {
        return Vec::new();
    };
    if tracker == "unknown" {
        return Vec::new();
    }
    let scope = identity
        .display_name
        .as_ref()
        .map(|name| name.as_str().to_owned())
        .or_else(|| {
            let owner = identity.owner.as_ref()?;
            let name = identity.name.as_ref()?;
            Some(format!("{}/{}", owner.as_str(), name.as_str()))
        });
    let canonical = identity.canonical_key.as_str();
    let scope = scope.and_then(|name| issue_scope(tracker, canonical, &name));
    let Some(scope) = scope else {
        return Vec::new();
    };
    // A Forgejo server is its host and port, which only an HTTP remote names
    // (`changeRequestHost`).
    let web = (tracker == "forgejo")
        .then(|| http_url(identity.locator.remote_url.as_str()))
        .flatten()
        .and_then(|url| {
            let host = url.host_str()?.to_lowercase();
            Some(match url.port() {
                Some(port) => format!("{host}:{port}"),
                None => host,
            })
        });
    let host = web
        .or_else(|| key_host(identity.canonical_key.as_str()))
        .unwrap_or_else(|| tracker.to_owned());
    let primary = Binding {
        tracker: tracker.to_owned(),
        host: host.clone(),
        scope: scope.clone(),
    };
    let Some(origin) = &identity.origin else {
        return vec![primary];
    };
    // The origin names no provider or web address, so it is read only on the
    // primary's server.
    if key_host(origin.canonical_key.as_str()) != key_host(identity.canonical_key.as_str()) {
        return vec![primary];
    }
    let origin_url = origin
        .remote_url
        .as_ref()
        .and_then(|u| http_url(u.as_str()));
    if let Some(origin_url) = origin_url {
        let primary_url = http_url(identity.locator.remote_url.as_str())
            .or_else(|| identity.web_url.as_ref().and_then(|u| http_url(u.as_str())));
        let elsewhere = match primary_url {
            None => {
                let port = origin_url.port().map(|port| format!(":{port}"));
                let authority = format!(
                    "{}{}",
                    origin_url.host_str().unwrap_or_default(),
                    port.unwrap_or_default()
                );
                authority != host
            }
            Some(primary_url) => origin_url.origin() != primary_url.origin(),
        };
        if elsewhere {
            return vec![primary];
        }
    }
    let origin_scope = origin.display_name.as_ref().map_or_else(
        || {
            let key = origin.canonical_key.as_str();
            key.split_once('/')
                .map_or(String::new(), |(_, path)| path.to_owned())
        },
        |name| name.as_str().to_owned(),
    );
    let origin_scope = issue_scope(tracker, origin.canonical_key.as_str(), &origin_scope);
    let Some(origin_scope) = origin_scope
        .filter(|found| !found.is_empty() && found.to_lowercase() != scope.to_lowercase())
    else {
        return vec![primary];
    };
    let fork = Binding {
        scope: origin_scope,
        ..primary.clone()
    };
    vec![primary, fork]
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn azure_work_items_are_the_project_s() {
        let scope = |key: &str, name: &str| issue_scope("azure-devops", key, name);
        let cloud = "dev.azure.com/acme/web%20shop/_git/site";
        assert_eq!(
            scope(cloud, "acme/Web%20Shop/_git/Site").as_deref(),
            Some("acme/Web Shop")
        );
        // A project named after its repository is left out of its address.
        assert_eq!(
            scope("dev.azure.com/acme/_git/web", "acme/_git/web").as_deref(),
            Some("acme/web")
        );
        let legacy = "acme.visualstudio.com/defaultcollection/shop/_git/site";
        assert_eq!(
            scope(legacy, "DefaultCollection/Shop/_git/Site").as_deref(),
            Some("DefaultCollection/Shop")
        );
        assert_eq!(
            scope(legacy, "DefaultCollection/_git/Site").as_deref(),
            Some("Site")
        );
        assert_eq!(
            scope(legacy, "Shop/_git/Site").as_deref(),
            Some("Shop")
        );
        assert_eq!(scope(legacy, "_git/Site").as_deref(), Some("Site"));
        assert_eq!(scope(cloud, "_git/Site"), None);
        assert_eq!(scope("server.test/x", "tfs/_git/Site"), None);
        assert_eq!(scope(cloud, "acme/Site"), None);
    }

    #[test]
    fn a_forgejo_server_keeps_the_port_of_its_http_remote() {
        let at = |provider: &str, remote: &str| {
            let identity: RepositoryIdentity = serde_json::from_value(json!({
                "canonicalKey": "code.example.test/acme/app",
                "locator": {
                    "source": "git-remote",
                    "remoteName": "origin",
                    "remoteUrl": remote,
                },
                "provider": provider,
                "displayName": "acme/app",
            }))
            .unwrap();
            git_host_bindings(Some(&identity))[0].host.clone()
        };
        let ported = "https://code.example.test:3000/acme/app.git";
        assert_eq!(at("forgejo", ported), "code.example.test:3000");
        assert_eq!(at("gitlab", ported), "code.example.test");
        let ssh = "git@code.example.test:acme/app.git";
        assert_eq!(at("forgejo", ssh), "code.example.test");
    }
}

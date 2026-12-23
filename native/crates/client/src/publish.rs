//! Publishing a folder as a repository (`PublishRepositoryDialog.tsx`): the hosts, whether one is
//! ready, what is sent and what the answer says. `tests/upstream/publish.mjs` records the web
//! app's answers.

use serde::Deserialize;
use serde_json::{Value, json};

pub const DISCOVER: &str = "server.discoverSourceControl";
pub const PUBLISH_HOST: &str = "sourceControl.publishHost";
pub const PUBLISH: &str = "sourceControl.publishRepository";

/// A host a repository can be made on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Host {
    pub kind: &'static str,
    pub label: &'static str,
    /// On its tile.
    pub tile: &'static str,
    /// What the host calls the first part of a repository's name.
    pub owner: &'static str,
}

const fn host(
    kind: &'static str,
    label: &'static str,
    tile: &'static str,
    owner: &'static str,
) -> Host {
    Host {
        kind,
        label,
        tile,
        owner,
    }
}

/// In the order of the tiles.
pub const HOSTS: [Host; 8] = [
    host("github", "GitHub", "GitHub", "Owner"),
    host("gitlab", "GitLab", "GitLab", "Group"),
    host("bitbucket", "Bitbucket", "Bitbucket", "Workspace"),
    host("forgejo", "Forgejo / Gitea", "Forgejo", "Owner"),
    host("azure-devops", "Azure DevOps", "Azure", "Project"),
    host("gitcafe", "GitCafe", "GitCafe", "Owner"),
    host("cursor-origin", "Cursor Origin", "Cursor Origin", "Owner"),
    host(
        "tanstack-source",
        "TanStack Source",
        "TanStack Source",
        "Owner",
    ),
];

#[must_use]
pub fn of(kind: &str) -> Host {
    let found = HOSTS.iter().find(|host| host.kind == kind);
    found.copied().unwrap_or(HOSTS[0])
}

/// The host's address where the app knows it (`publishHost`); else the checkout says it.
#[must_use]
pub fn fixed_address(kind: &str, signed_in: Option<&str>) -> Option<String> {
    let address = match kind {
        "github" => "github.com",
        "bitbucket" => "bitbucket.org",
        "forgejo" => signed_in.unwrap_or("your server"),
        "azure-devops" => "dev.azure.com",
        "gitcafe" => "git.cafe",
        "cursor-origin" => "origin.cursor.com",
        "tanstack-source" => "source.tanstack.com",
        _ => return None,
    };
    Some(address.to_owned())
}

/// Whether the settings offer this host (`isSourceControlProviderOffered`); `config` is the
/// answer of `server.getConfig`.
#[must_use]
pub fn offered(config: &Value, kind: &str) -> bool {
    config["settings"]["offeredSourceControlProviders"][kind]
        .as_bool()
        .unwrap_or(kind == HOSTS[0].kind)
}

fn some(option: &Value) -> Option<String> {
    let value = (option["_tag"] == "Some").then(|| option["value"].as_str())?;
    value.map(str::to_owned)
}

/// What the server found of a host.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Found {
    pub kind: String,
    pub label: String,
    pub available: bool,
    pub install_hint: String,
    pub signed_out: bool,
    pub detail: Option<String>,
    pub account: Option<String>,
    pub address: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Item {
    kind: String,
    label: String,
    status: String,
    #[serde(default)]
    install_hint: String,
    #[serde(default)]
    auth: Value,
}

/// The hosts of an answer of [`DISCOVER`].
///
/// # Errors
///
/// What is wrong, for an answer without a list of them.
pub fn discovered(answer: &Value) -> Result<Vec<Found>, String> {
    let list = Vec::<Item>::deserialize(&answer["sourceControlProviders"])
        .map_err(|error| format!("The list of hosts was not understood: {error}"))?;
    Ok(list
        .into_iter()
        .map(|item| Found {
            kind: item.kind,
            label: item.label,
            available: item.status == "available",
            install_hint: item.install_hint,
            signed_out: item.auth["status"] == "unauthenticated",
            detail: some(&item.auth["detail"]),
            account: some(&item.auth["account"]),
            address: some(&item.auth["host"]),
        })
        .collect())
}

/// Why a host cannot be published to yet (`getPublishProviderReadiness`); none when it can.
#[must_use]
pub fn not_ready(found: Option<&Found>) -> Option<String> {
    let Some(found) = found else {
        return Some(
            "Provider status unavailable. Open Settings -> Source control & issues and rescan."
                .to_owned(),
        );
    };
    if !found.available {
        return Some(found.install_hint.clone());
    }
    found.signed_out.then(|| {
        found.detail.clone().unwrap_or_else(|| {
            format!(
                "{} is not authenticated. Open Settings -> Source control & issues for setup \
                 guidance.",
                found.label
            )
        })
    })
}

/// What the dialog asks for.
#[derive(Clone, Copy, Debug)]
pub struct Request<'a> {
    pub cwd: &'a str,
    pub kind: &'a str,
    pub owner: &'a str,
    pub name: &'a str,
    pub private: bool,
    /// Said by the checkout for a host without a fixed address.
    pub expected_address: Option<&'a str>,
    pub remote: &'a str,
    pub ssh: bool,
}

impl Request<'_> {
    /// `owner/name`; none while one of them is empty.
    #[must_use]
    pub fn repository(&self) -> Option<String> {
        let (owner, name) = (self.owner.trim(), self.name.trim());
        (!owner.is_empty() && !name.is_empty()).then(|| format!("{owner}/{name}"))
    }

    #[must_use]
    pub fn payload(&self) -> Option<Value> {
        let remote = self.remote.trim();
        let mut payload = json!({
            "cwd": self.cwd,
            "provider": self.kind,
            "repository": self.repository()?,
            "visibility": if self.private { "private" } else { "public" },
            "remoteName": if remote.is_empty() { "origin" } else { remote },
            "protocol": if self.ssh { "ssh" } else { "https" },
        });
        if let Some(address) = self.expected_address {
            payload["expectedHost"] = address.into();
        }
        Some(payload)
    }
}

/// The answer of [`PUBLISH`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Published {
    pub repository: Repository,
    pub remote_name: String,
    pub branch: String,
    pub status: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Repository {
    pub provider: String,
    pub name_with_owner: String,
    pub url: String,
}

impl Published {
    #[must_use]
    pub fn title(&self) -> &'static str {
        if self.status == "pushed" {
            "Repository published"
        } else {
            "Repository created"
        }
    }

    #[must_use]
    pub fn words(&self) -> String {
        if self.status == "pushed" {
            let host = of(&self.repository.provider).label;
            format!("{} is now live on {host}.", self.branch)
        } else {
            format!(
                "Remote \"{}\" is set up. Make a commit and push it to share your code.",
                self.remote_name
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn expected() -> Value {
        let recorded = include_str!("../tests/upstream/expected/publish.json");
        serde_json::from_str(recorded).expect("recorded")
    }

    #[test]
    fn the_hosts_are_the_web_apps() {
        let expected = expected();
        let hosts = expected["hosts"].as_array().expect("hosts");
        assert_eq!(hosts.len(), HOSTS.len());
        for (wanted, host) in hosts.iter().zip(HOSTS) {
            assert_eq!(wanted["kind"], host.kind);
            assert_eq!(wanted["label"], host.label);
            assert_eq!(wanted["tile"], host.tile);
            assert_eq!(wanted["owner"], host.owner);
            let signed = fixed_address(host.kind, Some("git.example.invalid"));
            assert_eq!(wanted["signedIn"].as_str(), signed.as_deref());
            let unsigned = fixed_address(host.kind, None);
            assert_eq!(wanted["unsigned"].as_str(), unsigned.as_deref());
            assert_eq!(wanted["offeredByDefault"], offered(&Value::Null, host.kind));
        }
    }

    #[test]
    fn a_host_is_ready_where_the_web_app_says_so() {
        for case in expected()["readiness"].as_array().expect("cases") {
            let list: Vec<&Value> = [&case["item"]]
                .into_iter()
                .filter(|item| !item.is_null())
                .collect();
            let found = discovered(&json!({"sourceControlProviders": list})).expect("read");
            let why = not_ready(found.first());
            assert_eq!(why.is_none(), case["ready"] == true, "{}", case["item"]);
            assert_eq!(why.as_deref(), case["hint"].as_str(), "{}", case["item"]);
        }
    }

    #[test]
    fn what_is_sent_names_the_place_and_keeps_it_private() {
        let request = Request {
            cwd: "/w",
            kind: "github",
            owner: " keeper ",
            name: " lamp ",
            private: true,
            expected_address: None,
            remote: " ",
            ssh: true,
        };
        assert_eq!(
            request.payload(),
            Some(
                json!({"cwd": "/w", "provider": "github", "repository": "keeper/lamp",
                "visibility": "private", "remoteName": "origin", "protocol": "ssh"})
            )
        );
        assert_eq!(
            Request {
                name: " ",
                ..request
            }
            .payload(),
            None
        );
    }
}

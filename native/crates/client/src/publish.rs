//! Publishing a folder as a repository (`PublishRepositoryDialog.tsx`): the hosts, whether one is
//! ready, what is sent and what the answer says. `tests/upstream/publish.mjs` records the web
//! app's answers.

use serde::Deserialize;
use serde_json::{Value, json};

use crate::lenient;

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
    let list = lenient::rows::<_, Item>(&answer["sourceControlProviders"])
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

/// Why this owner and name would make something else than the place drawn: the server takes a
/// slash for a host or an owner, and drops a `.git`. None for what can be sent, and for a field
/// that is still empty.
#[must_use]
pub fn bad_place(kind: &str, owner: &str, name: &str) -> Option<&'static str> {
    let (owner, name) = (owner.trim(), name.trim());
    let odd = |c: char| c == ':' || c.is_whitespace();
    if name.contains('/') || name.contains(odd) {
        return Some(
            "The repository name cannot contain \"/\", \":\" or spaces. Type only the name, not \
             an address.",
        );
    }
    if name.to_ascii_lowercase().ends_with(".git") {
        return Some("Leave \".git\" off the repository name.");
    }
    // A GitLab group can be inside another.
    if owner.contains(':') || (owner.contains('/') && kind != "gitlab") {
        return Some("The owner is one name, not an address: no \"/\" or \":\".");
    }
    // An Azure DevOps project may have spaces.
    if owner.contains(char::is_whitespace) && kind != "azure-devops" {
        return Some("The owner cannot contain spaces.");
    }
    None
}

/// The server's sentences that it says before it makes anything.
const BEFORE_CREATION: [&str; 3] = [
    "Choose a source control provider before continuing.",
    "The GitLab destination could not be confirmed. Reopen the publish dialog and try again.",
    "Publishing to this provider is not built yet. Create the repository on it, then add it as a \
     remote.",
];

/// What to say of a refusal. Unless it is known to come before anything was made, the repository
/// may be there: the server answers alike for a taken name, a time-out after creating it and a
/// remote that could not be added.
#[must_use]
pub fn after_refusal(tag: &str, words: &str, repository: &str) -> String {
    let words = if words.is_empty() {
        "An error occurred."
    } else {
        words
    };
    // A failed push names what it created.
    if tag == "EnvironmentAuthorizationError"
        || BEFORE_CREATION.contains(&words)
        || words.starts_with("Created ")
    {
        return words.to_owned();
    }
    format!("{words} {repository} may have been created; look on the host first.")
}

/// Whether this session may publish, of `/api/auth/session`.
#[must_use]
pub fn may_publish(session: &Value) -> bool {
    crate::handoff::holds(session, "source-control:write")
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
        let repository = self.repository()?;
        if bad_place(self.kind, self.owner, self.name).is_some() {
            return None;
        }
        // With the host in front, a server set to another one (`GH_HOST`) still makes it where
        // the dialog says.
        let repository = if self.kind == "github" {
            format!("github.com/{repository}")
        } else {
            repository
        };
        let mut payload = json!({
            "cwd": self.cwd,
            "provider": self.kind,
            "repository": repository,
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
    fn what_would_make_another_place_is_refused() {
        for name in [
            "https://github.com/acme/lamp",
            "acme/lamp",
            "git@host:lamp",
            "a lamp",
            "lamp.GIT",
        ] {
            assert!(bad_place("github", "keeper", name).is_some(), "{name}");
        }
        assert!(bad_place("github", "acme/sub", "lamp").is_some());
        assert!(bad_place("github", "https:", "lamp").is_some());
        assert_eq!(bad_place("gitlab", "acme/sub", "lamp"), None);
        assert_eq!(bad_place("azure-devops", "The Lamps", "lamp"), None);
        assert_eq!(bad_place("github", "keeper", "lamp.github.io"), None);
        assert_eq!(bad_place("github", "", ""), None);
    }

    #[test]
    fn only_a_refusal_before_creation_leaves_the_repository_out() {
        let tag = "SourceControlRepositoryError";
        let said = after_refusal(
            tag,
            "The source control operation could not be completed.",
            "a/b",
        );
        assert!(said.ends_with("a/b may have been created; look on the host first."));
        for words in BEFORE_CREATION {
            assert_eq!(after_refusal(tag, words, "a/b"), words);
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
                json!({"cwd": "/w", "provider": "github", "repository": "github.com/keeper/lamp",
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

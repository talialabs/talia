//! A repository that is already there, published to a code host (`PublishRepositoryDialog.tsx`
//! of the web app): the hosts, whom the repository is for and the request.

use std::time::Duration;

use serde_json::{Value, json};

use super::projects::{HOSTS, Host, offered};
use crate::client::Call;

/// The order of the tiles; a host that is not here follows in the order of [`HOSTS`].
const ORDER: [&str; 6] = [
    "github",
    "gitlab",
    "bitbucket",
    "forgejo",
    "azure-devops",
    "gitcafe",
];

/// The hosts the settings offer, in the order of their tiles.
#[must_use]
pub fn tiles(settings: &Value) -> Vec<&'static Host> {
    let mut all: Vec<_> = HOSTS
        .iter()
        .filter(|host| offered(settings, host))
        .collect();
    all.sort_by_key(|host| {
        let at = ORDER.iter().position(|kind| *kind == host.kind);
        at.unwrap_or(ORDER.len())
    });
    all
}

/// The word on a host's tile.
#[must_use]
pub fn tile_label(host: &Host) -> &'static str {
    match host.kind {
        "forgejo" => "Forgejo",
        "azure-devops" => "Azure",
        _ => host.picker,
    }
}

/// What the first part of a repository's name is called there: "Owner", "Group".
#[must_use]
pub fn owner_label(host: &Host) -> String {
    let segment = host.hint.split('/').next().unwrap_or("owner");
    let mut letters = segment.chars();
    let first = letters.next().map(|first| first.to_ascii_uppercase());
    first.into_iter().chain(letters).collect()
}

fn found<'a>(discovery: &'a Value, host: &Host) -> Option<&'a Value> {
    let all = discovery["sourceControlProviders"].as_array()?;
    all.iter().find(|one| one["kind"] == host.kind)
}

/// Why a host cannot take a repository now, or nothing if it can.
#[must_use]
pub fn not_ready(discovery: &Value, host: &Host) -> Option<String> {
    let Some(provider) = found(discovery, host) else {
        let words =
            "Provider status unavailable. Open Settings -> Source control & issues and rescan.";
        return Some(words.to_owned());
    };
    if provider["status"] != "available" {
        return Some(provider["installHint"].as_str().unwrap_or_default().into());
    }
    if provider["auth"]["status"] != "unauthenticated" {
        return None;
    }
    let detail = provider["auth"]["detail"]["value"].as_str();
    Some(detail.map_or_else(
        || {
            let label = provider["label"].as_str().unwrap_or(host.label);
            format!(
                "{label} is not authenticated. Open Settings -> Source control & issues for setup guidance."
            )
        },
        str::to_owned,
    ))
}

/// The host of the dialog: the picked one while it can be used, else the first that can, else the
/// picked one or GitHub.
#[must_use]
pub fn chosen(discovery: &Value, settings: &Value, picked: Option<&str>) -> &'static Host {
    let tiles = tiles(settings);
    let ready = |host: &&Host| not_ready(discovery, host).is_none();
    let picked = picked.and_then(|kind| tiles.iter().find(|one| one.kind == kind));
    picked
        .filter(|one| ready(one))
        .or_else(|| tiles.iter().find(|one| ready(one)))
        .or(picked)
        .copied()
        .unwrap_or(&HOSTS[0])
}

/// Some tile can be used.
#[must_use]
pub fn any_ready(discovery: &Value, settings: &Value) -> bool {
    let tiles = tiles(settings);
    tiles.iter().any(|one| not_ready(discovery, one).is_none())
}

/// The account that is signed in on a host.
#[must_use]
pub fn account<'a>(discovery: &'a Value, host: &Host) -> Option<&'a str> {
    found(discovery, host)?["auth"]["account"]["value"].as_str()
}

/// The machine name in front of a repository's path there. None if the folder decides it, which
/// [`host_call`] asks.
#[must_use]
pub fn fixed_host(discovery: &Value, host: &Host) -> Option<String> {
    let signed_in = || {
        let name = found(discovery, host).and_then(|one| one["auth"]["host"]["value"].as_str());
        name.unwrap_or("your server").to_owned()
    };
    let name = match host.kind {
        "github" => "github.com",
        "cursor-origin" => "origin.cursor.com",
        "gitcafe" => "git.cafe",
        "tanstack-source" => "source.tanstack.com",
        "bitbucket" => "bitbucket.org",
        "azure-devops" => "dev.azure.com",
        "forgejo" => return Some(signed_in()),
        _ => return None,
    };
    Some(name.to_owned())
}

/// `sourceControl.publishHost`.
#[must_use]
pub fn host_call(cwd: &str, host: &Host) -> Call {
    let payload = json!({ "cwd": cwd, "provider": host.kind });
    Call::read("sourceControl.publishHost", payload)
}

/// What the dialog holds when "Publish" is pressed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request<'a> {
    pub cwd: &'a str,
    pub host: &'static str,
    pub owner: &'a str,
    pub repository: &'a str,
    pub public: bool,
    /// The machine name that was asked for, which the server checks again.
    pub expected_host: Option<&'a str>,
    pub remote: &'a str,
    pub https: bool,
}

/// `sourceControl.publishRepository`: sent once. It pushes, which may take long.
#[must_use]
pub fn publish(request: &Request) -> Call {
    let remote = request.remote.trim();
    let mut payload = json!({
        "cwd": request.cwd,
        "provider": request.host,
        "repository": format!("{}/{}", request.owner.trim(), request.repository.trim()),
        "visibility": if request.public { "public" } else { "private" },
        "remoteName": if remote.is_empty() { "origin" } else { remote },
        "protocol": if request.https { "https" } else { "ssh" },
    });
    if let Some(host) = request.expected_host {
        payload["expectedHost"] = json!(host);
    }
    let call = Call::change("sourceControl.publishRepository", payload);
    call.within(Duration::from_secs(600))
}

/// What a publish has made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Published {
    pub host: &'static str,
    /// `owner/name`.
    pub name: String,
    pub url: String,
    pub remote: String,
    pub branch: String,
    /// The branch is on the host; false if there was nothing to push yet.
    pub pushed: bool,
}

impl Published {
    #[must_use]
    pub fn read(answer: &Value, host: &Host) -> Option<Self> {
        let text = |value: &Value| value.as_str().map(str::to_owned);
        Some(Self {
            host: host.label,
            name: text(&answer["repository"]["nameWithOwner"])?,
            url: text(&answer["repository"]["url"])?,
            remote: text(&answer["remoteName"])?,
            branch: text(&answer["branch"])?,
            pushed: answer["status"] == "pushed",
        })
    }

    #[must_use]
    pub fn title(&self) -> &'static str {
        if self.pushed {
            "Repository published"
        } else {
            "Repository created"
        }
    }

    #[must_use]
    pub fn said(&self) -> String {
        let Self {
            branch,
            host,
            remote,
            ..
        } = self;
        if self.pushed {
            format!("{branch} is now live on {host}.")
        } else {
            format!("Remote \"{remote}\" is set up. Make a commit and push it to share your code.")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the web app's own definitions say of each host.
    #[test]
    fn the_hosts_are_the_web_apps() {
        let recorded: Value =
            serde_json::from_str(include_str!("../../tests/upstream/expected/publish.json"))
                .expect("recorded answers");
        let all = recorded["hosts"].as_array().expect("hosts");
        assert_eq!(all.len(), HOSTS.len());
        let every: serde_json::Map<String, Value> = HOSTS
            .iter()
            .map(|host| (host.kind.to_owned(), json!(true)))
            .collect();
        let shown = tiles(&json!({ "offeredSourceControlProviders": every }));
        let kinds: Vec<_> = shown.iter().map(|host| host.kind).collect();
        let order: Vec<_> = all.iter().filter_map(|one| one["kind"].as_str()).collect();
        assert_eq!(kinds, order);
        let signed = |name: Value| {
            let providers: Vec<_> = HOSTS
                .iter()
                .map(|host| json!({"kind": host.kind, "auth": {"host": name}}))
                .collect();
            json!({ "sourceControlProviders": providers })
        };
        let out = signed(json!({"_tag": "None"}));
        let own = signed(json!({"_tag": "Some", "value": "git.example.com"}));
        for (host, one) in shown.iter().zip(all) {
            assert_eq!(one["ownerLabel"], owner_label(host), "{}", host.kind);
            assert_eq!(one["tileLabel"], tile_label(host), "{}", host.kind);
            assert_eq!(one["pickerLabel"], host.picker, "{}", host.kind);
            let fixed = |discovery: &Value| json!(fixed_host(discovery, host));
            assert_eq!(one["host"], fixed(&out), "{}", host.kind);
            assert_eq!(one["signedInHost"], fixed(&own), "{}", host.kind);
        }
    }

    fn provider(kind: &str, status: &str, auth: &str) -> Value {
        json!({
            "kind": kind, "label": kind, "status": status, "installHint": "Install it.",
            "auth": {"status": auth, "account": {"_tag": "Some", "value": "keeper"},
                     "host": {"_tag": "None"}, "detail": {"_tag": "None"}},
        })
    }

    #[test]
    fn a_host_that_is_not_set_up_is_passed_over() {
        let discovery = json!({"sourceControlProviders": [
            provider("github", "missing", "unknown"),
            provider("gitlab", "available", "authenticated"),
        ]});
        let settings = json!({"offeredSourceControlProviders": {"gitlab": true}});
        assert_eq!(chosen(&discovery, &settings, None).kind, "gitlab");
        assert_eq!(chosen(&discovery, &settings, Some("github")).kind, "gitlab");
        assert!(any_ready(&discovery, &settings));
        assert_eq!(account(&discovery, &HOSTS[2]), Some("keeper"));
        assert_eq!(
            not_ready(&discovery, &HOSTS[0]).as_deref(),
            Some("Install it.")
        );
        let none = json!({"sourceControlProviders": []});
        assert_eq!(chosen(&none, &settings, Some("gitlab")).kind, "gitlab");
        assert_eq!(chosen(&none, &json!({}), None).kind, "github");
    }

    #[test]
    fn the_request_is_what_the_dialog_holds() {
        let request = Request {
            cwd: "/work/lamp",
            host: "github",
            owner: " keeper ",
            repository: "lamp",
            public: false,
            expected_host: None,
            remote: "  ",
            https: false,
        };
        assert_eq!(
            publish(&request).payload,
            json!({"cwd": "/work/lamp", "provider": "github", "repository": "keeper/lamp",
                   "visibility": "private", "remoteName": "origin", "protocol": "ssh"})
        );
    }
}

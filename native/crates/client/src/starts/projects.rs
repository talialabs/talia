//! A new project, and a repository of a code host looked up to clone it: the rules and the
//! requests (`operations/projects.ts`, `useNewProject.ts` and `CommandPalette.tsx` of the web app).

use serde_json::{Value, json};

use crate::client::Call;
use crate::places::projects::ended;

/// Who a new repository of a host is made for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Owner {
    /// The web app makes none there.
    Never,
    /// The signed-in account, or whoever the host takes the request to be from.
    Any,
    /// The signed-in account, which has to be known.
    Account,
}

/// A code host a repository can be cloned from or made on.
#[derive(Debug, PartialEq, Eq)]
pub struct Host {
    pub kind: &'static str,
    pub label: &'static str,
    /// Its name in the list of places a project can come from.
    pub picker: &'static str,
    /// What a repository's name looks like there.
    pub hint: &'static str,
    https: bool,
    owner: Owner,
}

const fn host(
    kind: &'static str,
    label: &'static str,
    hint: &'static str,
    https: bool,
    owner: Owner,
) -> Host {
    Host {
        kind,
        label,
        picker: label,
        hint,
        https,
        owner,
    }
}

/// In the web app's order: the first that can take a new repository is the one chosen.
pub static HOSTS: [Host; 8] = [
    host("github", "GitHub", "owner/repo", true, Owner::Any),
    host(
        "cursor-origin",
        "Cursor Origin",
        "owner/repo",
        true,
        Owner::Any,
    ),
    host("gitlab", "GitLab", "group/project", false, Owner::Any),
    host("gitcafe", "GitCafe", "owner/repo", false, Owner::Account),
    host(
        "tanstack-source",
        "TanStack Source",
        "owner/repo",
        true,
        Owner::Any,
    ),
    Host {
        picker: "Forgejo / Gitea",
        ..host("forgejo", "Forgejo", "owner/repo", true, Owner::Account)
    },
    host(
        "bitbucket",
        "Bitbucket",
        "workspace/repository",
        false,
        Owner::Never,
    ),
    host(
        "azure-devops",
        "Azure DevOps",
        "project/repository",
        false,
        Owner::Never,
    ),
];

/// `server.discoverSourceControl`: which hosts this server can work with.
#[must_use]
pub fn discovery() -> Call {
    Call::read("server.discoverSourceControl", json!({}))
}

/// Whether the pickers offer a host: only GitHub until the settings turn others on.
fn offered(settings: &Value, host: &Host) -> bool {
    offers(settings, host.kind)
}

/// [`offered`] for a host by its kind, as the settings' switch shows it.
#[must_use]
pub fn offers(settings: &Value, kind: &str) -> bool {
    let set = &settings["offeredSourceControlProviders"][kind];
    set.as_bool().unwrap_or(kind == "github")
}

fn found<'a>(discovery: &'a Value, host: &Host) -> Option<&'a Value> {
    let all = discovery["sourceControlProviders"].as_array()?;
    all.iter().find(|one| one["kind"] == host.kind)
}

/// Why a host cannot be used, or nothing if it can.
fn not_ready(discovery: &Value, host: &Host) -> Option<String> {
    let Some(provider) = found(discovery, host) else {
        return Some(
            "Provider status unavailable. Open Source Control settings and rescan.".into(),
        );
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
                "{label} is not authenticated. Open Source Control settings for setup guidance."
            )
        },
        str::to_owned,
    ))
}

/// The hosts offered as places to clone from, each with why it cannot be used; those that can
/// come first.
#[must_use]
pub fn sources(discovery: &Value, settings: &Value) -> Vec<(&'static Host, Option<String>)> {
    let offered = HOSTS.iter().filter(|host| offered(settings, host));
    let mut all: Vec<_> = offered
        .map(|host| (host, not_ready(discovery, host)))
        .collect();
    all.sort_by_key(|(host, why)| (why.is_some(), host.picker));
    all
}

/// Where a new project's repository can be published.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub host: &'static Host,
    pub owner: Option<String>,
}

#[must_use]
pub fn publish_targets(discovery: &Value, settings: &Value) -> Vec<Target> {
    let ready = HOSTS
        .iter()
        .filter(|host| offered(settings, host) && not_ready(discovery, host).is_none());
    let targets = ready.filter_map(|host| {
        let account = found(discovery, host)
            .and_then(|one| one["auth"]["account"]["value"].as_str())
            .map(str::to_owned);
        let takes = match host.owner {
            Owner::Never => false,
            Owner::Any => true,
            Owner::Account => account.is_some(),
        };
        takes.then_some(Target {
            host,
            owner: account,
        })
    });
    targets.collect()
}

/// The name of the repository published for the project in this folder.
#[must_use]
pub fn repository_name(owner: Option<&str>, workspace_root: &str) -> String {
    let folder = workspace_root
        .split(['/', '\\'])
        .rfind(|part| !part.is_empty())
        .unwrap_or_default();
    match owner {
        Some(owner) => format!("{owner}/{folder}"),
        None => folder.to_owned(),
    }
}

/// The letter without its accent, as far as the Latin letters in use go.
fn plain(letter: char) -> &'static str {
    match letter {
        'à'..='å' | 'ā' | 'ă' | 'ą' | 'ǎ' => "a",
        'ç' | 'ć' | 'ĉ' | 'ċ' | 'č' => "c",
        'ď' | 'đ' | 'ð' => "d",
        'è'..='ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' => "e",
        'ĝ' | 'ğ' | 'ġ' | 'ģ' => "g",
        'ĥ' | 'ħ' => "h",
        'ì'..='ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' | 'ı' => "i",
        'ĵ' => "j",
        'ķ' => "k",
        'ĸ' => "q",
        'ĺ' | 'ļ' | 'ľ' | 'ŀ' | 'ł' => "l",
        'ñ' | 'ń' | 'ņ' | 'ň' | 'ŋ' => "n",
        'ò'..='ö' | 'ø' | 'ō' | 'ŏ' | 'ő' => "o",
        'ŕ' | 'ŗ' | 'ř' => "r",
        'ś' | 'ŝ' | 'ş' | 'š' | 'ș' => "s",
        'ţ' | 'ť' | 'ŧ' | 'ț' => "t",
        'ù'..='ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' => "u",
        'ŵ' => "w",
        'ý' | 'ÿ' | 'ŷ' => "y",
        'ź' | 'ż' | 'ž' => "z",
        'ß' => "ss",
        'æ' => "ae",
        'œ' => "oe",
        'þ' => "th",
        _ => "-",
    }
}

/// The folder a new project of this name gets (`newProjectFolderName`), for the line that shows
/// it before the server makes it.
#[must_use]
pub fn folder_name(name: &str) -> String {
    let mut slug = String::new();
    for letter in name.chars().flat_map(char::to_lowercase) {
        if letter.is_ascii_alphanumeric() {
            slug.push(letter);
            continue;
        }
        // A combining mark goes with the letter before it.
        if ('\u{300}'..='\u{36f}').contains(&letter) {
            continue;
        }
        match plain(letter) {
            "-" if slug.ends_with('-') || slug.is_empty() => {}
            plain => slug.push_str(plain),
        }
    }
    slug.truncate(64);
    let slug = slug.trim_end_matches('-');
    let reserved = matches!(slug, "con" | "prn" | "aux" | "nul")
        || (slug.len() == 4
            && (slug.starts_with("com") || slug.starts_with("lpt"))
            && matches!(slug.as_bytes()[3], b'1'..=b'9'));
    match slug {
        "" => "project".into(),
        _ if reserved => format!("{slug}-project"),
        _ => slug.into(),
    }
}

/// Where a new project of this name will be.
#[must_use]
pub fn preview(root: &str, name: &str) -> String {
    format!("{}{}", ended(root), folder_name(name))
}

/// `projects.createNew`: a folder, a repository and a project from a name.
#[must_use]
pub fn create(name: &str) -> Call {
    Call::change("projects.createNew", json!({ "name": name.trim() }))
}

/// `sourceControl.publishRepository`, private, for a project just made.
#[must_use]
pub fn publish(cwd: &str, host: &Host, repository: &str) -> Call {
    // With the host in front, a server set to another one (`GH_HOST`) still makes it on GitHub.
    // Only an `owner/name` can carry it: a bare name would be read as the owner.
    let repository = if host.kind == "github" && repository.split('/').count() == 2 {
        format!("github.com/{repository}")
    } else {
        repository.to_owned()
    };
    let payload = json!({
        "cwd": cwd, "provider": host.kind, "repository": repository, "visibility": "private",
    });
    Call::change("sourceControl.publishRepository", payload)
}

/// `sourceControl.lookupRepository`.
#[must_use]
pub fn lookup(host: &Host, repository: &str) -> Call {
    let payload = json!({ "provider": host.kind, "repository": repository.trim() });
    Call::read("sourceControl.lookupRepository", payload)
}

/// Only `owner/` was typed for GitHub, which would come back as a failure that says little.
#[must_use]
pub fn incomplete(host: &Host, typed: &str) -> bool {
    let typed = typed.trim();
    let owner = typed.trim_end_matches('/');
    host.kind == "github"
        && typed.ends_with('/')
        && (1..=39).contains(&owner.len())
        && owner.starts_with(|first: char| first.is_ascii_alphanumeric())
        && owner
            .chars()
            .all(|one| one.is_ascii_alphanumeric() || one == '_' || one == '-')
}

/// A repository the lookup found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Repository {
    pub name: String,
    url: String,
    ssh_url: String,
}

impl Repository {
    #[must_use]
    pub fn read(answer: &Value) -> Option<Self> {
        let text = |key: &str| answer[key].as_str().map(str::to_owned);
        Some(Self {
            name: text("nameWithOwner")?,
            url: text("url")?,
            ssh_url: text("sshUrl")?,
        })
    }

    /// The address it is cloned from at this host.
    #[must_use]
    pub fn clone_url(&self, host: &Host) -> &str {
        if host.https { &self.url } else { &self.ssh_url }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the web app's own code answers (`tests/upstream/new_project.mjs`).
    #[test]
    fn as_the_web_app_has_it() {
        let expected: Value = serde_json::from_str(include_str!(
            "../../tests/upstream/expected/new_project.json"
        ))
        .unwrap();
        let list = |key: &str| expected[key].as_array().unwrap().clone();
        for case in list("folders") {
            let name = case["name"].as_str().unwrap();
            assert_eq!(folder_name(name), case["folder"], "{name:?}");
        }
        for case in list("incomplete") {
            let typed = case["typed"].as_str().unwrap();
            let host = HOSTS.iter().find(|one| one.kind == "github").unwrap();
            assert_eq!(incomplete(host, typed), case["incomplete"], "{typed:?}");
        }
        for case in list("hosts") {
            let host = HOSTS.iter().find(|one| one.kind == case["kind"]).unwrap();
            assert_eq!(
                (host.label, host.picker, host.hint),
                (
                    case["label"].as_str().unwrap(),
                    case["picker"].as_str().unwrap(),
                    case["hint"].as_str().unwrap()
                )
            );
            assert_eq!(host.https, case["https"], "{}", host.kind);
        }
        assert_eq!(list("hosts").len(), HOSTS.len());
        for case in list("servers") {
            let (discovery, settings) = (&case["discovery"], &case["settings"]);
            let found: Vec<Value> = sources(discovery, settings)
                .into_iter()
                .map(|(host, why)| json!({ "kind": host.kind, "ready": why.is_none() }))
                .collect();
            assert_eq!(json!(found), case["sources"]);
            let targets: Vec<Value> = publish_targets(discovery, settings)
                .into_iter()
                .map(|one| {
                    let repository = repository_name(one.owner.as_deref(), "/srv/new/lamp");
                    json!({ "kind": one.host.kind, "repository": repository })
                })
                .collect();
            assert_eq!(json!(targets), case["targets"]);
        }
    }
}

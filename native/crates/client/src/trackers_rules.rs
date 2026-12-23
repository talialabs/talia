//! Two sets of rules of Settings → Source control: which `gh` login each host, owner and repository
//! uses (`SourceControlAccountSettings.logic.ts`), and which scopes of an issue tracker a project
//! reads (`state/issueTrackers.ts`). Held against the web app's own code by
//! `tests/upstream/trackers_rules.mjs`.

use std::collections::BTreeSet;

use serde_json::{Map, Value, json};

use crate::Call;
use crate::settings::UPDATE;
use crate::thread_pulls::identity::Identity;

pub const BIND: &str = "issueTrackers.bindProject";

/// The most scopes a project can read beside its first.
const MOST_ADDED: usize = 250;

/// One login a host's tool holds, as discovery reports it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Found {
    pub host: String,
    pub account: String,
    pub active: bool,
    pub authenticated: bool,
    pub error: Option<String>,
    /// The variable it comes from; such a login cannot be chosen.
    pub variable: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Group {
    pub host: String,
    /// What the tool uses when nothing is chosen.
    pub active: Option<String>,
    pub selectable: Vec<String>,
    /// Stored logins that do not work, with what the tool says of each.
    pub broken: Vec<(String, Option<String>)>,
    pub variable: Option<String>,
}

#[must_use]
pub fn groups(found: &[Found]) -> Vec<Group> {
    let mut hosts: Vec<&str> = Vec::new();
    for one in found {
        if !hosts.contains(&one.host.as_str()) {
            hosts.push(&one.host);
        }
    }
    hosts
        .into_iter()
        .map(|host| {
            let entries = || found.iter().filter(|one| one.host == host);
            let stored = || entries().filter(|one| one.variable.is_none());
            let working: Vec<&Found> = stored().filter(|one| one.authenticated).collect();
            Group {
                host: host.to_owned(),
                active: working
                    .iter()
                    .find(|one| one.active)
                    .or_else(|| working.first())
                    .map(|one| one.account.clone()),
                selectable: working.iter().map(|one| one.account.clone()).collect(),
                broken: stored()
                    .filter(|one| !one.authenticated)
                    .map(|one| (one.account.clone(), one.error.clone()))
                    .collect(),
                variable: entries().find_map(|one| one.variable.clone()),
            }
        })
        .collect()
}

fn filled(choice: &Value, key: &str) -> bool {
    choice[key].as_object().is_some_and(|map| !map.is_empty())
}

/// GitHub's choices as the web app and the server read them (`HostCredentialSettings`): hosts,
/// owners and repositories are trimmed and in lower case, and names of logins trimmed. Of keys that
/// then collide the last stays. One entry that cannot be read, and nothing is chosen at all.
#[must_use]
pub fn decoded_hosts(saved: &Value) -> Value {
    keyed(saved, choice).unwrap_or_else(|| json!({}))
}

fn keyed(table: &Value, read: impl Fn(&Value) -> Option<Value>) -> Option<Value> {
    let mut all = Map::new();
    for (key, value) in table.as_object()? {
        let key = key.trim().to_lowercase();
        if key.is_empty() {
            return None;
        }
        all.insert(key, read(value)?);
    }
    Some(Value::Object(all))
}

fn login(value: &Value) -> Option<Value> {
    let login = value.as_str()?.trim();
    (!login.is_empty()).then(|| json!(login))
}

fn choice(saved: &Value) -> Option<Value> {
    let saved = saved.as_object()?;
    let mut choice = Map::new();
    let enabled = match saved.get("enabled") {
        Some(enabled) => enabled.as_bool()?,
        None => true,
    };
    choice.insert("enabled".to_owned(), json!(enabled));
    if let Some(account) = saved.get("account") {
        choice.insert("account".to_owned(), login(account)?);
    }
    for rules in ["owners", "repositories"] {
        if let Some(table) = saved.get(rules) {
            choice.insert(rules.to_owned(), keyed(table, login)?);
        }
    }
    Some(Value::Object(choice))
}

/// The found hosts, then every other host that still has saved rules.
#[must_use]
pub fn with_ruled_hosts(mut groups: Vec<Group>, hosts: &Value) -> Vec<Group> {
    for (host, choice) in hosts.as_object().into_iter().flatten() {
        let ruled = filled(choice, "owners") || filled(choice, "repositories");
        if ruled && !groups.iter().any(|one| one.host == *host) {
            groups.push(Group {
                host: host.clone(),
                ..Group::default()
            });
        }
    }
    groups
}

/// A change of one host's choices.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    Enabled(bool),
    /// None follows the tool's active login again.
    Account(Option<String>),
    /// An owner's or a repository's rule; none takes it away.
    Rule {
        owner: bool,
        name: String,
        account: Option<String>,
    },
}

/// Every host's choices after `change` to `host`. A host left as it would be anyway goes.
#[must_use]
pub fn next_hosts(hosts: &Value, host: &str, change: &Change) -> Value {
    let mut all = hosts.as_object().cloned().unwrap_or_default();
    let previous = all.remove(host).unwrap_or(Value::Null);
    let mut enabled = previous["enabled"].as_bool().unwrap_or(true);
    let mut account = previous["account"].as_str().map(str::to_owned);
    let mut owners = previous["owners"].as_object().cloned().unwrap_or_default();
    let mut repositories = previous["repositories"]
        .as_object()
        .cloned()
        .unwrap_or_default();
    match change {
        Change::Enabled(on) => enabled = *on,
        Change::Account(next) => account.clone_from(next),
        Change::Rule {
            owner,
            name,
            account,
        } => {
            let rules = if *owner {
                &mut owners
            } else {
                &mut repositories
            };
            let name = name.trim().to_lowercase();
            rules.remove(&name);
            if let Some(account) = account {
                rules.insert(name, json!(account));
            }
        }
    }
    if enabled && account.is_none() && owners.is_empty() && repositories.is_empty() {
        return Value::Object(all);
    }
    let mut choice = Map::new();
    choice.insert("enabled".to_owned(), json!(enabled));
    if let Some(account) = account {
        choice.insert("account".to_owned(), json!(account));
    }
    if !owners.is_empty() {
        choice.insert("owners".to_owned(), Value::Object(owners));
    }
    if !repositories.is_empty() {
        choice.insert("repositories".to_owned(), Value::Object(repositories));
    }
    all.insert(host.to_owned(), Value::Object(choice));
    Value::Object(all)
}

/// Saves GitHub's choices of every host.
#[must_use]
pub fn set_hosts(hosts: &Value) -> Call {
    let patch = json!({ "sourceControlHosts": { "github": { "hosts": hosts } } });
    Call::change(UPDATE, json!({ "patch": patch }))
}

/// A project's host and `owner/name` on GitHub, for a project that is there.
#[must_use]
pub fn repository_on_github(identity: &Identity) -> Option<(String, String)> {
    let part = |one: &Option<String>| {
        let one = one.as_deref()?.trim().to_lowercase();
        (!one.is_empty()).then_some(one)
    };
    let (owner, name) = (part(&identity.owner)?, part(&identity.name)?);
    if identity.provider.as_deref() != Some("github") {
        return None;
    }
    Some((identity.host(), format!("{owner}/{name}")))
}

/// The owners and repositories on `host` that have no rule yet, sorted.
#[must_use]
pub fn candidates<'a>(
    host: &str,
    identities: impl IntoIterator<Item = &'a Identity>,
    choice: &Value,
) -> (Vec<String>, Vec<String>) {
    let (mut owners, mut repositories) = (BTreeSet::new(), BTreeSet::new());
    for (on, repository) in identities.into_iter().filter_map(repository_on_github) {
        if on != host {
            continue;
        }
        let owner = repository.split('/').next().unwrap_or_default();
        if choice["owners"].get(owner).is_none() {
            owners.insert(owner.to_owned());
        }
        if choice["repositories"].get(&repository).is_none() {
            repositories.insert(repository);
        }
    }
    (
        owners.into_iter().collect(),
        repositories.into_iter().collect(),
    )
}

/// The saved rules of a host, owners first, each list sorted: whether an owner's, its name, the
/// login.
#[must_use]
pub fn rules(choice: &Value) -> Vec<(bool, String, String)> {
    let of = |owner: bool, key: &str| {
        let mut all: Vec<(bool, String, String)> = choice[key]
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(name, login)| Some((owner, name.clone(), login.as_str()?.to_owned())))
            .collect();
        all.sort_by(|a, b| a.1.cmp(&b.1));
        all
    };
    let mut all = of(true, "owners");
    all.extend(of(false, "repositories"));
    all
}

/// The login `repository` reads as now: its rules, the host's pin, then the tool's. An empty name
/// asks for an owner, who has no rule yet.
#[must_use]
pub fn effective(group: &Group, choice: &Value, repository: &str) -> Option<String> {
    let key = repository.trim().to_lowercase();
    let owner = key.split('/').next().unwrap_or_default();
    let chosen = [
        key.contains('/')
            .then(|| choice["repositories"][&key].as_str())
            .flatten(),
        choice["owners"][owner].as_str(),
        choice["account"].as_str(),
    ];
    chosen
        .into_iter()
        .flatten()
        .find(|one| group.selectable.iter().any(|login| login == one))
        .map(str::to_owned)
        .or_else(|| group.active.clone())
}

/// The login a new rule starts on: the first that differs from what it reads as now.
#[must_use]
pub fn starting(group: &Group, choice: &Value, owner: bool, name: &str) -> Option<String> {
    let current = effective(group, choice, if owner { "" } else { name });
    group
        .selectable
        .iter()
        .find(|one| Some(*one) != current.as_ref())
        .or_else(|| group.selectable.first())
        .cloned()
}

/// Every project's binding, whichever account it was made with.
#[must_use]
pub fn bindings(answer: &Value) -> Map<String, Value> {
    let mut all = Map::new();
    for part in ["bindings", "accountBindings"] {
        for (project, binding) in answer[part].as_object().into_iter().flatten() {
            all.insert(project.clone(), binding.clone());
        }
    }
    all
}

fn reads(binding: &Value, tracker: &str, account: Option<&str>) -> bool {
    binding["tracker"] == tracker && binding["accountId"].as_str() == account
}

/// The scopes `binding` has this account read; none when it is another's.
#[must_use]
pub fn bound(tracker: &str, account: Option<&str>, binding: Option<&Value>) -> Vec<String> {
    let Some(binding) = binding.filter(|one| reads(one, tracker, account)) else {
        return Vec::new();
    };
    binding["scope"]
        .as_str()
        .into_iter()
        .chain(
            binding["additionalScopes"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str),
        )
        .map(str::to_owned)
        .collect()
}

/// The binding of `picked`: what was bound stays first, in its order. None unbinds.
#[must_use]
pub fn binding(
    tracker: &str,
    account: Option<&str>,
    current: &[String],
    picked: &[String],
) -> Option<Value> {
    let mut scopes: Vec<&String> = current.iter().filter(|one| picked.contains(one)).collect();
    let added: Vec<&String> = picked.iter().filter(|one| !scopes.contains(one)).collect();
    scopes.extend(added);
    let (first, more) = scopes.split_first()?;
    let mut binding = json!({ "tracker": tracker, "scope": first });
    if let Some(account) = account {
        binding["accountId"] = json!(account);
    }
    if !more.is_empty() {
        binding["additionalScopes"] = json!(more);
    }
    Some(binding)
}

/// Saves a project's picks under this account; an unbind names the account.
#[must_use]
pub fn bind(project: &str, account: Option<&str>, binding: Option<Value>) -> Call {
    let mut payload = json!({ "projectId": project });
    if binding.is_none()
        && let Some(account) = account
    {
        payload["accountId"] = json!(account);
    }
    payload["binding"] = binding.unwrap_or(Value::Null);
    Call::change(BIND, payload)
}

/// The scopes to pick from: what the tracker offers, then what is bound and no longer offered.
/// The last says whether one more can be added.
#[must_use]
pub fn scope_options(
    offered: &[(String, String)],
    bound: &[String],
) -> Vec<(String, String, bool)> {
    let full = bound.len() > MOST_ADDED;
    let gone = bound
        .iter()
        .filter(|key| !offered.iter().any(|(one, _)| one == *key))
        .map(|key| (key.clone(), key.clone()));
    offered
        .iter()
        .cloned()
        .chain(gone)
        .map(|(key, name)| {
            let addable = !full || bound.contains(&key);
            (key, name, addable)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said() -> Value {
        serde_json::from_str(include_str!(
            "../tests/upstream/expected/trackers_rules.json"
        ))
        .expect("the expectations")
    }

    fn list(value: &Value) -> impl Iterator<Item = &Value> {
        value.as_array().into_iter().flatten()
    }

    fn text(value: &Value) -> Option<String> {
        value.as_str().map(str::to_owned)
    }

    fn texts(value: &Value) -> Vec<String> {
        list(value).filter_map(text).collect()
    }

    fn found(one: &Value) -> Found {
        Found {
            host: text(&one["host"]).unwrap_or_default(),
            account: text(&one["account"]).unwrap_or_default(),
            active: one["active"] == true,
            authenticated: one["authenticated"] == true,
            error: text(&one["error"]),
            variable: text(&one["environmentVariable"]),
        }
    }

    fn change(one: &Value) -> Change {
        if let Some(on) = one["enabled"].as_bool() {
            Change::Enabled(on)
        } else if let Some(rule) = one["rule"].as_array() {
            Change::Rule {
                owner: rule[0] == "owners",
                name: text(&rule[1]).unwrap_or_default(),
                account: text(&rule[2]),
            }
        } else {
            Change::Account(text(&one["account"]))
        }
    }

    #[test]
    fn account_rules_are_the_web_apps() {
        let said = said();
        let identities: Vec<Identity> = list(&said["identities"])
            .map(|one| serde_json::from_value(one.clone()).expect("an identity"))
            .collect();
        let repositories = texts(&said["repositories"]);
        let changes: Vec<Change> = list(&said["changes"]).map(change).collect();
        for case in list(&said["account"]) {
            let logins: Vec<Found> = list(&case["found"]).map(found).collect();
            let grouped = groups(&logins);
            for (group, web) in grouped.iter().zip(list(&case["groups"])) {
                assert_eq!(group.active, text(&web["activeAccount"]));
                assert_eq!(group.selectable, texts(&web["selectable"]));
                let broken: Vec<String> = group.broken.iter().map(|one| one.0.clone()).collect();
                let theirs: Vec<String> = list(&web["broken"])
                    .filter_map(|one| text(&one["account"]))
                    .collect();
                assert_eq!(broken, theirs);
                assert_eq!(group.variable, text(&web["environmentVariable"]));
            }
            for one in list(&case["hosts"]) {
                let hosts = &one["hosts"];
                let listed = with_ruled_hosts(grouped.clone(), hosts);
                let mut names: Vec<String> = listed.iter().map(|one| one.host.clone()).collect();
                let mut theirs = texts(&one["listed"]);
                // The order of saved hosts is that of the settings object, which is not kept.
                names.sort();
                theirs.sort();
                assert_eq!(names, theirs, "{hosts}");
                for (web_host, web) in list(&one["listed"]).zip(list(&one["each"])) {
                    let group = listed
                        .iter()
                        .find(|one| web_host == one.host.as_str())
                        .expect("the host");
                    let choice = &hosts[&group.host];
                    for (at, repository) in repositories.iter().enumerate() {
                        assert_eq!(
                            effective(group, choice, repository),
                            text(&web["effective"][at]),
                            "{hosts} {repository}"
                        );
                        assert_eq!(
                            starting(group, choice, true, repository),
                            text(&web["starting"][at][0])
                        );
                        assert_eq!(
                            starting(group, choice, false, repository),
                            text(&web["starting"][at][1])
                        );
                    }
                    let (owners, projects) = candidates(&group.host, &identities, choice);
                    assert_eq!(owners, texts(&web["candidates"]["owners"]));
                    assert_eq!(projects, texts(&web["candidates"]["repositories"]));
                    let saved: Vec<Value> = rules(choice)
                        .into_iter()
                        .map(|(owner, name, account)| {
                            let kind = if owner { "owner" } else { "repository" };
                            json!({"kind": kind, "name": name, "account": account})
                        })
                        .collect();
                    assert_eq!(Value::Array(saved), web["overrides"]);
                }
                for (change, web) in changes.iter().zip(list(&one["changed"])) {
                    assert_eq!(
                        next_hosts(hosts, "github.com", change),
                        *web,
                        "{hosts} {change:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn saved_choices_are_read_as_the_web_app_reads_them() {
        let said = said();
        for case in list(&said["decoded"]) {
            assert_eq!(decoded_hosts(&case["saved"]), case["read"], "{case}");
        }
    }

    #[test]
    fn bound_scopes_are_the_web_apps() {
        let said = said();
        let offered: Vec<(String, String)> = list(&said["offered"])
            .filter_map(|one| Some((text(&one["key"])?, text(&one["name"])?)))
            .collect();
        for case in list(&said["binds"]) {
            let tracker = case["tracker"]["tracker"].as_str().expect("a tracker");
            let account = case["tracker"]["accountId"].as_str();
            for one in list(&case["bindings"]) {
                let current = Some(&one["current"]).filter(|one| !one.is_null());
                let now = bound(tracker, account, current);
                assert_eq!(now, texts(&one["bound"]));
                let options: Vec<Value> = scope_options(&offered, &now)
                    .into_iter()
                    .map(|(key, name, addable)| {
                        json!({"key": key, "name": name, "addable": addable})
                    })
                    .collect();
                assert_eq!(Value::Array(options), one["options"]);
                for pick in list(&one["picked"]) {
                    let next = binding(tracker, account, &now, &texts(&pick["picked"]));
                    assert_eq!(bind("p1", account, next).payload, pick["input"]);
                }
            }
        }
        let answer = json!({
            "bindings": {"p1": {"tracker": "linear", "scope": "ENG"}},
            "accountBindings": {"p2": {"tracker": "linear", "scope": "ENG", "accountId": "a2"}},
        });
        assert_eq!(Value::Object(bindings(&answer)), said["merged"]);
    }
}

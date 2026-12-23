//! What the branch can be compared with: the web app's `buildBaseRefChoices` over `vcs.listRefs`.

use serde_json::{Value, json};

/// The local or the remote refs of a folder whose name has `query` in it.
#[must_use]
pub fn payload(cwd: &str, remote: bool, query: &str) -> Value {
    let mut payload = json!({
        "cwd": cwd, "includeMatchingRemoteRefs": true,
        "refKind": if remote { "remote" } else { "local" }, "limit": 100,
    });
    if !query.trim().is_empty() {
        payload["query"] = json!(query.trim());
    }
    payload
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ref {
    pub name: String,
    /// The remote a remote ref is of.
    pub remote: Option<String>,
}

impl Ref {
    /// Its name without the remote's.
    fn branch(&self) -> &str {
        let after = self.remote.as_deref().and_then(|remote| {
            let after = self.name.strip_prefix(remote)?;
            after.strip_prefix('/')
        });
        after.unwrap_or(&self.name)
    }
}

#[must_use]
pub fn read(answer: &Value) -> Option<Vec<Ref>> {
    let refs = answer.get("refs")?.as_array()?;
    let one = |one: &Value| {
        Some(Ref {
            name: one["name"].as_str()?.to_owned(),
            remote: one["remoteName"].as_str().map(str::to_owned),
        })
    };
    Some(refs.iter().filter_map(one).collect())
}

/// One branch to compare with: here, on a remote, or both.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    pub label: String,
    pub local: Option<String>,
    pub remote: Option<String>,
}

impl Choice {
    /// What is taken when the choice is pressed, while `chosen` is the base: the remote one stays
    /// if it is the one that was taken.
    #[must_use]
    pub fn value(&self, chosen: Option<&str>) -> &str {
        match (&self.local, &self.remote) {
            (_, Some(remote)) if chosen == Some(remote) => remote,
            (Some(local), _) => local,
            (None, Some(remote)) => remote,
            (None, None) => &self.label,
        }
    }
}

/// The local branches, each with its remote one (`origin`'s first), then the remote ones that no
/// local branch has. The branch being compared, `head`, is not offered.
#[must_use]
pub fn choices(local: &[Ref], remote: &[Ref], head: Option<&str>) -> Vec<Choice> {
    let mut paired = vec![false; remote.len()];
    let mut choices: Vec<Choice> = { local.iter() }
        .filter(|one| Some(one.name.as_str()) != head)
        .map(|one| {
            let matches = || {
                let free = remote.iter().zip(&paired).enumerate();
                free.filter(|(_, (other, paired))| !**paired && other.branch() == one.name)
            };
            let origin =
                matches().find(|(_, (other, _))| other.remote.as_deref() == Some("origin"));
            let found = origin.or_else(|| matches().next()).map(|(index, _)| index);
            if let Some(index) = found {
                paired[index] = true;
            }
            Choice {
                label: one.name.clone(),
                local: Some(one.name.clone()),
                remote: found.map(|index| remote[index].name.clone()),
            }
        })
        .collect();
    let alone = remote.iter().zip(paired).filter(|(_, paired)| !paired);
    choices.extend(alone.map(|(one, _)| Choice {
        label: one.name.clone(),
        local: None,
        remote: Some(one.name.clone()),
    }));
    choices
}

/// Whether a choice has `query` in one of its names, in any case (`filterBaseRefChoices`).
#[must_use]
pub fn matches(choice: &Choice, query: &str) -> bool {
    let query = query.trim().to_lowercase();
    let names = [
        Some(&choice.label),
        choice.local.as_ref(),
        choice.remote.as_ref(),
    ];
    { names.iter().flatten() }.any(|name| name.to_lowercase().contains(&query))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refs(answer: Value) -> Vec<Ref> {
        read(&answer).expect("refs")
    }

    #[test]
    fn a_branch_and_its_remote_one_are_one_choice() {
        let local = refs(json!({"refs": [{"name": "main"}, {"name": "fog"}, {"name": "lamp"}]}));
        let remote = refs(json!({"refs": [
            {"name": "fork/main", "remoteName": "fork"},
            {"name": "origin/main", "remoteName": "origin"},
            {"name": "origin/tide", "remoteName": "origin"},
        ]}));
        let found = choices(&local, &remote, Some("fog"));
        let labels: Vec<&str> = found.iter().map(|one| one.label.as_str()).collect();
        assert_eq!(labels, ["main", "lamp", "fork/main", "origin/tide"]);
        assert_eq!(found[0].remote.as_deref(), Some("origin/main"));
        assert_eq!(found[1].remote, None);
        assert_eq!(found[0].value(None), "main");
        assert_eq!(found[0].value(Some("origin/main")), "origin/main");
        assert!(matches(&found[0], " ORIGIN/ma "));
        assert!(!matches(&found[1], "main"));
    }

    #[test]
    fn a_query_is_sent_only_when_there_is_one() {
        assert!(payload("/p", false, "  ").get("query").is_none());
        assert_eq!(payload("/p", true, " ti ")["query"], "ti");
        assert_eq!(payload("/p", true, "")["refKind"], "remote");
    }
}

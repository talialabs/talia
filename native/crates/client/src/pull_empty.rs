//! What an empty list of pull requests says: the narrowings in sentences
//! (`describePullRequestListFilters`), the search cut short, and the hosts to sign in to.

use crate::pull_list::{Involvement, ListState, Provider};
use crate::pull_query::Filters;
use crate::pull_review::{host_label, term};

/// The narrowings, one sentence each; `None` when nothing narrows the list.
#[must_use]
pub fn summary(
    state: ListState,
    involvement: Involvement,
    filters: &Filters,
    host: Option<&str>,
    project: Option<&str>,
) -> Option<String> {
    let mut said: Vec<String> = Vec::new();
    said.extend(match state {
        ListState::Open => None,
        ListState::All => Some("Any state is shown.".to_owned()),
        ListState::Closed => Some("State is closed.".to_owned()),
        ListState::Merged => Some("State is merged.".to_owned()),
    });
    said.extend(match involvement {
        Involvement::All => None,
        Involvement::Authored => Some("Only yours are shown.".to_owned()),
        Involvement::Reviewing => Some("Review is requested from you.".to_owned()),
    });
    let named = |value: &Option<String>| value.clone().filter(|value| !value.is_empty());
    said.extend(named(&filters.author).map(|author| format!("Author is {author}.")));
    let labels: Vec<&str> = filters
        .labels
        .iter()
        .flatten()
        .map(String::as_str)
        .collect();
    if !labels.is_empty() {
        let label = if labels.len() == 1 {
            "Label is"
        } else {
            "Labels are"
        };
        said.push(format!("{label} {}.", labels.join(", ")));
    }
    said.extend(match filters.draft.as_deref() {
        Some("only") => Some("Only drafts are shown.".to_owned()),
        Some("hide") => Some("Drafts are hidden.".to_owned()),
        _ => None,
    });
    said.extend(
        match filters.review.as_deref() {
            Some("approved") => Some("Review is approved."),
            Some("changes-requested") => Some("Changes are requested."),
            Some("review-required") => Some("Review is required."),
            Some("none") => Some("There are no reviews."),
            _ => None,
        }
        .map(str::to_owned),
    );
    said.extend(named(&filters.checks).map(|checks| {
        let how = if checks == "passing" {
            "passing"
        } else {
            "failing"
        };
        format!("Checks are {how}.")
    }));
    said.extend(host.map(|host| format!("Host is {host}.")));
    said.extend(project.map(|project| format!("Project is {project}.")));
    (!said.is_empty()).then(|| said.join(" "))
}

/// The search as a title says it: the first 48 letters.
#[must_use]
pub fn short_query(query: &str) -> String {
    if query.encode_utf16().count() <= 48 {
        return query.to_owned();
    }
    let mut shown = String::new();
    let mut length = 0;
    for letter in query.chars() {
        length += letter.len_utf16();
        if length > 48 {
            break;
        }
        shown.push(letter);
    }
    format!("{}…", shown.trim_end())
}

/// What to say where every host that answered is signed out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignIn {
    /// "GitHub and GitLab".
    pub hosts: String,
    /// The host's own words, where there is one host; else the sentence of the web app.
    pub words: String,
}

/// `Intl.ListFormat` with `conjunction`, in English.
fn listed(words: &[String]) -> String {
    match words {
        [] => String::new(),
        [one] => one.clone(),
        [one, other] => format!("{one} and {other}"),
        [first @ .., last] => format!("{}, and {last}", first.join(", ")),
    }
}

#[must_use]
pub fn sign_in(providers: &[Provider]) -> Option<SignIn> {
    let first = providers.first()?;
    if providers.iter().any(|one| one.configured) {
        return None;
    }
    let labels: Vec<String> = { providers.iter() }
        .map(|one| host_label(providers, &one.host, &one.kind))
        .collect();
    let mut plurals: Vec<String> = Vec::new();
    for one in providers {
        let plural = format!("{}s", term(&one.kind));
        if !plurals.contains(&plural) {
            plurals.push(plural);
        }
    }
    let hosts = listed(&labels);
    let detail = first.detail.clone().filter(|_| providers.len() == 1);
    let words = detail.unwrap_or_else(|| {
        let plurals = listed(&plurals);
        format!("Sign in to {hosts} on this server to see {plurals}.")
    });
    Some(SignIn { hosts, words })
}

/// The repositories that could not be read, when nothing else is there to show.
#[must_use]
pub fn unread(failures: &[crate::pull_list::Failure]) -> Option<String> {
    let first = failures.first()?;
    let said = format!("{}: {}", first.project_title, first.message);
    Some(if failures.len() == 1 {
        said
    } else {
        let count = failures.len();
        format!("{count} repositories could not be read. {said}")
    })
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    const EXPECTED: &str = include_str!("../tests/upstream/expected/pull_empty.json");

    fn text(value: &Value) -> Option<String> {
        value.as_str().map(str::to_owned)
    }

    #[test]
    fn pull_empty_says_what_the_web_app_says() {
        let expected: Value = serde_json::from_str(EXPECTED).expect("expectations");
        for case in expected["summaries"].as_array().expect("summaries") {
            let input = &case["input"];
            let filters: Filters =
                serde_json::from_value(input["filters"].clone()).expect("filters");
            let state = serde_json::from_value(input["state"].clone()).expect("state");
            let involvement =
                serde_json::from_value(input["involvement"].clone()).expect("involvement");
            let said = summary(
                state,
                involvement,
                &filters,
                text(&input["hostLabel"]).as_deref(),
                text(&input["projectLabel"]).as_deref(),
            );
            assert_eq!(said, text(&case["said"]), "{input}");
        }
        for case in expected["queries"].as_array().expect("queries") {
            let query = case["query"].as_str().expect("query");
            assert_eq!(Some(short_query(query)), text(&case["shown"]), "{query}");
        }
    }

    #[test]
    fn pull_empty_asks_to_sign_in_only_when_no_host_is_in() {
        let provider = |kind: &str, host: &str, configured| Provider {
            host: host.to_owned(),
            kind: kind.to_owned(),
            configured,
            ..Provider::default()
        };
        assert_eq!(sign_in(&[]), None);
        let one_in = [
            provider("github", "github.com", true),
            provider("gitlab", "gitlab.com", false),
        ];
        assert_eq!(sign_in(&one_in), None);
        let out = [
            provider("github", "github.com", false),
            provider("gitlab", "gitlab.com", false),
        ];
        let said = sign_in(&out).expect("signed out");
        assert_eq!(said.hosts, "GitHub and GitLab");
        assert_eq!(
            said.words,
            "Sign in to GitHub and GitLab on this server to see pull requests and merge requests."
        );
    }
}

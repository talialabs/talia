//! The artifacts of a pull request: what `pullRequests.artifacts` answers and where the host
//! shows them.

use serde::Deserialize;
use serde_json::{Value, json};

pub const READ: &str = "pullRequests.artifacts";

/// One page of them. An answer without the list is one that cannot be read, not an empty one.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Listing {
    pub items: Vec<Artifact>,
    pub has_next_page: bool,
    /// The one HTML report that was asked for.
    #[serde(default)]
    pub html: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Artifact {
    pub number: u64,
    pub name: String,
    pub author: Option<String>,
    pub commit_sha: Option<String>,
    /// A text, shown here.
    pub markdown: Option<String>,
    /// An HTML report, asked for when it is opened: it changes with this.
    #[serde(default)]
    pub html_updated_at: Option<String>,
}

impl Artifact {
    /// Whether there is something of it to show here; else a press shows it on the host.
    #[must_use]
    pub fn expandable(&self) -> bool {
        self.markdown.is_some() || self.html_updated_at.is_some()
    }

    /// The beginning of its commit, as it is written.
    #[must_use]
    pub fn commit(&self) -> Option<String> {
        let sha = self.commit_sha.as_deref()?;
        Some(sha.chars().take(7).collect()).filter(|short: &String| !short.is_empty())
    }
}

/// Where the host lists the artifacts of the pull request at `url` (`changeRequestArtifactsUrl`,
/// which only GitHub's own site has).
#[must_use]
pub fn address(provider: &str, url: &str) -> Option<String> {
    (provider == "github" && url.starts_with("https://github.com/"))
        .then(|| format!("{}/artifacts", url.trim_end_matches('/')))
}

/// What is asked: the page of the list, of the head that is shown, and at most one report.
#[must_use]
pub fn input(
    reference: &Value,
    page: u64,
    head: Option<&str>,
    report: Option<(u64, &str)>,
) -> Value {
    let mut input = reference.clone();
    input["page"] = json!(page);
    if let Some(head) = head.map(str::trim).filter(|head| !head.is_empty()) {
        input["headSha"] = json!(head);
    }
    if let Some((number, updated_at)) = report {
        input["html"] = json!({ "number": number, "updatedAt": updated_at });
    }
    input
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_github_has_a_page_of_artifacts() {
        let url = "https://github.com/harbour/lighthouse/pull/44/";
        assert_eq!(
            address("github", url).as_deref(),
            Some("https://github.com/harbour/lighthouse/pull/44/artifacts")
        );
        assert_eq!(address("gitlab", url), None);
        let elsewhere = "https://github.example/harbour/lighthouse/pull/44";
        assert_eq!(address("github", elsewhere), None);
    }

    #[test]
    fn a_report_is_asked_for_by_its_number_and_date() {
        let reference = json!({"projectId": "p", "number": 44});
        assert_eq!(
            input(&reference, 2, Some("abc"), Some((7, "then"))),
            json!({"projectId": "p", "number": 44, "page": 2, "headSha": "abc",
                "html": {"number": 7, "updatedAt": "then"}})
        );
        assert_eq!(
            input(&reference, 1, Some(""), None),
            json!({"projectId": "p", "number": 44, "page": 1})
        );
    }

    #[test]
    fn an_answer_without_a_list_is_not_an_empty_list() {
        assert!(serde_json::from_value::<Listing>(json!({})).is_err());
    }
}

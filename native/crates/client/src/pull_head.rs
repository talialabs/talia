//! The header of a pull request's page (`PullRequestDetailCrumbs`): where its repository is on the
//! host, and what the host is called.

/// The address of the repository, from the request's own (`link.repositoryUrl`): each forge's
/// request is its repository's address with its own words and the number after it.
#[must_use]
pub fn repository_url(url: &str) -> Option<&str> {
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return None;
    }
    let url = url.split(['?', '#']).next()?.trim_end_matches('/');
    let (at, number) = url.rsplit_once('/')?;
    if number.is_empty() || !number.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let (repository, word) = at.rsplit_once('/')?;
    if !matches!(
        word,
        "pull" | "pulls" | "pull-requests" | "pullrequest" | "merge_requests"
    ) {
        return None;
    }
    let repository = repository.strip_suffix("/-").unwrap_or(repository);
    Some(repository)
}

#[cfg(test)]
mod tests {
    use super::repository_url;

    #[test]
    fn a_requests_repository_is_its_address_without_the_request() {
        for (url, repository) in [
            (
                "https://github.com/Harbour/Lighthouse/pull/44",
                "https://github.com/Harbour/Lighthouse",
            ),
            (
                "https://gitlab.com/a/b/c/-/merge_requests/7",
                "https://gitlab.com/a/b/c",
            ),
            (
                "https://codeberg.org/a/b/pulls/3/",
                "https://codeberg.org/a/b",
            ),
            (
                "https://bitbucket.org/a/b/pull-requests/12?w=1",
                "https://bitbucket.org/a/b",
            ),
            (
                "https://dev.azure.com/o/p/_git/r/pullrequest/9#x",
                "https://dev.azure.com/o/p/_git/r",
            ),
        ] {
            assert_eq!(repository_url(url), Some(repository), "{url}");
        }
        for url in [
            "",
            "javascript:alert(1)/pull/4",
            "https://github.com/a/b",
            "https://github.com/a/b/issues/4",
            "https://github.com/a/b/pull/four",
        ] {
            assert_eq!(repository_url(url), None, "{url}");
        }
    }
}

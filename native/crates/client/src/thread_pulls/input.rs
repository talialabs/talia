//! What the user typed to link a pull request (`pullRequestLinkInput.ts`): an address, `42`,
//! `#42` or a forge's checkout command.

use super::identity::Identity;
use super::url;

/// What the dialog would link, or why it cannot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Resolved {
    Link {
        host: String,
        repository: String,
        number: u64,
        url: String,
    },
    Error(String),
}

/// The words after `words` at the start, each run of spaces counting as one.
fn after<'a>(text: &'a str, words: &[&str]) -> Option<&'a str> {
    let mut rest = text;
    for word in words {
        let start = rest.get(..word.len())?;
        if !start.eq_ignore_ascii_case(word) {
            return None;
        }
        let tail = &rest[word.len()..];
        rest = tail.trim_start();
        if rest.len() == tail.len() {
            return None;
        }
    }
    (!rest.is_empty()).then_some(rest)
}

/// The argument of `gh pr checkout`, `glab mr checkout` and the like.
fn checkout_argument(text: &str) -> Option<String> {
    const COMMANDS: &[&[&str]] = &[
        &["gh", "pr", "checkout"],
        &["gh", "pr", "co"],
        &["gh", "co"],
        &["origin", "pr", "checkout"],
        &["glab", "mr", "checkout"],
        &["cafe", "pr", "checkout"],
        &["src", "pr", "checkout"],
        &["fj", "pr", "checkout"],
        &["fj", "pr", "co"],
        &["gt", "pr", "checkout"],
        &["gt", "pr", "co"],
        &["tea", "pr", "checkout"],
        &["tea", "pr", "co"],
        &["tea", "pull", "checkout"],
        &["tea", "pull", "co"],
        &["tea", "pulls", "checkout"],
        &["tea", "pulls", "co"],
    ];
    if let Some(found) = COMMANDS.iter().find_map(|words| after(text, words)) {
        return Some(found.trim().to_owned());
    }
    // Azure names it by a flag or the first word that is none.
    let arguments = after(text, &["az", "repos", "pr", "checkout"])?;
    let parts: Vec<&str> = arguments.split_whitespace().collect();
    for (at, part) in parts.iter().enumerate() {
        if matches!(*part, "--id" | "-i") {
            return parts.get(at + 1).map(|&id| id.to_owned());
        }
        if let Some(id) = part.strip_prefix("--id=") {
            return (!id.is_empty()).then(|| id.to_owned());
        }
    }
    parts
        .iter()
        .find(|part| !part.starts_with('-'))
        .map(|&part| part.to_owned())
}

/// `parsePullRequestReference`: an address a forge reads, or the digits of a number.
#[must_use]
pub fn reference(input: &str) -> Option<String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }
    let normalized = checkout_argument(trimmed).unwrap_or_else(|| trimmed.to_owned());
    if normalized.is_empty() {
        return None;
    }
    if !normalized.contains(char::is_whitespace) && url::parse(&normalized).is_some() {
        return Some(normalized);
    }
    let digits = normalized.strip_prefix('#').unwrap_or(&normalized);
    url::positive(digits).map(|_| digits.to_owned())
}

/// `resolveLinkPullRequestInput`: `None` while what is typed names nothing. `project` is the
/// repository of the thread's project, which a bare number is one of.
#[must_use]
pub fn resolve(input: &str, project: Option<&Identity>) -> Option<Resolved> {
    let trimmed = input.trim();
    let parsed = if url::parse(trimmed).is_some() {
        trimmed.to_owned()
    } else {
        reference(input)?
    };
    let link = |found: url::Parsed, url: String| Resolved::Link {
        host: found.host,
        repository: found.repository,
        number: found.number,
        url,
    };
    if let Some(found) = url::parse(&parsed) {
        // GitCafe's older `/pull/` is written as it serves it now.
        let url = if found.forge == "gitcafe" {
            format!(
                "https://{}/{}/pulls/{}",
                found.host, found.repository, found.number
            )
        } else {
            parsed
        };
        return Some(link(found, url));
    }
    let number = url::positive(&parsed)?;
    let Some(project) = project.filter(|project| project.repository().is_some()) else {
        let words = "Paste the full pull request URL; this thread has no repository to resolve the \
                     number against.";
        return Some(Resolved::Error(words.to_owned()));
    };
    let built = project
        .pull_url(number)
        .and_then(|url| url::parse(&url).map(|found| (found, url)));
    Some(match built {
        Some((found, url)) => link(found, url),
        None => Resolved::Error(format!(
            "Paste a full URL; this project's host has no known {} URL.",
            project.singular()
        )),
    })
}

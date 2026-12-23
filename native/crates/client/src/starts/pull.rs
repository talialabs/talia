//! A thread from a pull request: what counts as a reference, the calls that resolve and check it
//! out, and the link of the thread to it. The web app's `PullRequestThreadDialog.tsx`,
//! `pullRequestLinkInput.ts` and the routes of its forge definitions, checked against that code by
//! `tests/upstream/pull_start.mjs`.

use serde_json::{Value, json};

use crate::commits::Term;
use crate::pull_list::{Entry, Listing};

/// How many open requests the list of refs offers.
pub const OFFERED: usize = 5;

/// A forge whose web address the dialog knows: its name and its word for a request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Forge {
    pub kind: &'static str,
    pub name: &'static str,
    pub term: Term,
    /// The host where its presentation wins over the folder's.
    public: Option<&'static str>,
}

const GITHUB: Forge = forge("github", "GitHub", Term::Pull, Some("github.com"));
const CURSOR: Forge = forge(
    "cursor-origin",
    "Cursor Origin",
    Term::Pull,
    Some(CURSOR_GIT_HOST),
);
const GITLAB: Forge = forge("gitlab", "GitLab", Term::Merge, Some("gitlab.com"));
const GITCAFE: Forge = forge("gitcafe", "GitCafe", Term::Pull, Some("git.cafe"));
const TANSTACK: Forge = forge(
    "tanstack-source",
    "TanStack Source",
    Term::Pull,
    Some("source.tanstack.com"),
);
const FORGEJO: Forge = forge("forgejo", "Forgejo", Term::Pull, Some("codeberg.org"));
const BITBUCKET: Forge = forge("bitbucket", "Bitbucket", Term::Pull, Some("bitbucket.org"));
const AZURE: Forge = forge("azure-devops", "Azure DevOps", Term::Pull, None);
const CURSOR_GIT_HOST: &str = "origin.cursor.com";

const ALL: [Forge; 8] = [
    GITHUB, CURSOR, GITLAB, GITCAFE, TANSTACK, FORGEJO, BITBUCKET, AZURE,
];

/// Whose mark stands before a link to a page of `host`: the forge whose public host it is, or
/// whose public host it is under (`findByPublicDomain`).
#[must_use]
pub fn forge_of_domain(host: &str) -> Option<&'static str> {
    let host = host.to_lowercase();
    let under = |public: &str| {
        host.strip_suffix(public)
            .is_some_and(|rest| rest.is_empty() || rest.ends_with('.'))
    };
    ALL.iter()
        .find(|one| one.public.is_some_and(under))
        .map(|one| one.kind)
}

const fn forge(
    kind: &'static str,
    name: &'static str,
    term: Term,
    public: Option<&'static str>,
) -> Forge {
    Forge {
        kind,
        name,
        term,
        public,
    }
}

/// A request's address, as the forge that claims it reads it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Address {
    pub forge: Forge,
    pub host: String,
    pub repository: String,
    pub number: u64,
}

/// What the dialog calls the forge and its requests: the address's own where it is on a public host
/// of another forge than the folder's (`PullRequestThreadDialog`), else the folder's.
#[must_use]
pub fn presentation(typed: &str, folder: Option<(&str, &str)>) -> (String, Term) {
    let address = reference(typed).and_then(|one| address(&one));
    let kind = folder.map(|(kind, _)| kind);
    if let Some(address) = address
        && address.forge.public == Some(address.host.as_str())
        && Some(address.forge.kind) != kind
    {
        return (address.forge.name.to_owned(), address.forge.term);
    }
    let Some((kind, name)) = folder else {
        return (GITHUB.name.to_owned(), GITHUB.term);
    };
    let known = ALL.iter().find(|one| one.kind == kind);
    let (label, term) = known.map_or(("source control", Term::Change), |one| (one.name, one.term));
    let name = if name.is_empty() { label } else { name };
    (name.to_owned(), term)
}

/// The words of the group and the row of the list of refs, and of the dialog.
#[must_use]
pub fn plural(term: Term) -> &'static str {
    match term {
        Term::Pull => "Pull requests",
        Term::Merge => "Merge requests",
        Term::Change => "Change requests",
    }
}

/// What stands between a command's words and its argument.
fn after<'a>(input: &'a str, word: &str) -> Option<&'a str> {
    let head = input.get(..word.len())?;
    let rest = &input[word.len()..];
    (head.eq_ignore_ascii_case(word) && rest.starts_with(char::is_whitespace))
        .then(|| rest.trim_start())
}

/// The argument of one of `commands`, each a list of words that may be said in turn.
fn argument<'a>(input: &'a str, commands: &[&[&str]]) -> Option<&'a str> {
    let found = commands
        .iter()
        .find_map(|words| words.iter().try_fold(input, |rest, word| after(rest, word)))?;
    let breaks = ['\n', '\r', '\u{2028}', '\u{2029}'];
    (!found.is_empty() && !found.contains(breaks)).then(|| found.trim())
}

/// `gh pr checkout 42` and its like (`checkoutCommandArgument`), in the forges' order.
fn command(input: &str) -> Option<&str> {
    const PLAIN: &[&[&[&str]]] = &[
        &[
            &["gh", "pr", "checkout"],
            &["gh", "pr", "co"],
            &["gh", "co"],
        ],
        &[&["origin", "pr", "checkout"]],
        &[&["glab", "mr", "checkout"]],
        &[&["cafe", "pr", "checkout"]],
        &[&["src", "pr", "checkout"]],
        &[
            &["fj", "pr", "checkout"],
            &["fj", "pr", "co"],
            &["gt", "pr", "checkout"],
            &["gt", "pr", "co"],
            &["tea", "pr", "checkout"],
            &["tea", "pr", "co"],
            &["tea", "pulls", "checkout"],
            &["tea", "pulls", "co"],
            &["tea", "pull", "checkout"],
            &["tea", "pull", "co"],
        ],
    ];
    if let Some(found) = PLAIN.iter().find_map(|commands| argument(input, commands)) {
        return Some(found);
    }
    // Azure names its request with `--id`, `-i` or as the first word that is no flag.
    let rest = argument(input, &[&["az", "repos", "pr", "checkout"]])?;
    let parts: Vec<&str> = rest.split_whitespace().collect();
    for (index, part) in parts.iter().enumerate() {
        if *part == "--id" || *part == "-i" {
            return parts.get(index + 1).copied();
        }
        if let Some(id) = part.strip_prefix("--id=") {
            return (!id.is_empty()).then_some(id);
        }
    }
    parts.into_iter().find(|part| !part.starts_with('-'))
}

/// What the server is asked to resolve (`parsePullRequestReference`): a request's address, its
/// number, or the command that checks it out; none for anything else.
#[must_use]
pub fn reference(typed: &str) -> Option<String> {
    let trimmed = typed.trim();
    let input = command(trimmed).unwrap_or(trimmed);
    if address(input).is_some() {
        return Some(input.to_owned());
    }
    let digits = input.strip_prefix('#').unwrap_or(input);
    let number = number(digits)?;
    (number > 0).then(|| digits.to_owned())
}

/// A positive number that JavaScript holds exactly.
fn number(digits: &str) -> Option<u64> {
    let plain = !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit());
    let number: u64 = digits.parse().ok().filter(|_| plain)?;
    (number <= 9_007_199_254_740_991).then_some(number)
}

struct Web {
    host: String,
    /// The host with a port of its own, else the host.
    authority: String,
    segments: Vec<String>,
}

fn web(value: &str) -> Option<Web> {
    let value = value.trim();
    let (scheme, rest) = value.split_once("://")?;
    let standard = match scheme.to_ascii_lowercase().as_str() {
        "http" => "80",
        "https" => "443",
        _ => return None,
    };
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, after) = rest.split_at(end);
    let path = &after[..after.find(['?', '#']).unwrap_or(after.len())];
    let authority = authority.rsplit('@').next()?.to_ascii_lowercase();
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) if port.bytes().all(|byte| byte.is_ascii_digit()) => {
            (host.to_owned(), port.to_owned())
        }
        _ => (authority.clone(), String::new()),
    };
    if host.is_empty() || host.contains(char::is_whitespace) || path.contains(char::is_whitespace) {
        return None;
    }
    let authority = if port.is_empty() || port == standard {
        host.clone()
    } else {
        format!("{host}:{port}")
    };
    Some(Web {
        host,
        authority,
        segments: path.split('/').skip(1).map(str::to_owned).collect(),
    })
}

/// `owner/…/name` before `marker`, and the number after it. `back` is how many segments the
/// marker has.
fn route(segments: &[String], marker: &[&str], least: usize, most: usize) -> Option<(String, u64)> {
    let width = marker.len();
    // The last marker wins, as a greedy pattern takes it.
    let at = (least..segments.len().saturating_sub(width))
        .rev()
        .filter(|at| *at <= most)
        .find(|at| {
            segments[*at..*at + width]
                .iter()
                .zip(marker)
                .all(|(have, want)| have == want)
                && number(&segments[at + width]).is_some_and(|number| number > 0)
        })?;
    let repository = &segments[..at];
    if repository.iter().any(String::is_empty) {
        return None;
    }
    let repository = repository.join("/").to_lowercase();
    Some((repository, number(&segments[at + width])?))
}

/// Who claims an address (`parseChangeRequestUrl`), in the registry's order of claims.
#[must_use]
pub fn address(value: &str) -> Option<Address> {
    let web = web(value)?;
    let host = web.host.as_str();
    let segments = web.segments.as_slice();
    let made = |forge: Forge, host: &str, (repository, number): (String, u64)| Address {
        forge,
        host: host.to_owned(),
        repository,
        number,
    };
    let pull = |marker: &[&str]| route(segments, marker, 2, 2);
    if matches!(host, "git.cafe" | "staging.git.cafe")
        && let Some(found) = pull(&["pull"]).or_else(|| pull(&["pulls"]))
    {
        return Some(made(GITCAFE, host, found));
    }
    if host == "source.tanstack.com"
        && let Some((repository, number)) = pull(&["pull"])
    {
        let repository = repository
            .trim_start_matches('@')
            .trim_start_matches("%40")
            .trim_end_matches(".private")
            .to_owned();
        return Some(made(TANSTACK, host, (repository, number)));
    }
    if matches!(host, "cursor.com" | "www.cursor.com")
        && segments.first().is_some_and(|first| first == "codebase")
        && let Some(found) = route(&segments[1..], &["pull"], 2, 2)
    {
        return Some(made(CURSOR, CURSOR_GIT_HOST, found));
    }
    // Azure's route has `_git` before the repository; the name after it is part of the path.
    if let Some((repository, number)) = route(segments, &["pullrequest"], 2, usize::MAX)
        && repository.split('/').rev().nth(1) == Some("_git")
    {
        // A legacy organization is its host's first name; it has one key with the new address.
        if let Some(organization) = host.strip_suffix(".visualstudio.com") {
            let repository = format!("{organization}/{repository}");
            return Some(made(AZURE, "dev.azure.com", (repository, number)));
        }
        return Some(made(AZURE, &web.authority, (repository, number)));
    }
    if segments.first().is_some_and(|first| first != "groups")
        && let Some(found) = route(segments, &["-", "merge_requests"], 2, usize::MAX)
    {
        return Some(made(GITLAB, host, found));
    }
    if let Some(found) = pull(&["pull"]) {
        return Some(made(GITHUB, host, found));
    }
    if let Some(found) = route(segments, &["pulls"], 2, usize::MAX) {
        return Some(made(FORGEJO, &web.authority, found));
    }
    let bitbucket = host == "bitbucket.org"
        || host.ends_with(".bitbucket.org")
        || host.split('.').any(|part| part == "bitbucket");
    if bitbucket && let Some(found) = pull(&["pull-requests"]) {
        return Some(made(BITBUCKET, host, found));
    }
    None
}

/// The command that links a thread to the request its draft checked out
/// (`planThreadPullRequestMutation`); none for an address no forge claims.
#[must_use]
pub fn link(thread: &str, url: &str) -> Option<Value> {
    let found = address(url)?;
    Some(json!({
        "type": "thread.pull-request.link",
        "threadId": thread,
        "host": found.host,
        "repository": found.repository,
        "number": found.number,
        "url": url,
        "source": "manual",
    }))
}

/// The payload of `pullRequests.list` for the open requests of a project.
#[must_use]
pub fn open_requests(project: &str) -> Value {
    json!({"state": "open", "projectId": project, "limit": OFFERED})
}

/// The requests of that answer that the list of refs offers for what was typed
/// (`buildBranchPickerItems`).
#[must_use]
pub fn offered(answer: &Value) -> Vec<Entry> {
    let listing: Listing = serde_json::from_value(answer.clone()).unwrap_or_default();
    listing.entries
}

/// Those of `entries` that are the project's, the first five, and match `typed`.
#[must_use]
pub fn matching<'a>(entries: &'a [Entry], project: &str, typed: &str) -> Vec<&'a Entry> {
    let typed = typed.trim().to_lowercase();
    entries
        .iter()
        .filter(|entry| entry.project_id == project)
        .take(OFFERED)
        .filter(|entry| {
            typed.is_empty()
                || entry.title.to_lowercase().contains(&typed)
                || entry.head_branch.to_lowercase().contains(&typed)
                || format!("#{}", entry.number).contains(&typed)
        })
        .collect()
}

/// The payload of `git.resolvePullRequest`.
#[must_use]
pub fn resolve(cwd: &str, reference: &str) -> Value {
    json!({"cwd": cwd, "reference": reference})
}

/// The payload of `git.preparePullRequestThread`. In a new worktree the thread is named, so that
/// the server runs the project's setup for it.
#[must_use]
pub fn prepare(cwd: &str, reference: &str, worktree: bool, thread: &str) -> Value {
    let mut payload = json!({
        "cwd": cwd,
        "reference": reference,
        "mode": if worktree { "worktree" } else { "local" },
    });
    if worktree {
        payload["threadId"] = json!(thread);
    }
    payload
}

/// A request as the server resolved it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Found {
    pub number: u64,
    pub title: String,
    pub url: String,
    pub base: String,
    pub head: String,
    pub state: String,
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

impl Found {
    /// From the `pullRequest` of an answer; none where it has no number.
    #[must_use]
    pub fn read(answer: &Value) -> Option<Self> {
        let pull = &answer["pullRequest"];
        Some(Self {
            number: pull["number"].as_u64()?,
            title: text(&pull["title"]),
            url: text(&pull["url"]),
            base: text(&pull["baseBranch"]),
            head: text(&pull["headBranch"]),
            state: text(&pull["state"]),
        })
    }
}

/// The checkout the server made for a thread.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Prepared {
    pub branch: String,
    /// None: it is the project's own folder.
    pub worktree: Option<String>,
    pub url: String,
    /// False when local commits or edits kept it from the request's newest commit.
    pub on_head: bool,
}

impl Prepared {
    #[must_use]
    pub fn read(answer: &Value) -> Option<Self> {
        Some(Self {
            branch: answer["branch"].as_str()?.to_owned(),
            worktree: answer["worktreePath"].as_str().map(str::to_owned),
            url: text(&answer["pullRequest"]["url"]),
            on_head: answer["isOnPullRequestHead"].as_bool().unwrap_or(true),
        })
    }
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    fn recorded() -> Value {
        serde_json::from_str(include_str!(
            "../../tests/upstream/expected/pull_start.json"
        ))
        .unwrap()
    }

    #[test]
    fn a_reference_is_what_the_web_app_takes_for_one() {
        for case in recorded()["references"].as_array().unwrap() {
            let typed = case["typed"].as_str().unwrap();
            assert_eq!(
                reference(typed).as_deref(),
                case["reference"].as_str(),
                "{typed:?}"
            );
        }
    }

    #[test]
    fn the_link_is_the_web_apps() {
        for case in recorded()["links"].as_array().unwrap() {
            let url = case["url"].as_str().unwrap();
            let mut found = link("t", url);
            if let Some(found) = &mut found {
                found.as_object_mut().unwrap().remove("type");
            }
            let expected = (!case["input"].is_null()).then(|| case["input"].clone());
            assert_eq!(found, expected, "{url}");
        }
    }

    #[test]
    fn the_words_are_the_web_apps() {
        for case in recorded()["words"].as_array().unwrap() {
            let folder = case["kind"]
                .as_str()
                .map(|kind| (kind, case["name"].as_str().unwrap_or_default()));
            let typed = case["typed"].as_str().unwrap();
            let (name, term) = presentation(typed, folder);
            assert_eq!(
                (name.as_str(), term.long()),
                (
                    case["provider"].as_str().unwrap(),
                    case["term"].as_str().unwrap()
                ),
                "{case}"
            );
        }
    }
}

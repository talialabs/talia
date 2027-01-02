//! What the servers say when they cannot read from a forge or a tracker, and the cause this app
//! tells from it. The sentences of talia's own server are read from its source, so that a new one
//! is seen here.

use std::collections::BTreeSet;
use std::path::Path;

use super::*;

const AZ: &str = "Run `az login` there, then retry.";
const GH: &str = "Run `gh auth login` there, then retry.";
const GLAB: &str = "Run `glab auth login` there, then retry.";
const FJ: &str = "Run `fj auth login` there, then retry.";
const FJ_MISSING: &str = "the Forgejo CLI (`fj`) or the Gitea CLI (`gt`)";
const AZ_MISSING: &str = "the Azure CLI (`az`) with its Azure DevOps extension";

/// As they are written where the server makes them; those of upstream's server, which an older or a
/// linked machine runs, are its own or the same.
#[rustfmt::skip]
const SAID: &[(&str, Cause)] = &[
    // GitHub.
    ("Could not reach GitHub at github.com.", Cause::Network),
    ("GitHub refused the credential for github.com. Run `gh auth login --hostname github.com` and retry.", Cause::SignedOut(GH)),
    ("No GitHub credential for github.com: set GH_TOKEN, or install the GitHub CLI and run `gh auth login`.", Cause::SignedOut(GH)),
    ("No GitHub credential for ada on github.com: run `gh auth login --hostname github.com` for that account or pick another in Settings → Source control & issues.", Cause::SignedOut(GH)),
    ("The GitHub CLI could not hand over a credential for github.com. Check `gh auth status` on the server.", Cause::SignedOut(GH)),
    ("The GitHub CLI did not hand over a credential for github.com within 10 seconds. The server may be overloaded; try again.", Cause::Busy),
    ("GitHub host github.com is turned off in Settings → Source control & issues.", Cause::Off),
    ("Could not refresh the T3 Code for GitHub sign-in for github.com. Check the server's connection to GitHub, or sign in again in Settings → Source control & issues.", Cause::SignedOut(SETTINGS)),
    ("Could not read the credential from the secret provider \"vault\". Unlock or fix it in Settings, then try again.", Cause::Locked),
    ("GitHub API rate limit exceeded.", Cause::Limited(None)),
    ("GitHub returned HTTP 502.", Cause::Silent),
    ("GitHub could not find the requested resource.", Cause::NotFound),
    ("GitHub could not find the requested resource, or the credential cannot see it. T3 Code used the server's environment token for github.com, which outranks the account picked in Settings. If another account can see it, change or unset that token.", Cause::NotFound),
    ("GitHub returned no login for the authenticated account.", Cause::SignedOut("")),
    ("GitHub returned an unreadable getPullRequestDiff response.", Cause::Unreadable),
    ("GitHub CLI is not installed.", Cause::NoProgram("the GitHub CLI (`gh`)")),
    ("GitHub authentication is unavailable. Sign in and retry.", Cause::SignedOut("")),
    ("No GitHub repository on github.com was found among this checkout's git remotes.", Cause::NoRemote),
    ("The diff cursor was not one this pull request handed out.", Cause::Changed),
    ("The diff for art/lamp.txt is too large to load.", Cause::TooLarge),
    ("GitHub's diff does not include art/lamp.txt.", Cause::Changed),
    // GitLab.
    ("GitLab CLI (`glab`) is required but not available on PATH.", Cause::NoProgram("the GitLab CLI (`glab`)")),
    ("GitLab CLI (`glab`) is required to browse change requests on this host. Install it from https://gitlab.com/gitlab-org/cli and reload.", Cause::NoProgram("the GitLab CLI (`glab`)")),
    ("GitLab CLI is not authenticated. Run `glab auth login` and retry.", Cause::SignedOut(GLAB)),
    ("Merge request not found.", Cause::NotFound),
    ("A commit's withheld files cannot be read one at a time.", Cause::Unsupported),
    ("GitLab CLI command failed.", Cause::Unknown),
    // Azure DevOps.
    ("Azure CLI (`az`) with the Azure DevOps extension is required. Install `az`, then run `az extension add --name azure-devops`.", Cause::NoProgram(AZ_MISSING)),
    ("Azure CLI (`az`) with the Azure DevOps extension is required but not available on PATH.", Cause::NoProgram(AZ_MISSING)),
    ("Azure CLI is not signed in. Run `az login` and retry.", Cause::SignedOut(AZ)),
    ("Azure CLI could not name the signed-in account. Run `az login` and retry.", Cause::SignedOut(AZ)),
    ("Azure DevOps CLI is not authenticated. Run `az devops login` and retry.", Cause::SignedOut("Run `az devops login` there, then retry.")),
    ("Pull request not found. Check the PR number or URL and try again.", Cause::NotFound),
    // Bitbucket.
    ("Failed to send the Bitbucket request.", Cause::Network),
    ("Your Bitbucket token can't access this repository or action.", Cause::Forbidden),
    ("Bitbucket isn't connected. Add your Bitbucket token in Settings → Source control & issues.", Cause::SignedOut(SETTINGS)),
    ("Bitbucket needs API credentials on the server. Add them in Settings → Source control & issues.", Cause::SignedOut(SETTINGS)),
    ("Bitbucket's rate limit was reached. Try again later.", Cause::Limited(None)),
    ("bitbucket requests to bitbucket.org are paused due to a rate limit. Retry later.", Cause::Limited(None)),
    ("Bitbucket returned invalid JSON for the requested resource.", Cause::Unreadable),
    // Forgejo.
    ("Install Forgejo CLI (`fj` 0.6 or later) or Gitea CLI (`gt` 2.0 or later) and retry.", Cause::NoProgram(FJ_MISSING)),
    ("The `gt` on this server's PATH is not the Gitea CLI. Install Forgejo CLI (`fj` 0.6 or later) or Gitea CLI (`gt` 2.0 or later) and retry.", Cause::NoProgram(FJ_MISSING)),
    ("Forgejo denied access. Check this server's `gt auth status` credentials and permissions.", Cause::Forbidden),
    ("No matching Forgejo login. Use `fj auth login`, `fj auth add-token`, or `gt auth login` for this server.", Cause::SignedOut(FJ)),
    ("Authenticate this server with `fj auth login`, `fj auth add-token`, or `gt auth login`.", Cause::SignedOut(FJ)),
    ("Could not reach https://git.invalid to verify the fj login.", Cause::Network),
    ("Forgejo TLS certificate is not trusted (SELF_SIGNED). If this server uses a private CA, add that CA to NODE_EXTRA_CA_CERTS.", Cause::Untrusted),
    ("Forgejo API request timed out.", Cause::Silent),
    ("Forgejo API request failed (HTTP 403). Check this server's fj credentials and permissions.", Cause::Forbidden),
    ("Forgejo diff exceeded the output limit.", Cause::TooLarge),
    ("Authenticate your Forgejo or Gitea server with `fj --host <server-url> auth add-token` on the T3 Code server. If fj is missing or unconfigured for that server, use `gt auth login`.", Cause::SignedOut(FJ)),
    // Cursor Origin, GitCafe and TanStack Source.
    ("Could not reach Cursor Origin.", Cause::Network),
    ("Cursor Origin CLI is not signed in. Run `origin auth login` and retry.", Cause::SignedOut("Run `origin auth login` there, then retry.")),
    ("Cursor Origin CLI (`origin`) is required but not available on PATH.", Cause::NoProgram("the Cursor Origin CLI (`origin`)")),
    ("No GitCafe credential for git.cafe: set CAFE_TOKEN, or install the GitCafe CLI and run `cafe auth login`.", Cause::SignedOut("Run `cafe auth login` there, then retry.")),
    ("GitCafe answered HTTP 503.", Cause::Silent),
    ("GitCafe changed the pull request revision. Refresh the diff.", Cause::Changed),
    ("GitCafe issues show every comment at once.", Cause::Unsupported),
    ("TanStack Source refused the server's credential. Run `src auth login --web` again, or replace the token saved in Settings.", Cause::SignedOut("Run `src auth login --web` there, then retry.")),
    ("This host cannot read one file of a change request's diff.", Cause::Unsupported),
    ("This host does not page review thread comments.", Cause::Unsupported),
    // Trackers, and the server itself.
    ("Jira could not be reached.", Cause::Network),
    ("Jira is not connected on this server.", Cause::SignedOut(SETTINGS)),
    ("Jira rejected the email or API token.", Cause::SignedOut(SETTINGS)),
    ("This Jira account is not allowed to do that.", Cause::Forbidden),
    ("Jira has no issue by that key, or this account cannot see it.", Cause::NotFound),
    ("Linear could not be reached.", Cause::Network),
    ("Linear rejected the API key.", Cause::SignedOut(SETTINGS)),
    ("This issue no longer exists.", Cause::NotFound),
    ("The stored credential could not be read.", Cause::Locked),
    ("The project list could not be read.", Cause::NoProject),
    ("The tool this tracker is read through is not installed or set up.", Cause::NoProgram("")),
    ("This tracker has no working credentials.", Cause::SignedOut("")),
    ("Issues cannot be browsed for this project yet.", Cause::Unsupported),
    ("The tool this host is read through is not installed or set up.", Cause::NoProgram("")),
    ("This host has no working credentials.", Cause::SignedOut("")),
    ("No project here is on git.invalid. Add any git.invalid project to read its change requests.", Cause::NoCheckout),
    ("harbour/lighthouse is not a project in T3 Code. Add it as a project to read its change requests.", Cause::NoCheckout),
    ("The signed-in account could not be verified.", Cause::SignedOut("")),
    ("Git could not authenticate with the remote. Check Git credentials or SSH access on the server, then retry.", Cause::SignedOut("")),
    ("Git could not reach the remote. Check the server's network connection and remote host, then retry.", Cause::Network),
    ("Git could not access the remote repository. Check the remote URL and repository permissions on the server.", Cause::Forbidden),
    ("Git command timed out.", Cause::Silent),
];

#[test]
fn each_sentence_of_a_server_has_its_cause() {
    let wrong = SAID.iter().filter_map(|(text, cause)| {
        let told = Cause::of(text);
        (told != *cause).then(|| format!("{told:?}, not {cause:?}: {text}"))
    });
    let wrong: Vec<String> = wrong.collect();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Where the server reads what this app says a cause of: diffs, their files, comments and issues.
/// What only changes something, signs in or makes a repository is not in here.
#[rustfmt::skip]
const READ: &[&str] = &[
    "talia-pull-requests/src/github/errors.rs", "talia-pull-requests/src/hosted/api.rs",
    "talia-pull-requests/src/hosted/login.rs", "talia-pull-requests/src/routing.rs",
    "talia-pull-requests/src/diff.rs", "talia-pull-requests/src/contents.rs",
    "talia-pull-requests/src/talk.rs", "talia-pull-requests/src/azure.rs",
    "talia-pull-requests/src/azure_page.rs", "talia-pull-requests/src/bitbucket.rs",
    "talia-pull-requests/src/bitbucket_page.rs", "talia-pull-requests/src/forgejo.rs",
    "talia-pull-requests/src/forgejo_fj.rs", "talia-pull-requests/src/forgejo_page.rs",
    "talia-pull-requests/src/gitcafe.rs", "talia-pull-requests/src/gitcafe_page.rs",
    "talia-pull-requests/src/gitlab.rs", "talia-pull-requests/src/gitlab_act.rs",
    "talia-pull-requests/src/gitlab_page.rs", "talia-pull-requests/src/origin.rs",
    "talia-pull-requests/src/origin_page.rs", "talia-pull-requests/src/tanstack.rs",
    "talia-pull-requests/src/tanstack_page.rs", "talia-issues/src/error.rs",
    "talia-issues/src/service.rs", "talia-issues/src/tracker.rs", "talia-issues/src/jira/api.rs",
    "talia-issues/src/jira/mod.rs", "talia-issues/src/linear/api.rs", "talia-issues/src/linear/mod.rs",
    "talia-issues/src/azure/mod.rs", "talia-issues/src/forgejo/mod.rs", "talia-issues/src/github/mod.rs",
    "talia-issues/src/gitlab/api.rs", "talia-issues/src/gitlab/mod.rs",
    "talia-issues/src/hosted/gitcafe.rs", "talia-issues/src/hosted/tanstack.rs", "talia-git/src/worktrees/remote.rs",
];

/// The sentences for which no cause is right, or only the one that no reason was given.
#[rustfmt::skip]
const WITHOUT: &[&str] = &[
    "A Bitbucket repository is addressed as workspace/repository.",
    "A Forgejo issue has no \"{state}\" state.",
    "A GitHub issue has no \"{state}\" state.",
    "A GitLab issue has no \"{state}\" state.",
    "A Jira issue has one assignee at most.",
    "A Jira label has no spaces: \"{label}\".",
    "A Linear issue has one assignee at most.",
    "A comment needs some text.",
    "A repository was named that GitHub cannot address.",
    "A review needs a summary or at least one comment.",
    "An Azure DevOps scope is named `organization/project`.",
    "An Azure DevOps work item has one assignee at most.",
    "Azure DevOps CLI command failed.",
    "Azure DevOps has no issue templates.",
    "Azure DevOps has no such reaction.",
    "Azure DevOps reactions go on comments only.",
    "Azure DevOps returned no branch or link for the pull request.",
    "Azure DevOps takes no label or assignee that starts with `@`.",
    "Close or merge merge request !{number} before deleting its source branch.",
    "Could not write the Azure DevOps request body.",
    "Cursor Origin CLI command failed.",
    "Cursor Origin was asked for something that has no usable name.",
    "Enter the Jira account's email.",
    "Enter the Jira site as yourteam.atlassian.net.",
    "Forgejo API request failed without an HTTP status.",
    "Forgejo API request failed.",
    "Forgejo CLI command failed.",
    "Forgejo found no label by one of the names given.",
    "Git could not update a local reference. Another Git operation or a stale lock may be blocking the fetch; check the repository on the server, then retry.",
    "Git found a broken local ref. Check the local repository on the server for a damaged or stray ref, then retry.",
    "GitCafe issues are read here, not changed.",
    "GitCafe serves owner/name repositories on git.cafe and staging.git.cafe.",
    "GitHub cannot change why a closed issue was closed. Reopen it, then close it again.",
    "GitHub did not apply the labels or assignees. Changing them needs triage access to the repository.",
    "GitLab CLI command failed.",
    "GitLab did not report a source project for merge request !{number}.",
    "GitLab does not let you delete this source branch. It may be protected, or you may not be able to push to it.",
    "GitLab has no such reaction.",
    "GitLab has no user named {assignee}.",
    "If another GitHub account can see it, pick that account in {SETTINGS}.",
    "Invalid Forgejo API path.",
    "It may have been done all the same; look at the pull request before trying again.",
    "Jira has no issue templates.",
    "Jira project {project} has no issue type this account can create.",
    "Jira serves no reactions.",
    "Linear did not apply the change.",
    "Linear did not create the issue.",
    "Linear has no label named \"{name}\" for this team.",
    "Linear refused the request.",
    "Multiple fj logins match this repository. Specify its full server URL.",
    "No Linear team has the key \"{scope}\".",
    "Nothing to change.",
    "Nothing was changed.",
    "One or more requested labels could not be found.",
    "Only a merged merge request can be reverted.",
    "Retry at {}.",
    "Several moves reach \"{state}\": {}. Name the move to make.",
    "Specify a Forgejo repository as owner/repository or its full server URL.",
    "Specify an Origin repository as owner/name or a Cursor Origin URL.",
    "T3 Code used its T3 Code for GitHub sign-in for {host}{as_account}, which reaches only repositories where the app is installed. Change how T3 Code signs in under {SETTINGS}.",
    "T3 Code used the server's environment token for {host}{as_account}, which outranks the account picked in {SETTINGS}. If another account can see it, change or unset that token.",
    "T3 Code used the token saved in Settings for {host}{as_account}. If another account can see it, replace the token in {SETTINGS}.",
    "T3 Code used {used} for {host}. If another account can see it, pick that account in {SETTINGS}.",
    "TanStack Source gave no clear answer. It may have been done; look there before trying again.",
    "TanStack Source has no issue templates.",
    "TanStack Source has no reactions.",
    "TanStack Source issue keys are numbers.",
    "TanStack Source issues have no \"{state}\" state.",
    "TanStack Source issues live in owner/name repositories.",
    "TanStack Source serves owner/name repositories on {HOST}.",
    "The GitHub issue request failed.",
    "The comment does not belong to the selected issue.",
    "The comment id names no Azure DevOps comment.",
    "The comment id names no Forgejo comment.",
    "The comment id names no GitLab note.",
    "The id is not one GitLab hands out.",
    "The issue tracker request failed.",
    "The named commit was not a commit sha.",
    "The named subject did not belong to the named pull request.",
    "The project has no label named {}.",
    "The project offers no work item type to file.",
    "The repository name is not valid.",
    "The response pointed at {0}, outside the configured Bitbucket.",
    "The source branch has new commits and was not deleted.",
    "The source branch is its project's default branch and cannot be deleted here.",
    "This description holds formatting Markdown cannot keep, such as attachments, mentions, panels or colored text. Edit it in Jira.",
    "This issue belongs to a repository outside the selected project and cannot be changed from here.",
    "This issue's workflow has no move to \"{state}\" from \"{}\".",
    "This merge request landed as several commits, so there is no single commit to revert.",
    "This repository has no \"{state}\" issue status.",
    "This team's workflow has no \"{state}\" state.",
    "This work item has no \"{state}\" state.",
    "Until then T3 Code's own features stay broken for this repository, even if gh in a shell works, so the user needs to know.",
    "{key} does not belong to Jira project {project}.",
    "{key} is not in a Service Management project, so it has no internal notes.",
    "{product} lives on {hosts}, not {host}.",
    "{} belongs to Linear team {}, not {team}.",
];

/// Every string of a source file that is a sentence, tests and comments left out.
fn sentences(source: &str, into: &mut BTreeSet<String>) {
    let source = source
        .split("#[cfg(test)]\nmod ")
        .next()
        .unwrap_or_default();
    let code = source
        .lines()
        .filter(|line| !line.trim_start().starts_with("//"));
    let code = code.collect::<Vec<_>>().join("\n");
    let string = Regex::new(r#"(?s)"((?:[^"\\]|\\.)*)""#).expect("a pattern");
    let broken = Regex::new(r"\\\n\s*").expect("a pattern");
    for found in string.captures_iter(&code) {
        let text = broken.replace_all(&found[1], "").replace("\\\"", "\"");
        let begins =
            text.starts_with(|first: char| first.is_ascii_uppercase() || "{`".contains(first));
        if begins && text.ends_with('.') && text.matches(' ').count() > 1 && !text.contains('\n') {
            into.insert(
                text.replace("HTTP {status}", "HTTP 502")
                    .replace("HTTP {}", "HTTP 502"),
            );
        }
    }
}

#[test]
fn no_sentence_of_the_server_is_without_a_cause_unseen() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../crates");
    let mut said = BTreeSet::new();
    for file in READ {
        let source = std::fs::read_to_string(crates.join(file)).expect(file);
        sentences(&source, &mut said);
    }
    assert!(
        said.contains("Could not reach GitHub at {host}."),
        "{said:?}"
    );
    let without = said.iter().map(String::as_str);
    let without: Vec<&str> = without
        .filter(|one| Cause::of(one) == Cause::Unknown)
        .collect();
    let new: Vec<_> = without
        .iter()
        .filter(|one| !WITHOUT.contains(one))
        .collect();
    assert!(
        new.is_empty(),
        "give each a cause, or put it into WITHOUT: {new:#?}"
    );
    let gone: Vec<_> = WITHOUT
        .iter()
        .filter(|one| !without.contains(one))
        .collect();
    assert!(
        gone.is_empty(),
        "no longer said, or with a cause now: {gone:#?}"
    );
}

#[test]
fn a_cause_that_is_known_is_told_in_this_apps_words() {
    for (raw, cause) in [
        ("gh: Bad credentials (HTTP 401)", Cause::SignedOut("")),
        (
            "Run `gh auth login --hostname github.com`.",
            Cause::SignedOut(GH),
        ),
        (
            "GitHub CLI failed: API rate limit exceeded (HTTP 403)",
            Cause::Limited(None),
        ),
        (
            "Reads of a/b are paused due to a rate limit. Retry at 2026-12-21T13:00:00.000Z.",
            Cause::Limited(millis("2026-12-21T13:00:00.000Z")),
        ),
        ("HTTP/2 403", Cause::Forbidden),
        (
            "Resource not accessible by personal access token",
            Cause::Forbidden,
        ),
        ("gh: Not Found (HTTP 404)", Cause::NotFound),
        (
            "GitHub cannot find a/b and/or its pull request.",
            Cause::NotFound,
        ),
        (
            "Pull request operation diff failed: HTTP 502",
            Cause::Silent,
        ),
        ("status code: 503", Cause::Silent),
        ("could not resolve host: github.com", Cause::Network),
        ("dial tcp 10.0.0.1:443: connection refused", Cause::Network),
        ("gh: command not found", Cause::NoProgram("")),
        (
            "The tool this tracker is read through is not installed or set up.",
            Cause::NoProgram(""),
        ),
        ("unknown flag: --json", Cause::OldProgram),
        (
            "failed to run git: fatal: not a git repository",
            Cause::NoRepository,
        ),
        (
            "Sorry, the diff exceeded the maximum number of lines (HTTP 406)",
            Cause::TooLarge,
        ),
        ("Pull request 403 is odd", Cause::Unknown),
    ] {
        assert_eq!(Cause::of(raw), cause, "{raw}");
    }
    assert!(millis("2026-12-21T13:00:00.000Z").is_some());
    let tracker = Cause::Limited(None).words("the tracker");
    assert_eq!(tracker, "The tracker takes no more requests for now.");
}

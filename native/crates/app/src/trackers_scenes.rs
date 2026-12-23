//! Made-up tools and tracker accounts, for pictures and tests.

use serde_json::{Value, json};
use talia_native_client::{Action, Event, Refusal, trackers};

use crate::app::settings::Page;
use crate::app::trackers::{Removal, Target};
use crate::app::{App, Main, Server};
use crate::settings_scenes;

/// Answers the newest request of this method.
pub fn answer(main: &mut Main, method: &str, value: Result<Value, Refusal>) {
    let Server::Scripted(actions) = &main.server else {
        return;
    };
    let number = actions.iter().rev().find_map(|action| match action {
        Action::Call { number, call } if call.method == method => Some(*number),
        _ => None,
    });
    if let Some(number) = number {
        main.heard(Event::Answered {
            number,
            answer: value,
        });
    }
}

fn some(value: &str) -> Value {
    json!({"_tag": "Some", "value": value})
}

fn none() -> Value {
    json!({"_tag": "None"})
}

/// What a server with `git`, a signed-in `gh` and no `glab` finds.
#[must_use]
pub fn found() -> Value {
    json!({
        "versionControlSystems": [
            {"kind": "git", "label": "Git", "executable": "git", "implemented": true,
             "status": "available", "version": some("git version 2.51.0"), "installHint": ""},
            {"kind": "jj", "label": "Jujutsu", "executable": "jj", "implemented": false,
             "status": "missing", "version": none(), "installHint": "Install Jujutsu."}],
        "sourceControlProviders": [
            {"kind": "github", "label": "GitHub", "executable": "gh", "status": "available",
             "version": some("gh version 2.90.0"), "installHint": "",
             "auth": {"status": "authenticated", "account": some("octo-keeper"),
                      "host": some("github.com"), "detail": none(),
                      "accounts": [{"host": "github.com", "account": "octo-keeper",
                                    "active": true, "authenticated": true}]}},
            {"kind": "gitlab", "label": "GitLab", "executable": "glab", "status": "missing",
             "version": none(), "installHint": "Install the GitLab command-line tool (`glab`).",
             "auth": {"status": "unknown", "account": none(), "detail": none()}},
            {"kind": "bitbucket", "label": "Bitbucket", "status": "available",
             "version": none(), "installHint": "",
             "auth": {"status": "unauthenticated", "account": none(), "detail": none()}}],
    })
}

/// Linear with two accounts and Jira with none.
#[must_use]
pub fn accounts() -> Value {
    let linear = json!({"label": "API key", "helpUrl": "https://linear.example/key"});
    let jira = json!({"label": "API token", "fields": [
        {"key": "site", "label": "Site", "placeholder": "harbour.atlassian.net"},
        {"key": "email", "label": "Email", "placeholder": "you@example.com"}]});
    json!({
        "trackers": [
            {"tracker": "linear", "displayName": "Linear", "credential": linear, "connected": true,
             "account": "mira@example.com", "workspace": "Harbour"},
            {"tracker": "jira", "displayName": "Jira", "credential": jira, "connected": false,
             "account": null}],
        "accounts": [
            {"tracker": "linear", "accountId": "a2", "displayName": "Linear",
             "credential": linear, "connected": true, "account": null,
             "detail": "Linear did not accept the key."}],
    })
}

/// The page, with the server's answers in.
pub fn page(app: &mut App, dark: bool) {
    settings_scenes::limits(app, dark, 46);
    if let Some(main) = app.main_mut() {
        let mut config = settings_scenes::config(46);
        config["settings"]["sourceControlHosts"] =
            json!({"github": {"tokens": {"github.com": "••••••"}}});
        config["environment"]["capabilities"]["issueTrackerAccounts"] = json!(true);
        main.set_config(&config);
        main.open_settings(Page::SourceControl);
        main.may_write_trackers(Some(true));
        answer(main, trackers::DISCOVER, Ok(found()));
        answer(main, trackers::LIST, Ok(accounts()));
    }
}

/// GitHub's form open.
pub fn host(app: &mut App, dark: bool) {
    page(app, dark);
    if let Some(main) = app.main_mut() {
        main.toggle_tracker_form(Target::Host("github"));
    }
}

/// Bitbucket's form open, with an API token saved.
pub fn fields(app: &mut App, dark: bool) {
    page(app, dark);
    if let Some(main) = app.main_mut() {
        let mut config = main.server_config().value().clone();
        config["settings"]["sourceControlHosts"]["bitbucket"] =
            json!({"apiToken": "••••••", "email": "mira@example.com"});
        main.set_config(&config);
        main.toggle_tracker_form(Target::Host("bitbucket"));
    }
}

/// The question before the first Linear account goes.
pub fn removal(app: &mut App, dark: bool) {
    page(app, dark);
    if let Some(main) = app.main_mut() {
        let first = main.tracker_accounts().and_then(|all| all.first());
        if let Some(removal) = first.map(Removal::of) {
            main.ask_forget(removal);
        }
    }
}

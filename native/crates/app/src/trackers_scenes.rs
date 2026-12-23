//! Made-up tools and tracker accounts, for pictures and tests.

use std::sync::Arc;

use serde_json::{Value, json};
use talia_native_client::thread_pulls::identity::Identity;
use talia_native_client::{Action, Event, Refusal, app_sign_in, trackers};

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
             "status": "available", "version": some("git version 2.51.0"), "installHint": "Installed."},
            {"kind": "jj", "label": "Jujutsu", "executable": "jj", "implemented": false,
             "status": "missing", "version": none(), "installHint": "Install Jujutsu."}],
        "sourceControlProviders": [
            {"kind": "github", "label": "GitHub", "executable": "gh", "status": "available",
             "version": some("gh version 2.90.0"), "installHint": "Installed.",
             "auth": {"status": "authenticated", "account": some("octo-keeper"),
                      "host": some("github.com"), "detail": none(),
                      "accounts": [{"host": "github.com", "account": "octo-keeper",
                                    "active": true, "authenticated": true}]}},
            {"kind": "gitlab", "label": "GitLab", "executable": "glab", "status": "missing",
             "version": none(), "installHint": "Install the GitLab command-line tool (`glab`).",
             "auth": {"status": "unknown", "account": none(), "detail": none()}},
            {"kind": "bitbucket", "label": "Bitbucket", "status": "available",
             "version": none(), "installHint": "Installed.",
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
        // The scene's server has just connected, so the settings are read again.
        let settings = main.server_config().settings().clone();
        answer(main, "server.getSettings", Ok(settings));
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

/// Gives the projects the repository each is a checkout of.
pub(crate) fn checkouts(main: &mut Main) {
    let shell = Arc::make_mut(&mut main.view.shell);
    for (at, project) in shell.projects.iter_mut().enumerate() {
        let name = if at == 0 { "tide-tables" } else { "buoys" };
        Arc::make_mut(project).repository_identity = Some(Identity {
            canonical_key: format!("github.com/harbour/{name}"),
            provider: Some("github".to_owned()),
            owner: Some("harbour".to_owned()),
            name: Some(name.to_owned()),
            ..Identity::default()
        });
    }
}

/// What a server with two `gh` logins and one that stopped working finds.
#[must_use]
pub fn two_logins() -> Value {
    let mut found = found();
    let login = |account: &str, active: bool, authenticated: bool| {
        json!({"host": "github.com", "account": account, "active": active,
               "authenticated": authenticated})
    };
    found["sourceControlProviders"][0]["auth"]["accounts"] = json!([
        login("octo-keeper", true, true),
        login("mira-works", false, true),
        login("old-mira", false, false),
    ]);
    found
}

/// GitHub's rules open, with two logins and a rule for one owner.
pub fn rules(app: &mut App, dark: bool) {
    page(app, dark);
    if let Some(main) = app.main_mut() {
        checkouts(main);
        let mut config = main.server_config().value().clone();
        config["settings"]["sourceControlHosts"]["github"]["hosts"] =
            json!({"github.com": {"enabled": true, "owners": {"harbour": "mira-works"}}});
        main.set_config(&config);
        main.scan_tools();
        answer(main, trackers::DISCOVER, Ok(two_logins()));
        main.toggle_tracker_form(Target::Host("github"));
    }
}

/// Linear's accounts with teams to bind, and the first project bound to one.
#[must_use]
pub fn teams(projects: &[String]) -> Value {
    let mut all = accounts();
    all["trackers"][0]["scopes"] =
        json!([{"key": "TIDE", "name": "Tides"}, {"key": "BUOY", "name": "Buoys"}]);
    all["trackers"][0]["scopeNoun"] = json!("team");
    if let Some(first) = projects.first() {
        all["bindings"] = json!({ first: {"tracker": "linear", "scope": "TIDE"} });
    }
    all
}

/// The first Linear account open, with its projects.
pub fn bindings(app: &mut App, dark: bool) {
    page(app, dark);
    if let Some(main) = app.main_mut() {
        let projects: Vec<String> = main
            .view
            .shell
            .projects
            .iter()
            .map(|p| p.id.clone())
            .collect();
        main.read_accounts();
        answer(main, trackers::LIST, Ok(teams(&projects)));
        main.toggle_tracker_form(Target::Account("linear:".to_owned()));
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

/// What a server with the GitHub App finds.
#[must_use]
pub fn with_app() -> Value {
    let mut found = found();
    found["sourceControlProviders"][0]["appSignIn"] = json!(true);
    found
}

/// The code a made-up sign-in asks for.
#[must_use]
pub fn prompt() -> Value {
    json!({"userCode": "WDJB-MJHT", "verificationUri": "https://github.com/login/device",
           "expiresAt": 1_798_045_200_000_u64})
}

/// Puts these GitHub settings in place.
fn github_settings(main: &mut Main, github: Value) {
    let mut config = main.server_config().value().clone();
    config["settings"]["sourceControlHosts"] = json!({ "github": github });
    main.set_config(&config);
}

/// GitHub's form open, on a server with the app and no token saved.
pub fn sign_in(app: &mut App, dark: bool) {
    page(app, dark);
    if let Some(main) = app.main_mut() {
        github_settings(main, json!({}));
        main.scan_tools();
        answer(main, trackers::DISCOVER, Ok(with_app()));
        main.toggle_tracker_form(Target::Host("github"));
    }
}

/// The code is there to be typed on GitHub.
pub fn sign_in_waiting(app: &mut App, dark: bool) {
    sign_in(app, dark);
    if let Some(main) = app.main_mut() {
        main.start_app_sign_in();
        answer(main, app_sign_in::START, Ok(prompt()));
    }
}

/// GitHub took the code.
pub fn signed_in(app: &mut App, dark: bool) {
    sign_in(app, dark);
    if let Some(main) = app.main_mut() {
        github_settings(main, json!({"signIns": {"github.com": "••••••"}}));
    }
}

/// The code ran out.
pub fn sign_in_failed(app: &mut App, dark: bool) {
    sign_in_waiting(app, dark);
    if let Some(main) = app.main_mut() {
        let text = json!({"_tag": "SourceControlSignInError", "provider": "github",
            "host": "github.com", "reason": "expired",
            "detail": "The sign-in code expired. Start again."});
        let refused = Refusal {
            tag: "SourceControlSignInError".to_owned(),
            text: text.to_string(),
        };
        answer(main, app_sign_in::WAIT, Err(refused));
    }
}

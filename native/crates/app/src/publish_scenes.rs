//! "Publish repository" in the states it is looked at in.

use rune::TextEdit;
use serde_json::{Value, json};
use talia_native_client::publish;
use talia_native_client::{Action, Event};

use crate::app::{App, Main, Server};
use crate::scenes;

/// A repository with a commit and no place to push to.
fn unpublished(app: &mut App, dark: bool) {
    scenes::git(app, dark);
    let Some(main) = app.main_mut() else { return };
    main.heard_git(&json!({"_tag": "snapshot",
        "local": {"isRepo": true, "refName": "main", "isDefaultRef": true,
            "hasPrimaryRemote": false, "hasWorkingTreeChanges": false,
            "workingTree": {"files": []}},
        "remote": {"hasUpstream": false, "aheadCount": 2, "behindCount": 0}}));
}

/// Answers the latest request of this method.
fn answer(main: &mut Main, method: &str, value: Value) {
    let Server::Scripted(actions) = &main.server else {
        return;
    };
    let asked = actions.iter().rev().find_map(|action| match action {
        Action::Call { number, call } if call.method == method => Some(*number),
        _ => None,
    });
    if let Some(number) = asked {
        main.heard(Event::Answered {
            number,
            answer: Ok(value),
        });
    }
}

pub(crate) fn menu(app: &mut App, dark: bool) {
    unpublished(app, dark);
    if let Some(main) = app.main_mut() {
        main.toggle_git_menu();
    }
}

/// The dialog with GitHub signed in, GitLab not, and a name typed.
pub(crate) fn form(app: &mut App, dark: bool) {
    unpublished(app, dark);
    let Some(main) = app.main_mut() else { return };
    let mut config = main.server_config().value().clone();
    config["settings"]["offeredSourceControlProviders"] = json!({"github": true, "gitlab": true});
    main.set_config(&config);
    main.open_publish_dialog();
    let account = json!({"_tag": "Some", "value": "keeper"});
    let none = json!({"_tag": "None"});
    answer(
        main,
        publish::DISCOVER,
        json!({"sourceControlProviders": [
            {"kind": "github", "label": "GitHub", "status": "available",
                "installHint": "Install gh.",
                "auth": {"status": "authenticated", "account": account, "host": none,
                    "detail": none}},
            {"kind": "gitlab", "label": "GitLab", "status": "available",
                "installHint": "Install glab.",
                "auth": {"status": "unauthenticated", "account": none, "host": none,
                    "detail": none}},
        ]}),
    );
    if let Some(dialog) = &mut main.publish.dialog {
        dialog.name = TextEdit::new("lighthouse".to_owned());
    }
}

/// What it says once the repository is made and the branch pushed.
pub(crate) fn done(app: &mut App, dark: bool) {
    form(app, dark);
    let Some(main) = app.main_mut() else { return };
    main.submit_publish();
    answer(
        main,
        publish::PUBLISH,
        json!({"repository": {"provider": "github", "nameWithOwner": "keeper/lighthouse",
                "url": "https://github.com/keeper/lighthouse",
                "sshUrl": "git@github.com:keeper/lighthouse.git"},
            "remoteName": "origin", "remoteUrl": "git@github.com:keeper/lighthouse.git",
            "branch": "main", "status": "pushed"}),
    );
}

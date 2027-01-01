//! "Publish repository": what is said before the press, one press one repository, and what a lost
//! answer says.

use rune::{Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::settings::Page;
use talia_native::app::{App, Main};
use talia_native::usage_scenes::sessions_asked;
use talia_native_client::attached::File;
use talia_native_client::client::{Event, NOT_CONNECTED};
use talia_native_client::{Action, NOT_REACHED, Refusal};

use crate::window::{actions, main_of};
use crate::{scene, settle};

fn press(runtime: &mut Runtime<App>, key: &str) {
    assert!(runtime.find(key).is_some(), "no {key}");
    runtime.click(key);
    settle(runtime);
}

fn says(runtime: &Runtime<App>, words: &str) -> bool {
    let mut names = runtime.elements().into_iter();
    names.any(|one| one.accessible_name.is_some_and(|name| name.contains(words)))
}

/// The requests of this method, with their numbers.
fn sent(runtime: &Runtime<App>, method: &str) -> Vec<(u64, Value)> {
    let calls = actions(runtime).iter().filter_map(|action| match action {
        Action::Call { number, call } if call.method == method => {
            Some((*number, call.payload.clone()))
        }
        _ => None,
    });
    calls.collect()
}

fn answer(runtime: &mut Runtime<App>, number: u64, answer: Result<Value, Refusal>) {
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("the main screen");
        main.heard(Event::Answered { number, answer });
    });
    settle(runtime);
}

const PUBLISH: &str = "sourceControl.publishRepository";

fn published() -> Value {
    json!({"repository": {"provider": "github", "nameWithOwner": "keeper/lighthouse",
            "url": "https://github.com/keeper/lighthouse", "sshUrl": "git@github.com:keeper/lighthouse.git"},
        "remoteName": "origin", "remoteUrl": "git@github.com:keeper/lighthouse.git", "branch": "main", "status": "pushed"})
}

#[test]
fn a_folder_without_a_remote_offers_publishing_from_both_buttons() {
    let mut runtime = scene("publish-menu");
    press(&mut runtime, "git-publish");
    assert!(runtime.find("publish-dialog").is_some());
    press(&mut runtime, "publish-cancel");
    assert!(runtime.find("publish-dialog").is_none());
    press(&mut runtime, "git-push-button");
    assert!(runtime.find("publish-dialog").is_some());
    // One with a remote has no such row.
    assert!(scene("git-menu").find("git-publish").is_none());
}

#[test]
fn the_place_is_said_before_the_press_and_one_press_publishes_once() {
    let mut runtime = scene("publish");
    assert!(says(
        &runtime,
        "Creates a private repository at github.com/keeper/lighthouse"
    ));
    assert!(sent(&runtime, PUBLISH).is_empty());
    press(&mut runtime, "publish-submit");
    runtime.click("publish-submit");
    settle(&mut runtime);
    let calls = sent(&runtime, PUBLISH);
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0].1,
        json!({"cwd": "/work/lighthouse", "provider": "github",
            "repository": "github.com/keeper/lighthouse", "visibility": "private",
            "remoteName": "origin", "protocol": "ssh"})
    );
    // Closed and opened again: it is still on its way, and cannot be sent twice.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.close_publish_dialog();
        main.open_publish_dialog();
    });
    settle(&mut runtime);
    assert!(says(&runtime, "Publishing keeper/lighthouse"));
    runtime.update(|app, _| {
        app.main_mut().expect("the main screen").submit_publish();
    });
    assert_eq!(sent(&runtime, PUBLISH).len(), 1);
    answer(&mut runtime, calls[0].0, Ok(published()));
    assert!(says(&runtime, "Open on GitHub"));
}

#[test]
fn an_outcome_with_the_dialog_closed_is_told() {
    let mut runtime = scene("publish");
    press(&mut runtime, "publish-submit");
    let number = sent(&runtime, PUBLISH)[0].0;
    runtime.update(|app, _| {
        app.main_mut()
            .expect("the main screen")
            .close_publish_dialog();
    });
    answer(&mut runtime, number, Ok(published()));
    assert!(says(&runtime, "Repository published"));
}

#[test]
fn a_lost_answer_says_it_may_have_been_made() {
    let mut runtime = scene("publish");
    press(&mut runtime, "publish-submit");
    let number = sent(&runtime, PUBLISH)[0].0;
    let lost = Refusal {
        tag: NOT_REACHED.to_owned(),
        text: "The connection closed.".to_owned(),
    };
    answer(&mut runtime, number, Err(lost));
    assert!(says(
        &runtime,
        "No answer came; the repository keeper/lighthouse may have been created."
    ));
}

const UNFINISHED: &str = "The source control operation could not be completed.";

fn refusal(words: &str) -> Refusal {
    Refusal {
        tag: "SourceControlRepositoryError".to_owned(),
        text: json!({ "detail": words }).to_string(),
    }
}

fn change(runtime: &mut Runtime<App>, change: impl FnOnce(&mut Main) + 'static) {
    runtime.update(move |app, _| change(app.main_mut().expect("the main screen")));
    settle(runtime);
}

fn type_in(runtime: &mut Runtime<App>, words: &str) {
    for letter in words.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(runtime);
}

/// The folder's state as the server's stream says it.
fn git(runtime: &mut Runtime<App>, branch: Option<&'static str>, remote: bool) {
    change(runtime, move |main| {
        main.heard_git(&json!({"_tag": "snapshot",
            "local": {"isRepo": true, "refName": branch, "isDefaultRef": true,
                "hasPrimaryRemote": remote, "hasWorkingTreeChanges": false,
                "workingTree": {"files": []}},
            "remote": {"hasUpstream": false, "aheadCount": 0, "behindCount": 0}}));
    });
}

/// GitHub signed in as "keeper" and GitLab as "tender".
fn hosts() -> Value {
    let signed_in = |kind: &str, account: &str, host: Value| {
        json!({"kind": kind, "label": kind, "status": "available", "installHint": "Install it",
            "auth": {"status": "authenticated", "account": {"_tag": "Some", "value": account},
                "host": host, "detail": {"_tag": "None"}}})
    };
    let gitlab_host = json!({"_tag": "Some", "value": "git.example.invalid"});
    json!({"sourceControlProviders": [
        signed_in("github", "keeper", json!({"_tag": "None"})),
        signed_in("gitlab", "tender", gitlab_host),
    ]})
}

/// Opens the dialog again with GitHub and GitLab both signed in.
fn with_both_hosts(runtime: &mut Runtime<App>) {
    change(runtime, Main::close_publish_dialog);
    change(runtime, Main::open_publish_dialog);
    let asked = sent(runtime, "server.discoverSourceControl");
    let number = asked.last().expect("asked").0;
    answer(runtime, number, Ok(hosts()));
}

#[test]
fn a_refusal_is_said_in_the_dialog_with_what_may_be_there() {
    let mut runtime = scene("publish");
    press(&mut runtime, "publish-submit");
    let number = sent(&runtime, PUBLISH)[0].0;
    answer(&mut runtime, number, Err(refusal(UNFINISHED)));
    assert!(says(
        &runtime,
        &format!(
            "Publish failed: {UNFINISHED} keeper/lighthouse may have been created; look on the \
             host first."
        )
    ));
    press(&mut runtime, "publish-submit");
    assert_eq!(sent(&runtime, PUBLISH).len(), 2);
}

#[test]
fn a_press_that_never_went_out_made_nothing() {
    let mut runtime = scene("publish");
    press(&mut runtime, "publish-submit");
    let number = sent(&runtime, PUBLISH)[0].0;
    let lost = Refusal {
        tag: NOT_REACHED.to_owned(),
        text: NOT_CONNECTED.to_owned(),
    };
    answer(&mut runtime, number, Err(lost));
    assert!(says(&runtime, "Publish failed: Not connected."));
    assert!(!says(&runtime, "may have been"));
}

#[test]
fn a_replaced_connection_says_it_may_have_been_made() {
    let mut runtime = scene("publish");
    press(&mut runtime, "publish-submit");
    change(&mut runtime, |main| {
        let lost = main.publish.lost();
        main.publish_lost(lost);
    });
    assert!(says(
        &runtime,
        "No answer came; the repository keeper/lighthouse may have been created."
    ));
}

#[test]
fn who_can_see_it_is_sent_and_a_new_dialog_is_private_again() {
    let mut runtime = scene("publish");
    press(&mut runtime, "publish-public");
    assert!(says(&runtime, "Creates a public repository"));
    with_both_hosts(&mut runtime);
    press(&mut runtime, "publish-name");
    type_in(&mut runtime, "lamp");
    assert!(says(&runtime, "Creates a private repository"));
    press(&mut runtime, "publish-public");
    press(&mut runtime, "publish-private");
    press(&mut runtime, "publish-public");
    press(&mut runtime, "publish-submit");
    assert_eq!(sent(&runtime, PUBLISH)[0].1["visibility"], "public");
}

#[test]
fn an_address_typed_as_the_name_is_not_sent() {
    let mut runtime = scene("publish");
    press(&mut runtime, "publish-name");
    type_in(&mut runtime, "/x");
    assert!(says(&runtime, "Type only the name, not an address."));
    press(&mut runtime, "publish-submit");
    assert!(sent(&runtime, PUBLISH).is_empty());
}

#[test]
fn a_folder_that_got_a_remote_is_pushed_and_not_published_again() {
    let mut runtime = scene("publish");
    press(&mut runtime, "publish-submit");
    let number = sent(&runtime, PUBLISH)[0].0;
    git(&mut runtime, Some("main"), true);
    let words = "Created keeper/lighthouse and added it as remote, but the push failed.";
    answer(&mut runtime, number, Err(refusal(words)));
    assert!(says(&runtime, &format!("Publish failed: {words}")));
    assert!(says(&runtime, "This folder now has a remote"));
    press(&mut runtime, "publish-submit");
    assert_eq!(sent(&runtime, PUBLISH).len(), 1);
    press(&mut runtime, "publish-push");
    assert!(runtime.find("publish-dialog").is_none());
    let main = main_of(&runtime);
    assert!(main.git_progress().is_some() || main.commits.question.is_some());
}

#[test]
fn a_detached_head_is_not_published() {
    let mut runtime = scene("publish");
    assert!(says(&runtime, "and pushes branch main"));
    git(&mut runtime, None, false);
    assert!(runtime.find("publish-detached").is_some());
    press(&mut runtime, "publish-submit");
    assert!(sent(&runtime, PUBLISH).is_empty());
}

#[test]
fn publishing_counts_as_busy() {
    let mut runtime = scene("publish");
    assert!(!main_of(&runtime).git_busy());
    press(&mut runtime, "publish-submit");
    assert!(main_of(&runtime).git_busy());
}

#[test]
fn a_session_that_may_not_publish_is_not_offered_it() {
    let mut runtime = scene("publish-menu");
    assert!(runtime.find("git-publish").is_some());
    change(&mut runtime, |main| {
        let mut config = main.server_config().value().clone();
        config["newProjectsRoot"] = "/work".into();
        main.set_config(&config);
    });
    let session = json!({"authenticated": true, "scopes": ["orchestration:operate"]});
    change(&mut runtime, move |main| {
        for number in sessions_asked(main) {
            let file = Ok(File {
                bytes: session.to_string().into_bytes().into(),
                decoded: None,
            });
            main.heard(Event::Fetched { number, file });
        }
    });
    assert!(!main_of(&runtime).can_publish());
    assert!(runtime.find("git-publish").is_none());
}

#[test]
fn gitlab_waits_for_the_host_and_sends_it_with_its_own_owner() {
    let mut runtime = scene("publish");
    with_both_hosts(&mut runtime);
    press(&mut runtime, "publish-owner");
    type_in(&mut runtime, "x");
    press(&mut runtime, "publish-name");
    type_in(&mut runtime, "lamp");
    press(&mut runtime, "publish-host:gitlab");
    // GitLab's account in the place of what was typed for GitHub, and no address until the
    // checkout names one.
    assert!(says(&runtime, "repository on GitLab: tender/lamp"));
    assert!(says(&runtime, "glab is signed in to git.example.invalid"));
    assert!(!says(&runtime, "git.example.invalid/tender"));
    press(&mut runtime, "publish-submit");
    assert!(sent(&runtime, PUBLISH).is_empty());
    let number = sent(&runtime, "sourceControl.publishHost")[0].0;
    let said = json!({"host": "code.example.invalid"});
    answer(&mut runtime, number, Ok(said));
    press(&mut runtime, "publish-submit");
    let payload = &sent(&runtime, PUBLISH)[0].1;
    assert_eq!(payload["expectedHost"], "code.example.invalid");
    assert_eq!(payload["repository"], "tender/lamp");
}

#[test]
fn a_host_turned_off_gives_the_form_to_the_next() {
    let mut runtime = scene("publish");
    with_both_hosts(&mut runtime);
    change(&mut runtime, |main| {
        let mut config = main.server_config().value().clone();
        config["settings"]["offeredSourceControlProviders"] =
            json!({"github": false, "gitlab": true});
        main.set_config(&config);
    });
    assert_eq!(main_of(&runtime).publish_host().kind, "gitlab");
    assert!(says(&runtime, "repository on GitLab: tender/"));
    assert_eq!(sent(&runtime, "sourceControl.publishHost").len(), 1);
}

/// Two threads side by side, the left one's folder with no place to push to.
#[test]
fn an_answer_with_the_keyboard_in_the_other_pane_is_said() {
    let mut runtime = scene("beside-streaming");
    git(&mut runtime, Some("main"), false);
    change(&mut runtime, Main::open_publish_dialog);
    let asked = sent(&runtime, "server.discoverSourceControl");
    let number = asked.last().expect("asked").0;
    answer(&mut runtime, number, Ok(hosts()));
    press(&mut runtime, "publish-name");
    type_in(&mut runtime, "lamp");
    press(&mut runtime, "publish-submit");
    let number = sent(&runtime, PUBLISH)[0].0;
    change(&mut runtime, |main| main.open_thread("t3"));
    answer(&mut runtime, number, Ok(published()));
    assert!(says(&runtime, "Repository published"));
}

#[test]
fn a_host_that_is_not_ready_opens_where_it_is_set_up() {
    let mut runtime = scene("publish");
    press(&mut runtime, "publish-host:gitlab");
    assert!(runtime.find("publish-dialog").is_none());
    let page = main_of(&runtime).settings_page();
    assert_eq!(page, Some(Page::SourceControl));
    assert!(sent(&runtime, PUBLISH).is_empty());
}

fn dimmed(runtime: &Runtime<App>, key: &str) -> bool {
    let mut all = runtime.elements().into_iter();
    let card = all.find(|one| one.key.as_deref() == Some(key));
    card.unwrap_or_else(|| panic!("no {key}")).opacity < 1.0
}

#[test]
fn a_card_says_whether_its_host_is_being_looked_at_or_needs_setup() {
    let mut runtime = scene("publish");
    assert!(says(&runtime, "GitLab, Setup required"));
    assert!(dimmed(&runtime, "publish-host:gitlab"));
    assert!(!dimmed(&runtime, "publish-host:github"));
    assert!(!says(&runtime, "GitHub, "));
    change(&mut runtime, Main::close_publish_dialog);
    change(&mut runtime, Main::open_publish_dialog);
    assert!(says(&runtime, "GitLab, Checking"));
    press(&mut runtime, "publish-host:gitlab");
    assert!(runtime.find("publish-dialog").is_some());
}

#[test]
fn a_server_that_could_not_check_the_hosts_is_asked_again_by_a_press() {
    let mut runtime = scene("publish");
    change(&mut runtime, Main::close_publish_dialog);
    change(&mut runtime, Main::open_publish_dialog);
    press(&mut runtime, "publish-name");
    type_in(&mut runtime, "lamp");
    let discoveries = |runtime: &Runtime<App>| sent(runtime, "server.discoverSourceControl");
    let number = discoveries(&runtime).last().expect("asked").0;
    let refusal = Refusal {
        tag: NOT_REACHED.to_owned(),
        text: NOT_CONNECTED.to_owned(),
    };
    answer(&mut runtime, number, Err(refusal));
    for host in ["GitHub", "GitLab"] {
        let name = format!("{host}, Could not check. Try again");
        assert!(says(&runtime, &name), "{name}");
    }
    // It is to be pressed, and looks like it.
    assert!(!dimmed(&runtime, "publish-host:gitlab"));
    let before = discoveries(&runtime).len();
    press(&mut runtime, "publish-host:gitlab");
    assert!(runtime.find("publish-dialog").is_some());
    assert_eq!(discoveries(&runtime).len(), before + 1);
    assert!(says(&runtime, "GitLab, Checking"));
    let number = discoveries(&runtime).last().expect("asked").0;
    answer(&mut runtime, number, Ok(hosts()));
    assert!(says(&runtime, "keeper/lamp"));
}

#[test]
fn what_was_typed_is_there_again_after_a_host_was_set_up() {
    let mut runtime = scene("publish");
    press(&mut runtime, "publish-owner");
    type_in(&mut runtime, "s");
    press(&mut runtime, "publish-public");
    let place = "github.com/keepers/lighthouse";
    assert!(says(&runtime, place));
    press(&mut runtime, "publish-host:gitlab");
    assert!(runtime.find("publish-dialog").is_none());
    change(&mut runtime, Main::close_settings);
    change(&mut runtime, Main::open_publish_dialog);
    let asked = sent(&runtime, "server.discoverSourceControl");
    let number = asked.last().expect("asked").0;
    answer(&mut runtime, number, Ok(hosts()));
    assert!(says(
        &runtime,
        &format!("Creates a private repository at {place}")
    ));
    // Only once: a dialog that was closed begins anew.
    with_both_hosts(&mut runtime);
    assert!(!says(&runtime, place));
}

#[test]
fn an_arrow_over_a_ready_host_chooses_nothing_and_keeps_the_owner() {
    let mut runtime = scene("publish");
    with_both_hosts(&mut runtime);
    press(&mut runtime, "publish-owner");
    type_in(&mut runtime, "s");
    press(&mut runtime, "publish-name");
    type_in(&mut runtime, "lamp");
    runtime.update(|_, tx| tx.focus("publish-host:github", true));
    settle(&mut runtime);
    runtime.key(KeyEvent::from(Key::Right));
    settle(&mut runtime);
    let mut all = runtime.elements().into_iter();
    let at = all.find(|one| one.focused).and_then(|one| one.key);
    assert_eq!(at.as_deref(), Some("publish-host:gitlab"));
    assert_eq!(main_of(&runtime).publish_host().kind, "github");
    assert!(says(&runtime, "github.com/keepers/lamp"));
    runtime.key(KeyEvent::from(Key::Text(" ".into())));
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).publish_host().kind, "gitlab");
}

#[test]
fn a_folder_without_commits_is_not_said_to_push() {
    let mut runtime = scene("publish");
    let asked = sent(&runtime, "vcs.listRefs");
    let number = asked.last().expect("asked").0;
    answer(
        &mut runtime,
        number,
        Ok(json!({"refs": [], "isRepo": true})),
    );
    assert!(says(&runtime, "repository at github.com/keeper/lighthouse"));
    assert!(!says(&runtime, "pushes branch"));
}

#[test]
fn a_host_that_is_ready_comes_first_and_ssh_before_https() {
    let mut runtime = scene("publish");
    with_both_hosts(&mut runtime);
    let left = |runtime: &Runtime<App>, key: &str| runtime.find(key).expect("shown").0;
    assert!(left(&runtime, "publish-host:github") < left(&runtime, "publish-host:gitlab"));
    let mut names = runtime.elements().into_iter();
    let ssh = names.position(|one| one.accessible_name.as_deref() == Some("SSH"));
    let mut names = runtime.elements().into_iter();
    let https = names.position(|one| one.accessible_name.as_deref() == Some("HTTPS"));
    assert!(ssh.expect("SSH") < https.expect("HTTPS"));
}

#[test]
fn return_in_the_owner_field_publishes() {
    let mut runtime = scene("publish");
    press(&mut runtime, "publish-owner");
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    assert_eq!(sent(&runtime, PUBLISH).len(), 1);
}

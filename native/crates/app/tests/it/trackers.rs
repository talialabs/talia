//! Settings → Source control: tokens of a host and accounts of the trackers.

use std::io::{BufRead as _, BufReader, Write as _};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::sync::{Arc, Mutex};

use rune::{ElementInfo, Env, Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::trackers::{Removal, Target};
use talia_native::app::{App, Screen};
use talia_native::{SIZE, host_with, settings_scenes, trackers_scenes};
use talia_native_client::{Action, Event, Refusal, Store, trackers};
use talia_native_testing::{Home, Server, ask};

use crate::secrets_page::{VALUE, stand_in_vault};
use crate::server::{now, until};
use crate::threads::wait_out_a_double_click;
use crate::window::{actions, main_of};
use crate::{FRAME, enter, scene, settle};

const SECRET: &str = "ghp_invented0123456789";

fn sent(runtime: &Runtime<App>, method: &str) -> Vec<Value> {
    actions(runtime)
        .iter()
        .filter_map(|action| match action {
            Action::Call { call, .. } if call.method == method => Some(call.payload.clone()),
            _ => None,
        })
        .collect()
}

fn answer(runtime: &mut Runtime<App>, method: &str, value: Result<Value, Refusal>) {
    let main = runtime.state.main_mut().expect("the main screen");
    trackers_scenes::answer(main, method, value);
    settle(runtime);
}

/// Presses `key`, turning the wheel until it is in the window.
fn press(runtime: &mut Runtime<App>, key: &str) {
    if key.starts_with("remove-yes:") {
        wait_out_a_double_click(runtime);
    }
    for _ in 0..30 {
        let Some((_, y)) = runtime.find(key) else {
            panic!("no {key}");
        };
        if runtime.try_click(key).is_ok() {
            settle(runtime);
            return;
        }
        runtime.wheel(800.0, 450.0, if y > 450.0 { -120.0 } else { 120.0 });
        settle(runtime);
    }
    panic!("{key} did not come into the window");
}

/// Everything the window says, and everything the app would print of it.
fn shown(runtime: &Runtime<App>) -> String {
    format!("{:?}", runtime.elements())
}

fn says(runtime: &Runtime<App>, words: &str) -> bool {
    let elements = runtime.elements().into_iter();
    elements
        .filter_map(|one| one.accessible_name)
        .any(|name| name.contains(words))
}

/// Types without sending.
fn enter_quietly(runtime: &mut Runtime<App>, text: &str) {
    for letter in text.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(runtime);
}

fn type_token(runtime: &mut Runtime<App>, token: &str) {
    press(runtime, "token");
    for letter in token.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(runtime);
}

/// Answers a change, and the reading of the list that follows it.
fn looked_again(runtime: &mut Runtime<App>, method: &str, value: Result<Value, Refusal>) {
    answer(runtime, method, value);
    answer(runtime, trackers::DISCOVER, Ok(trackers_scenes::found()));
    answer(runtime, trackers::LIST, Ok(trackers_scenes::accounts()));
}

/// Turns the wheel to the foot of the page.
fn down(runtime: &mut Runtime<App>) {
    runtime.wheel(700.0, 400.0, -2000.0);
    settle(runtime);
}

fn typed(runtime: &Runtime<App>) -> String {
    let form = main_of(runtime).tracker_form().expect("a form");
    form.token.text.clone()
}

#[test]
fn the_page_is_reached_from_the_settings_and_says_how_things_stand() {
    let mut runtime = scene("settings-home");
    press(&mut runtime, "nav-source-control");
    assert_eq!(sent(&runtime, trackers::DISCOVER).len(), 1);
    assert_eq!(sent(&runtime, trackers::LIST).len(), 1);
    assert!(says(&runtime, "Looking at the server…"));
    answer(
        &mut runtime,
        trackers::DISCOVER,
        Ok(trackers_scenes::found()),
    );
    answer(
        &mut runtime,
        trackers::LIST,
        Ok(trackers_scenes::accounts()),
    );
    assert!(says(&runtime, "Signed in as"));
    assert!(says(&runtime, "Not installed"));
    assert!(says(&runtime, "Connected as mira@example.com"));
    assert!(says(&runtime, "Linear did not accept the key."));
    // GitLab keeps no token here: nothing to press.
    assert!(runtime.find("host:gitlab").is_none());
}

#[test]
fn a_login_is_neither_drawn_nor_said_until_it_is_pressed() {
    let mut runtime = scene("source-control");
    main_of_mut(&mut runtime).scan_tools();
    let mut found = trackers_scenes::found();
    let accounts = found["sourceControlProviders"][0]["auth"]["accounts"].as_array_mut();
    let accounts = accounts.expect("the logins");
    accounts.push(json!({"host": "github.com", "account": "octo-other",
                         "active": false, "authenticated": true}));
    accounts.push(json!({"host": "github.com", "account": "octo-broken",
                         "active": false, "authenticated": false}));
    answer(&mut runtime, trackers::DISCOVER, Ok(found));
    press(&mut runtime, "host:github");
    assert!(runtime.find("account-rules").is_some());
    // Everything drawn or read out. The keys of rows are the app's own and are neither.
    let hidden = |runtime: &Runtime<App>| {
        (runtime.elements().into_iter()).all(|one| {
            let words = [one.label, one.accessible_name, one.help, one.text];
            !format!("{words:?}").contains("octo-")
        })
    };
    assert!(hidden(&runtime));
    press(&mut runtime, "pin:github.com");
    assert!(says(&runtime, "Account 2"));
    assert!(hidden(&runtime));
    press(&mut runtime, "pin:github.com");

    // One press shows one login, a second one hides it.
    press(&mut runtime, "login:tool:github");
    assert!(says(
        &runtime,
        "Toggle source control account visibility: octo-keeper"
    ));
    assert!(!says(&runtime, "octo-other"));
    press(&mut runtime, "login:tool:github");
    assert!(hidden(&runtime));
    // The eye of the rules shows the rules' logins.
    press(&mut runtime, "reveal-accounts");
    press(&mut runtime, "pin:github.com");
    assert!(says(&runtime, "octo-other"));
    press(&mut runtime, "pin:github.com");

    // Forgotten with the page.
    press(&mut runtime, "settings-back");
    press(&mut runtime, "nav-source-control");
    answer(
        &mut runtime,
        trackers::DISCOVER,
        Ok(trackers_scenes::found()),
    );
    assert!(hidden(&runtime));
}

#[test]
fn a_token_is_typed_hidden_sent_once_and_stays_until_the_server_takes_it() {
    let mut runtime = scene("source-control-token");
    type_token(&mut runtime, SECRET);
    assert_eq!(typed(&runtime), SECRET);
    assert!(!shown(&runtime).contains(SECRET));
    press(&mut runtime, "save-token");
    let calls = sent(&runtime, "server.updateSettings");
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0]["patch"]["sourceControlHosts"]["github"]["tokens"],
        json!({"github.com": SECRET})
    );
    assert_eq!(typed(&runtime), SECRET);
    assert!(!format!("{:?}", actions(&runtime)).contains(SECRET));
    let refused = Refusal {
        tag: "ServerSettingsError".to_owned(),
        text: json!({"detail": format!("Could not write {SECRET}.")}).to_string(),
    };
    answer(&mut runtime, "server.updateSettings", Err(refused));
    assert!(says(&runtime, "Could not write …."));
    assert!(!shown(&runtime).contains(SECRET));
    assert_eq!(typed(&runtime), SECRET);
    press(&mut runtime, "save-token");
    assert_eq!(sent(&runtime, "server.updateSettings").len(), 2);
    looked_again(&mut runtime, "server.updateSettings", Ok(json!({})));
    assert_eq!(typed(&runtime), "");
}

#[test]
fn each_row_keeps_its_own_token_and_sends_only_that() {
    const TRACKERS: &str = "lin_api_of_the_account";
    const HOSTS: &str = "ghp_of_the_host";
    let mut runtime = scene("source-control");
    press(&mut runtime, "tracker:linear:");
    type_token(&mut runtime, TRACKERS);
    press(&mut runtime, "host:github");
    assert_eq!(typed(&runtime), "", "nothing of the other row");
    type_token(&mut runtime, HOSTS);
    press(&mut runtime, "tracker:linear:");
    assert_eq!(typed(&runtime), TRACKERS);
    assert!(!shown(&runtime).contains(HOSTS));
    press(&mut runtime, "save-token");
    let calls = sent(&runtime, trackers::CONNECT);
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0]["tracker"], "linear");
    assert_eq!(calls[0]["token"], TRACKERS);
    assert!(!calls[0].to_string().contains(HOSTS));

    // The answer finds the row's form after another was opened.
    press(&mut runtime, "host:github");
    assert_eq!(typed(&runtime), HOSTS);
    let refused = Refusal {
        tag: "IssueTrackerConnectionError".to_owned(),
        text: json!({"detail": "Not this one."}).to_string(),
    };
    looked_again(&mut runtime, trackers::CONNECT, Err(refused));
    assert_eq!(typed(&runtime), HOSTS);
    press(&mut runtime, "tracker:linear:");
    assert_eq!(typed(&runtime), TRACKERS);
    assert!(says(&runtime, "Not this one."));
    press(&mut runtime, "host:github");
    press(&mut runtime, "save-token");
    let calls = sent(&runtime, "server.updateSettings");
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0]["patch"]["sourceControlHosts"]["github"]["tokens"],
        json!({"github.com": HOSTS})
    );
    assert!(!calls[0].to_string().contains(TRACKERS));
}

#[test]
fn a_hosts_row_that_is_closed_forgets_its_token() {
    let mut runtime = scene("source-control");
    press(&mut runtime, "host:github");
    type_token(&mut runtime, SECRET);
    press(&mut runtime, "host:github");
    press(&mut runtime, "host:github");
    assert_eq!(typed(&runtime), "", "the row was closed");
}

#[test]
fn a_hosts_token_is_not_saved_for_another_host() {
    let mut runtime = scene("source-control");
    press(&mut runtime, "host:github");
    type_token(&mut runtime, SECRET);
    press(&mut runtime, "token-host");
    runtime.key(KeyEvent::from(Key::Text("x".to_owned())));
    settle(&mut runtime);
    assert_eq!(typed(&runtime), "", "the host is another");
    press(&mut runtime, "save-token");
    assert!(sent(&runtime, "server.updateSettings").is_empty());
}

#[test]
fn without_a_connection_the_press_fails_beside_the_field() {
    let mut runtime = scene("source-control-token");
    type_token(&mut runtime, SECRET);
    press(&mut runtime, "save-token");
    let refused = Refusal {
        tag: "NotReached".to_owned(),
        text: "Not connected.".to_owned(),
    };
    answer(&mut runtime, "server.updateSettings", Err(refused));
    assert!(says(&runtime, "Not connected."));
    assert_eq!(typed(&runtime), SECRET);
    assert_eq!(sent(&runtime, "server.updateSettings").len(), 1);
}

#[test]
fn bitbuckets_fields_are_sent_once_and_its_removal_names_them() {
    let mut runtime = scene("source-control-fields");
    down(&mut runtime);
    assert!(says(
        &runtime,
        "Saved: Bitbucket API token (mira@example.com)."
    ));
    press(&mut runtime, "field:accessToken");
    for letter in SECRET.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(&mut runtime);
    assert!(!shown(&runtime).contains(SECRET));
    down(&mut runtime);
    press(&mut runtime, "save-token");
    let calls = sent(&runtime, "server.updateSettings");
    assert_eq!(calls.len(), 1);
    // The email is as it was, and the token that was not typed stays.
    assert_eq!(
        calls[0]["patch"]["sourceControlHosts"]["bitbucket"],
        json!({"accessToken": SECRET})
    );
    let form = main_of(&runtime).tracker_form().expect("the form");
    assert_eq!(form.fields[0].1.text, SECRET);
    assert!(!format!("{:?}", actions(&runtime)).contains(SECRET));
    let refused = Refusal {
        tag: "ServerSettingsError".to_owned(),
        text: json!({"detail": format!("No room for {SECRET}.")}).to_string(),
    };
    answer(&mut runtime, "server.updateSettings", Err(refused));
    assert!(says(&runtime, "No room for …."));

    down(&mut runtime);
    let key = "fields:bitbucket:email+apiToken:mira@example.com";
    press(&mut runtime, "save-token");
    looked_again(&mut runtime, "server.updateSettings", Ok(json!({})));
    let form = main_of(&runtime).tracker_form().expect("the form");
    assert_eq!(form.fields[0].1.text, "", "the server took it");
    down(&mut runtime);
    press(&mut runtime, &format!("remove:{key}"));
    press(&mut runtime, &format!("remove-yes:{key}"));
    let calls = sent(&runtime, "server.updateSettings");
    assert_eq!(
        calls[2]["patch"]["sourceControlHosts"]["bitbucket"],
        json!({"email": "", "apiToken": ""})
    );
}

#[test]
fn a_host_is_offered_by_its_switch_and_a_token_has_a_page_that_makes_it() {
    let mut runtime = scene("source-control-token");
    press(&mut runtime, "new-token");
    assert_eq!(
        runtime.take_url_requests(),
        ["https://github.com/settings/personal-access-tokens/new"]
    );
    press(&mut runtime, "close-settings");

    let mut runtime = scene("source-control");
    down(&mut runtime);
    runtime.wheel(700.0, 400.0, 2000.0);
    settle(&mut runtime);
    press(&mut runtime, "offer:github");
    let calls = sent(&runtime, "server.updateSettings");
    assert_eq!(
        calls[0]["patch"],
        json!({"offeredSourceControlProviders": {"github": false}})
    );
    // Not sent again while the first is under way.
    runtime.click("offer:github");
    settle(&mut runtime);
    assert_eq!(sent(&runtime, "server.updateSettings").len(), 1);
    let refused = Refusal {
        tag: "NotReached".to_owned(),
        text: "Not connected.".to_owned(),
    };
    answer(&mut runtime, "server.updateSettings", Err(refused));
    assert!(says(&runtime, "GitHub was not switched: Not connected."));
}

#[test]
fn closing_the_settings_drops_what_was_typed() {
    let mut runtime = scene("source-control-token");
    type_token(&mut runtime, SECRET);
    press(&mut runtime, "close-settings");
    assert!(main_of(&runtime).tracker_form().is_none());
}

#[test]
fn add_account_pressed_again_leaves_the_typed_token() {
    let mut runtime = scene("source-control");
    press(&mut runtime, "add:linear");
    down(&mut runtime);
    type_token(&mut runtime, SECRET);
    runtime.wheel(700.0, 400.0, 2000.0);
    settle(&mut runtime);
    press(&mut runtime, "add:linear");
    assert_eq!(typed(&runtime), SECRET);
}

#[test]
fn a_new_account_is_connected_with_its_fields() {
    let mut runtime = scene("source-control");
    press(&mut runtime, "tracker:jira:");
    // Jira's form opens at the foot of the page.
    down(&mut runtime);
    press(&mut runtime, "field:site");
    enter(&mut runtime, "harbour.atlassian.net");
    settle(&mut runtime);
    type_token(&mut runtime, SECRET);
    down(&mut runtime);
    press(&mut runtime, "save-token");
    assert!(says(&runtime, "Enter the email first."));
    assert!(sent(&runtime, trackers::CONNECT).is_empty());
    down(&mut runtime);
    press(&mut runtime, "field:email");
    enter(&mut runtime, "keeper@example.com");
    settle(&mut runtime);
    // Return in the last field sends, as the token is typed already.
    let calls = sent(&runtime, trackers::CONNECT);
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0]["tracker"], "jira");
    assert_eq!(calls[0]["token"], SECRET);
    assert_eq!(calls[0]["fields"]["email"], "keeper@example.com");
    assert!(calls[0].get("addAccount").is_none());

    looked_again(&mut runtime, trackers::CONNECT, Ok(json!({})));
    runtime.wheel(700.0, 400.0, 2000.0);
    settle(&mut runtime);
    press(&mut runtime, "add:linear");
    down(&mut runtime);
    type_token(&mut runtime, "lin_api_other");
    down(&mut runtime);
    press(&mut runtime, "save-token");
    let calls = sent(&runtime, trackers::CONNECT);
    assert_eq!(calls[1]["addAccount"], true);
    assert_eq!(calls[1]["tracker"], "linear");
    answer(&mut runtime, trackers::CONNECT, Ok(json!({})));
    assert!(main_of(&runtime).tracker_form().is_none());
    assert!(sent(&runtime, trackers::LIST).len() > 1);
}

#[test]
fn a_removal_is_asked_first_and_names_what_it_was_asked_for() {
    let mut runtime = scene("source-control");
    press(&mut runtime, "host:github");
    press(&mut runtime, "remove:token:github:github.com");
    assert!(sent(&runtime, "server.updateSettings").is_empty());
    let titled = |one: &ElementInfo| {
        let name = one.accessible_name.as_deref();
        one.role == "alertdialog" && name == Some("Remove the GitHub token for github.com?")
    };
    assert!(runtime.elements().iter().any(titled));
    press(&mut runtime, "remove-no:token:github:github.com");
    assert!(runtime.find("remove-question").is_none());
    press(&mut runtime, "remove:token:github:github.com");
    press(&mut runtime, "remove-yes:token:github:github.com");
    let calls = sent(&runtime, "server.updateSettings");
    assert_eq!(
        calls[0]["patch"]["sourceControlHosts"]["github"]["tokens"],
        json!({"github.com": ""})
    );
    looked_again(&mut runtime, "server.updateSettings", Ok(json!({})));

    press(&mut runtime, "tracker:linear:a2");
    press(&mut runtime, "remove:account:linear:a2:::0");
    press(&mut runtime, "remove-yes:account:linear:a2:::0");
    let calls = sent(&runtime, trackers::CONNECT);
    assert_eq!(
        calls[0],
        json!({"tracker": "linear", "accountId": "a2", "token": null})
    );
}

#[test]
fn a_question_goes_when_its_account_changes_under_it() {
    let mut runtime = scene("source-control-remove");
    let yes = "remove-yes:account:linear::mira@example.com:Harbour:0";
    assert!(runtime.find(yes).is_some());
    let mut other = trackers_scenes::accounts();
    other["trackers"][0]["account"] = json!("juno@example.com");
    let main = runtime.state.main_mut().expect("the main screen");
    main.read_accounts();
    answer(&mut runtime, trackers::LIST, Ok(other));
    assert!(runtime.find(yes).is_none());
    assert!(runtime.find("remove-question").is_none());
    assert!(sent(&runtime, trackers::CONNECT).is_empty());
}

fn broke() -> Refusal {
    Refusal {
        tag: "NotReached".to_owned(),
        text: "The connection broke.".to_owned(),
    }
}

#[test]
fn a_lost_answer_is_not_called_a_failure_and_the_page_looks_again() {
    let mut runtime = scene("source-control-token");
    type_token(&mut runtime, SECRET);
    press(&mut runtime, "save-token");
    let looked = sent(&runtime, trackers::LIST).len();
    answer(&mut runtime, "server.updateSettings", Err(broke()));
    assert!(says(&runtime, "the token may have been saved"));
    assert_eq!(sent(&runtime, trackers::LIST).len(), looked + 1);
}

#[test]
fn a_refusal_that_comes_after_the_page_was_left_is_still_said() {
    let mut runtime = scene("source-control-token");
    type_token(&mut runtime, SECRET);
    press(&mut runtime, "save-token");
    press(&mut runtime, "close-settings");
    let refused = Refusal {
        tag: "ServerSettingsError".to_owned(),
        text: json!({"detail": "The disk is full."}).to_string(),
    };
    answer(&mut runtime, "server.updateSettings", Err(refused));
    assert!(says(&runtime, "GitHub: The disk is full."));
}

#[test]
fn a_lost_removal_is_said_as_perhaps_done() {
    let mut runtime = scene("source-control");
    press(&mut runtime, "host:github");
    press(&mut runtime, "remove:token:github:github.com");
    press(&mut runtime, "remove-yes:token:github:github.com");
    answer(&mut runtime, "server.updateSettings", Err(broke()));
    assert!(says(&runtime, "github.com may have been removed"));
}

#[test]
fn an_answer_that_cannot_be_read_is_not_an_empty_list() {
    let mut runtime = scene("source-control");
    main_of_mut(&mut runtime).read_accounts();
    answer(&mut runtime, trackers::LIST, Ok(json!({"new": "shape"})));
    assert!(says(&runtime, "could not be read"));
    assert!(says(&runtime, "Connected as mira@example.com"));
}

#[test]
fn an_older_server_is_not_offered_a_second_account() {
    let mut runtime = scene("source-control");
    assert!(runtime.find("add:linear").is_some());
    let mut config = settings_scenes::config(46);
    config["environment"]["capabilities"]["issueTrackerAccounts"] = json!(false);
    main_of_mut(&mut runtime).set_config(&config);
    settle(&mut runtime);
    assert!(runtime.find("add:linear").is_none());
    // Nor is it sent by a form that was open before the server said so.
    let main = main_of_mut(&mut runtime);
    main.toggle_tracker_form(Target::Add("linear".to_owned()));
    if let Some(edit) = main.tracker_token_mut() {
        edit.text = SECRET.to_owned();
    }
    main.save_token();
    assert!(sent(&runtime, trackers::CONNECT).is_empty());
}

#[test]
fn nothing_else_is_removed_until_the_list_after_a_change_is_in() {
    let mut runtime = scene("source-control");
    press(&mut runtime, "tracker:linear:");
    down(&mut runtime);
    type_token(&mut runtime, SECRET);
    down(&mut runtime);
    press(&mut runtime, "save-token");
    let disconnect = |runtime: &mut Runtime<App>| {
        let main = main_of_mut(runtime);
        let first = main.tracker_accounts().and_then(|all| all.first());
        let removal = first.map(Removal::of).expect("an account");
        main.ask_forget(removal.clone());
        main.answer_forget(&removal, true);
        settle(runtime);
    };
    // While the key is checked, and after, while the list still names the old one.
    disconnect(&mut runtime);
    assert_eq!(sent(&runtime, trackers::CONNECT).len(), 1);
    answer(&mut runtime, trackers::CONNECT, Ok(json!({})));
    disconnect(&mut runtime);
    assert_eq!(sent(&runtime, trackers::CONNECT).len(), 1);
    let mut juno = trackers_scenes::accounts();
    juno["trackers"][0]["account"] = json!("juno@example.com");
    answer(&mut runtime, trackers::LIST, Ok(juno));
    disconnect(&mut runtime);
    assert_eq!(sent(&runtime, trackers::CONNECT).len(), 2);
}

#[test]
fn a_list_that_cannot_be_read_does_not_keep_a_hosts_token() {
    let mut runtime = scene("source-control");
    press(&mut runtime, "host:github");
    press(&mut runtime, "remove:token:github:github.com");
    press(&mut runtime, "remove-yes:token:github:github.com");
    // Until the server answers, both kinds wait, and the page says why.
    assert!(says(&runtime, "Waiting for the server to answer"));
    answer(&mut runtime, "server.updateSettings", Ok(json!({})));
    answer(&mut runtime, trackers::LIST, Err(broke()));
    assert!(main_of(&runtime).locked(true).is_some());
    press(&mut runtime, "remove:token:github:github.com");
    press(&mut runtime, "remove-yes:token:github:github.com");
    assert_eq!(sent(&runtime, "server.updateSettings").len(), 2);
    answer(&mut runtime, "server.updateSettings", Ok(json!({})));
    answer(&mut runtime, trackers::LIST, Err(broke()));
    press(&mut runtime, "tracker:linear:a2");
    down(&mut runtime);
    assert!(says(&runtime, "until their list can be read"));
}

#[test]
fn two_accounts_that_read_the_same_are_named_by_their_place() {
    let mut runtime = scene("source-control");
    let mut twice = trackers_scenes::accounts();
    let mut again = twice["trackers"][0].clone();
    again["accountId"] = json!("a9");
    twice["accounts"] = json!([again]);
    main_of_mut(&mut runtime).read_accounts();
    answer(&mut runtime, trackers::LIST, Ok(twice));
    let main = main_of(&runtime);
    let second = main.tracker_accounts().and_then(|all| all.get(1));
    let name = main.name_of(&Removal::of(second.expect("the second")));
    assert_eq!(name, "the second Linear account mira@example.com (Harbour)");
}

#[test]
fn an_older_list_that_comes_last_is_left_alone() {
    let mut runtime = scene("source-control");
    let main = main_of_mut(&mut runtime);
    main.read_accounts();
    let older = number_of(&runtime, trackers::LIST);
    main_of_mut(&mut runtime).read_accounts();
    let mut newer = trackers_scenes::accounts();
    newer["trackers"][0]["account"] = json!("juno@example.com");
    answer(&mut runtime, trackers::LIST, Ok(newer));
    main_of_mut(&mut runtime).heard(Event::Answered {
        number: older,
        answer: Ok(trackers_scenes::accounts()),
    });
    settle(&mut runtime);
    assert!(says(&runtime, "Connected as juno@example.com"));
}

#[test]
fn a_save_during_a_scan_scans_again() {
    let mut runtime = scene("source-control-token");
    press(&mut runtime, "rescan");
    let scans = sent(&runtime, trackers::DISCOVER).len();
    type_token(&mut runtime, SECRET);
    press(&mut runtime, "save-token");
    answer(&mut runtime, "server.updateSettings", Ok(json!({})));
    assert_eq!(sent(&runtime, trackers::DISCOVER).len(), scans + 1);
}

#[test]
fn a_question_does_not_come_back_when_its_token_does() {
    let mut runtime = scene("source-control");
    press(&mut runtime, "host:github");
    press(&mut runtime, "remove:token:github:github.com");
    let mut config = settings_scenes::config(46);
    config["settings"]["sourceControlHosts"] = json!({"github": {"tokens": {}}});
    main_of_mut(&mut runtime).set_config(&config);
    config["settings"]["sourceControlHosts"] =
        json!({"github": {"tokens": {"github.com": "••••••"}}});
    main_of_mut(&mut runtime).set_config(&config);
    settle(&mut runtime);
    assert!(runtime.find("remove-question").is_none());
}

fn number_of(runtime: &Runtime<App>, method: &str) -> u64 {
    let calls = actions(runtime);
    let found = calls.iter().rev().find_map(|action| match action {
        Action::Call { number, call } if call.method == method => Some(*number),
        _ => None,
    });
    found.expect("a call")
}

fn main_of_mut(runtime: &mut Runtime<App>) -> &mut talia_native::app::Main {
    runtime.state.main_mut().expect("the main screen")
}

fn script(path: &Path, words: &str) {
    std::fs::write(path, words).expect("a script");
    let run = std::fs::Permissions::from_mode(0o755);
    std::fs::set_permissions(path, run).expect("a program");
}

/// A `gh` that says it is signed in as `octo-keeper` and reaches nothing.
fn quiet_gh(home: &Home) {
    let bin = home.path().join("bin");
    std::fs::create_dir_all(&bin).expect("a folder");
    script(
        &bin.join("gh"),
        "#!/bin/sh\ncase \"$1\" in\n  --version) echo 'gh version 2.90.0 (2026-01-01)' ;;\n  \
         auth) echo '{\"hosts\":{\"github.com\":[{\"state\":\"success\",\"active\":true,\
         \"host\":\"github.com\",\"login\":\"octo-keeper\",\"tokenSource\":\"keyring\"}]}}' ;;\n  \
         *) exit 1 ;;\nesac\n",
    );
}

/// The files under the server's folder that hold `words`.
fn holding(folder: &Path, words: &str) -> Vec<String> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            found.extend(holding(&path, words));
        } else if std::fs::read(&path).is_ok_and(|bytes| {
            bytes
                .windows(words.len())
                .any(|part| part == words.as_bytes())
        }) {
            found.push(path.display().to_string());
        }
    }
    found
}

/// A proxy that only notes what it is asked for, and refuses it. A server sends through it every
/// request that is not for this machine.
struct Wall {
    url: String,
    asked: Arc<Mutex<Vec<String>>>,
}

impl Wall {
    fn new() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
        let url = format!("http://{}", listener.local_addr().expect("its address"));
        let asked = Arc::new(Mutex::new(Vec::new()));
        let noted = Arc::clone(&asked);
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let mut line = String::new();
                if BufReader::new(&stream).read_line(&mut line).is_err() {
                    continue;
                }
                let target = line.split_whitespace().nth(1).unwrap_or_default();
                noted.lock().expect("the notes").push(target.to_owned());
                // One that has gone does not hear it, and need not.
                let _ = stream.write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n");
            }
        });
        Self { url, asked }
    }

    fn variables(&self) -> [(&str, &str); 5] {
        [
            ("NODE_USE_ENV_PROXY", "1"),
            // Whatever the machine exempts from its proxy is asked through the wall too.
            ("NO_PROXY", ""),
            ("no_proxy", ""),
            ("http_proxy", &self.url),
            ("https_proxy", &self.url),
        ]
    }

    fn asked(&self) -> Vec<String> {
        self.asked.lock().expect("the notes").clone()
    }
}

/// What every server downloads for itself when it starts: lists of models and their prices.
const ITS_OWN: &str = "raw.githubusercontent.com:443";

#[test]
fn a_token_is_kept_by_a_real_server_and_taken_away_again() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    quiet_gh(&home);
    let wall = Wall::new();
    let (server, link) = tokio.block_on(async {
        let server = Server::start_with(&home, 0, &wall.variables()).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        server.create_thread(&session, "one", "First thread").await;
        let link = server.new_pairing_url(&session).await;
        (server, link)
    });
    let store = Store::in_home(&home.path().join("home"));
    let host = host_with(store, now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(
        &mut runtime,
        "opening the thread",
        |runtime| matches!(&runtime.state.screen, Screen::Main(main) if main.thread().is_some()),
    );
    let shows = |key: &'static str| move |runtime: &Runtime<App>| runtime.find(key).is_some();
    until(&mut runtime, "the settings", shows("open-settings"));
    runtime.click("open-settings");
    until(&mut runtime, "the sections", shows("nav-source-control"));
    runtime.click("nav-source-control");
    until(&mut runtime, "what the server finds", |runtime| {
        says(runtime, "Signed in as")
    });
    until(&mut runtime, "the trackers", shows("tracker:linear:"));

    runtime.click("host:github");
    until(&mut runtime, "the form", shows("token"));
    // Never github.com: the server asks it about a token that is saved for it. No address answers
    // to this name.
    let host = main_of_mut(&mut runtime)
        .tracker_host_mut()
        .expect("the host");
    host.text = "github.invalid".to_owned();
    runtime.click("token");
    runtime.frame(FRAME);
    enter(&mut runtime, SECRET);
    let saved = "remove:token:github:github.invalid";
    until(&mut runtime, "the saved token", shows(saved));
    until(&mut runtime, "the list from after it", |runtime| {
        main_of(runtime).locked(true).is_none()
    });
    assert!(!shown(&runtime).contains(SECRET));
    let base = home.path().join("base");
    let kept = holding(&base, SECRET);
    assert!(kept.len() == 1 && kept[0].contains("secrets"), "{kept:?}");
    assert!(holding(&home.path().join("home"), SECRET).is_empty());

    runtime.click(saved);
    let yes = "remove-yes:token:github:github.invalid";
    until(&mut runtime, "the question", shows(yes));
    wait_out_a_double_click(&mut runtime);
    runtime.click(yes);
    until(&mut runtime, "the token gone", |runtime| {
        runtime.find(saved).is_none()
    });
    assert!(holding(&base, SECRET).is_empty());
    drop(runtime);
    tokio.block_on(server.kill());
    // No host, tracker or anything else was asked for.
    let asked = wall.asked();
    assert!(asked.iter().all(|one| one == ITS_OWN), "{asked:?}");
}

#[test]
fn bitbuckets_credentials_and_the_offer_switch_are_taken_by_a_real_server() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    quiet_gh(&home);
    let wall = Wall::new();
    let (server, link) = tokio.block_on(async {
        let server = Server::start_with(&home, 0, &wall.variables()).await;
        let link = server.pairing_url.clone();
        (server, link)
    });
    let store = Store::in_home(&home.path().join("home"));
    let host = host_with(store, now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    let shows = |key: &'static str| move |runtime: &Runtime<App>| runtime.find(key).is_some();
    until(&mut runtime, "the settings", shows("open-settings"));
    runtime.click("open-settings");
    until(&mut runtime, "the sections", shows("nav-source-control"));
    runtime.click("nav-source-control");
    until(&mut runtime, "Bitbucket", shows("host:bitbucket"));

    press(&mut runtime, "host:bitbucket");
    press(&mut runtime, "field:apiToken");
    enter_quietly(&mut runtime, SECRET);
    press(&mut runtime, "field:email");
    enter_quietly(&mut runtime, "mira@example.com");
    press(&mut runtime, "save-token");
    let saved = "remove:fields:bitbucket:email+apiToken:mira@example.com";
    until(&mut runtime, "the saved credentials", shows(saved));
    until(&mut runtime, "the list from after them", |runtime| {
        main_of(runtime).locked(false).is_none()
    });
    assert!(!shown(&runtime).contains(SECRET));
    let base = home.path().join("base");
    let kept = holding(&base, SECRET);
    assert!(kept.len() == 1 && kept[0].contains("secrets"), "{kept:?}");

    press(&mut runtime, saved);
    press(
        &mut runtime,
        "remove-yes:fields:bitbucket:email+apiToken:mira@example.com",
    );
    until(&mut runtime, "the credentials gone", |runtime| {
        runtime.find(saved).is_none()
    });
    assert!(holding(&base, SECRET).is_empty());

    until(&mut runtime, "the list from after that", |runtime| {
        main_of(runtime).locked(false).is_none()
    });
    press(&mut runtime, "offer:github");
    until(&mut runtime, "the switch kept", |_| {
        !holding(&base, "offeredSourceControlProviders").is_empty()
    });
    drop(runtime);
    tokio.block_on(server.kill());
    // Bitbucket may be asked about what was saved for it, and stops at the wall.
    let asked = wall.asked();
    assert!(
        asked
            .iter()
            .all(|one| one == ITS_OWN || one == "api.bitbucket.org:443"),
        "{asked:?}"
    );
}

/// The server reads the token from the provider: the app sends and is told only where from.
#[test]
fn a_hosts_token_is_read_from_a_secret_provider_by_a_real_server() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new().feature_flags("secret_providers");
    quiet_gh(&home);
    stand_in_vault(&home);
    let wall = Wall::new();
    let (server, link) = tokio.block_on(async {
        let server = Server::start_with(&home, 0, &wall.variables()).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        server.create_thread(&session, "one", "First thread").await;
        let patch = json!({"patch": {"secretProviders": {"vault": {
            "kind": "one_password", "label": "Vault",
            "config": {"account": "example.1password.com"},
        }}}});
        ask(&session, "server.updateSettings", &patch).await;
        let link = server.new_pairing_url(&session).await;
        (server, link)
    });
    let store = Store::in_home(&home.path().join("home"));
    let host = host_with(store, now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(
        &mut runtime,
        "opening the thread",
        |runtime| matches!(&runtime.state.screen, Screen::Main(main) if main.thread().is_some()),
    );
    let shows = |key: &'static str| move |runtime: &Runtime<App>| runtime.find(key).is_some();
    until(&mut runtime, "the settings", shows("open-settings"));
    runtime.click("open-settings");
    until(&mut runtime, "the sections", shows("nav-source-control"));
    runtime.click("nav-source-control");
    until(&mut runtime, "what the server finds", |runtime| {
        says(runtime, "Signed in as")
    });
    until(&mut runtime, "the trackers", shows("tracker:linear:"));
    runtime.click("host:github");
    until(&mut runtime, "the form", shows("token-source-trigger"));
    let main = main_of_mut(&mut runtime);
    main.tracker_host_mut().expect("the host").text = "github.invalid".to_owned();
    main.tracker_host_typed();
    runtime.frame(FRAME);
    press(&mut runtime, "token-source-trigger");
    let found = runtime
        .elements()
        .into_iter()
        .find(|one| one.role == "option" && one.accessible_name.as_deref() == Some("Vault"));
    let option = found.expect("the provider").path;
    runtime.click(&option);
    settle(&mut runtime);
    press(&mut runtime, "token-reference");
    for letter in "op://walk/item/field".chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(&mut runtime);
    press(&mut runtime, "save-token");
    let saved = "remove:token:github:github.invalid";
    until(&mut runtime, "the saved token", shows(saved));
    let tokens = &main_of(&runtime).server_config().settings()["sourceControlHosts"]["github"];
    assert_eq!(
        tokens["tokens"]["github.invalid"],
        json!({"provider": "vault", "reference": "op://walk/item/field"})
    );
    assert!(main_of(&runtime).may_check_secrets());
    let config = main_of(&runtime).server_config().value().to_string();
    assert!(!config.contains(VALUE) && !shown(&runtime).contains(VALUE));
    assert!(holding(&home.path().join("base"), VALUE).is_empty());
    assert!(holding(&home.path().join("home"), VALUE).is_empty());
    drop(runtime);
    tokio.block_on(server.kill());
}

/// What the tests above rest on: what a server asks GitHub goes to the wall and no further.
#[test]
fn a_server_in_a_test_asks_the_wall_and_not_github() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    quiet_gh(&home);
    let wall = Wall::new();
    // A token in the environment, which the server checks with GitHub when it is asked what it
    // finds.
    let mut variables = wall.variables().to_vec();
    variables.push(("GH_TOKEN", SECRET));
    let (server, link) = tokio.block_on(async {
        let server = Server::start_with(&home, 0, &variables).await;
        let link = server.pairing_url.clone();
        (server, link)
    });
    let store = Store::in_home(&home.path().join("home"));
    let host = host_with(store, now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(&mut runtime, "the settings", |runtime| {
        runtime.find("open-settings").is_some()
    });
    runtime.click("open-settings");
    until(&mut runtime, "the sections", |runtime| {
        runtime.find("nav-source-control").is_some()
    });
    runtime.click("nav-source-control");
    until(&mut runtime, "GitHub to be asked", |_| {
        wall.asked().iter().any(|one| one == "api.github.com:443")
    });
    drop(runtime);
    tokio.block_on(server.kill());
}

/// Gives the app the server's settings with `bitbucket` saved, or none at all.
fn settings_say(runtime: &mut Runtime<App>, bitbucket: Option<Value>) {
    let main = main_of_mut(runtime);
    let mut config = main.server_config().value().clone();
    match bitbucket {
        Some(saved) => config["settings"]["sourceControlHosts"]["bitbucket"] = saved,
        None => config["settings"] = Value::Null,
    }
    main.set_config(&config);
    settle(runtime);
}

fn save_an_access_token(runtime: &mut Runtime<App>) -> Value {
    down(runtime);
    press(runtime, "field:accessToken");
    enter_quietly(runtime, SECRET);
    down(runtime);
    press(runtime, "save-token");
    let calls = sent(runtime, "server.updateSettings");
    calls.last().expect("a save")["patch"]["sourceControlHosts"]["bitbucket"].clone()
}

#[test]
fn a_removed_email_is_not_brought_back_by_the_next_save() {
    let mut runtime = scene("source-control-fields");
    down(&mut runtime);
    let key = "fields:bitbucket:email+apiToken:mira@example.com";
    press(&mut runtime, &format!("remove:{key}"));
    press(&mut runtime, &format!("remove-yes:{key}"));
    looked_again(&mut runtime, "server.updateSettings", Ok(json!({})));
    settings_say(&mut runtime, Some(json!({})));
    assert_eq!(
        save_an_access_token(&mut runtime),
        json!({"accessToken": SECRET})
    );
}

#[test]
fn a_save_does_not_wipe_an_email_saved_meanwhile_elsewhere() {
    for known in [true, false] {
        let mut runtime = scene("source-control");
        if known {
            settings_say(&mut runtime, Some(json!({})));
        } else {
            settings_say(&mut runtime, None);
        }
        press(&mut runtime, "host:bitbucket");
        if !known {
            // Off until the server has said what it keeps.
            down(&mut runtime);
            let _ = runtime.try_click("field:accessToken");
            enter_quietly(&mut runtime, "x");
            let form = main_of(&runtime).tracker_form().expect("the form");
            assert!(form.fields.iter().all(|one| one.1.text.is_empty()));
        }
        settings_say(&mut runtime, Some(json!({"email": "mira@example.com"})));
        let form = main_of(&runtime).tracker_form().expect("the form");
        assert_eq!(form.fields[1].1.text, "mira@example.com");
        assert_eq!(
            save_an_access_token(&mut runtime),
            json!({"accessToken": SECRET})
        );
    }
}

#[test]
fn a_session_that_may_not_write_the_settings_is_given_nothing_to_press() {
    let mut runtime = scene("source-control-token");
    main_of_mut(&mut runtime).may_write_trackers(Some(false));
    settle(&mut runtime);
    type_token(&mut runtime, SECRET);
    assert!(says(&runtime, "may not change the server's settings"));
    main_of_mut(&mut runtime).save_token();
    main_of_mut(&mut runtime).set_offered("github", "GitHub", false);
    runtime.click("offer:github");
    let saved = Removal::Token {
        kind: "github",
        host: "github.com".to_owned(),
    };
    main_of_mut(&mut runtime).ask_forget(saved);
    settle(&mut runtime);
    assert!(main_of(&runtime).forget_asked().is_none());
    assert!(sent(&runtime, "server.updateSettings").is_empty());
}

#[test]
fn the_switch_takes_the_answers_settings_and_says_when_none_came() {
    let mut runtime = scene("source-control");
    let main = main_of_mut(&mut runtime);
    let mut settings = main.server_config().settings().clone();
    settings["offeredSourceControlProviders"] = json!({"github": false});
    press(&mut runtime, "offer:github");
    answer(&mut runtime, "server.updateSettings", Ok(settings));
    assert_eq!(main_of(&runtime).host_offered("github"), Some(false));

    press(&mut runtime, "offer:github");
    answer(&mut runtime, "server.updateSettings", Err(broke()));
    assert!(says(
        &runtime,
        "No answer from the server: GitHub may have been switched."
    ));
}

#[test]
fn a_switch_not_answered_when_the_server_is_paired_again_is_mentioned() {
    let mut runtime = scene("source-control");
    press(&mut runtime, "offer:github");
    crate::rewind::pair_the_same_again(&mut runtime);
    assert!(says(&runtime, "It may have been switched."));
}

/// Brings `key` into sight and presses it.
fn reach(runtime: &mut Runtime<App>, key: &str) {
    runtime.update(|_, tx| tx.scroll_center(key.to_owned()));
    settle(runtime);
    runtime.click(key);
    settle(runtime);
}

/// Chooses the option at `at` of a select.
fn pick(runtime: &mut Runtime<App>, select: &str, at: &str) {
    reach(runtime, &format!("{select}-trigger"));
    runtime.click(&format!("{select}-option-{at}"));
    settle(runtime);
}

/// The last change of the settings that was asked for.
fn patched(runtime: &Runtime<App>) -> Value {
    let last = sent(runtime, "server.updateSettings").pop();
    last.expect("a change")["patch"].clone()
}

/// The server's settings with `more` in them, as they come after a change.
fn settings_now(runtime: &mut Runtime<App>, more: Value) {
    let main = main_of_mut(runtime);
    let mut config = main.server_config().value().clone();
    for (key, value) in more.as_object().expect("settings") {
        config["settings"][key] = value.clone();
    }
    main.set_config(&config);
    settle(runtime);
}

/// Types into a field of several lines and leaves it, which sends it.
fn write(runtime: &mut Runtime<App>, key: &str, words: &str) {
    reach(runtime, key);
    enter_quietly(runtime, words);
    runtime.update(|_, tx| tx.blur());
    settle(runtime);
}

#[test]
fn the_writing_style_is_chosen_and_its_own_instructions_written() {
    let mut runtime = scene("source-control");
    let field = "set-source-control-writing-instructions";
    assert!(runtime.find(field).is_none());
    pick(&mut runtime, "set-source-control-writing-style", "2");
    assert_eq!(
        patched(&runtime),
        json!({"sourceControlWritingStyle": {"mode": "custom"}})
    );
    settings_now(
        &mut runtime,
        json!({"sourceControlWritingStyle": {"mode": "custom"}}),
    );
    write(&mut runtime, field, "Be short.");
    assert_eq!(
        patched(&runtime),
        json!({"sourceControlWritingStyle": {"customInstructions": "Be short."}})
    );
    reach(&mut runtime, "set-follow-change-request-templates");
    assert_eq!(
        patched(&runtime),
        json!({"sourceControlWritingStyle": {"followChangeRequestTemplates": false}})
    );
}

#[test]
fn a_writer_of_its_own_is_switched_on_given_a_model_and_switched_off() {
    let mut runtime = scene("source-control");
    let key = "sourceControlWriterModelSelection";
    assert!(runtime.find("writer-model-trigger").is_none());
    reach(&mut runtime, "own-source-control-writer-model");
    let start = patched(&runtime)[key].clone();
    // It starts from the text generation model's provider, or the first that can.
    assert!(start["instanceId"].is_string(), "{start}");
    settings_now(&mut runtime, json!({ key: start }));
    reach(&mut runtime, "writer-model-trigger");
    runtime.click("models-tab:claudeAgent");
    settle(&mut runtime);
    runtime.click("model:claudeAgent:claude-opus-5-5");
    settle(&mut runtime);
    let chosen = patched(&runtime)[key].clone();
    assert_eq!(chosen["model"], "claude-opus-5-5");
    settings_now(&mut runtime, json!({ key: chosen }));
    reach(&mut runtime, "writer-effort-trigger");
    runtime.click("option:effort:High");
    settle(&mut runtime);
    assert_eq!(patched(&runtime)[key]["options"][0]["value"], "high");
    reach(&mut runtime, "own-source-control-writer-model");
    assert_eq!(patched(&runtime), json!({ key: null }));
}

#[test]
fn review_guides_are_switched_on_with_a_model_and_instructions() {
    let mut runtime = scene("source-control");
    let key = "reviewGuideModelSelection";
    assert!(runtime.find("own-review-guide-model").is_none());
    reach(&mut runtime, "set-review-guides");
    assert_eq!(patched(&runtime), json!({"reviewGuidesEnabled": true}));
    settings_now(&mut runtime, json!({"reviewGuidesEnabled": true}));
    reach(&mut runtime, "own-review-guide-model");
    assert!(patched(&runtime)[key]["model"].is_string());
    write(&mut runtime, "set-review-guide-instructions", "Tests last.");
    assert_eq!(
        patched(&runtime),
        json!({"reviewGuideInstructions": "Tests last."})
    );
}

#[test]
fn how_pull_requests_are_merged_is_set() {
    let mut runtime = scene("source-control");
    reach(&mut runtime, "set-remove-agent-credits-on-merge");
    assert_eq!(
        patched(&runtime),
        json!({"removeAgentCreditsOnMerge": true})
    );
    pick(&mut runtime, "set-pull-request-merge-method", "2");
    assert_eq!(
        patched(&runtime),
        json!({"pullRequestMergeMethod": "squash"})
    );
}

fn github_hosts(runtime: &Runtime<App>) -> Value {
    patched(runtime)["sourceControlHosts"]["github"]["hosts"].clone()
}

/// The server's GitHub choices as they come after a change.
fn hosts_now(runtime: &mut Runtime<App>, hosts: Value) {
    let main = main_of_mut(runtime);
    let mut settings = main.server_config().settings().clone();
    settings["sourceControlHosts"]["github"]["hosts"] = hosts;
    let mut config = main.server_config().value().clone();
    config["settings"] = settings.clone();
    main.set_config(&config);
    answer(runtime, "server.updateSettings", Ok(settings));
    answer(
        runtime,
        trackers::DISCOVER,
        Ok(trackers_scenes::two_logins()),
    );
    answer(runtime, trackers::LIST, Ok(trackers_scenes::accounts()));
}

fn open_with(runtime: &mut Runtime<App>, chooser: &str, choice: &str) {
    reach(runtime, chooser);
    reach(runtime, &format!("{chooser}:{choice}"));
}

#[test]
fn a_hosts_default_account_is_chosen_and_given_back_to_gh() {
    let mut runtime = scene("source-control-accounts");
    assert!(says(&runtime, "can't be used"));
    reach(&mut runtime, "reveal-accounts");
    assert!(says(
        &runtime,
        "Toggle source control account visibility: old-mira"
    ));
    let rule = json!({"harbour": "mira-works"});
    open_with(&mut runtime, "pin:github.com", "mira-works");
    let chosen = github_hosts(&runtime);
    assert_eq!(
        chosen,
        json!({"github.com": {"enabled": true, "account": "mira-works", "owners": rule}})
    );
    hosts_now(&mut runtime, chosen);
    open_with(&mut runtime, "pin:github.com", "active");
    assert_eq!(
        github_hosts(&runtime),
        json!({"github.com": {"enabled": true, "owners": rule}})
    );
}

#[test]
fn a_host_is_turned_off_and_an_unsent_choice_is_said() {
    let mut runtime = scene("source-control-accounts");
    reach(&mut runtime, "use:github.com");
    assert_eq!(github_hosts(&runtime)["github.com"]["enabled"], false);
    answer(&mut runtime, "server.updateSettings", Err(broke()));
    assert!(says(
        &runtime,
        "No answer from the server: the GitHub account choice may have been saved."
    ));
}

#[test]
fn an_override_is_added_changed_and_removed() {
    let mut runtime = scene("source-control-accounts");
    open_with(
        &mut runtime,
        "add-override:github.com",
        "repository:harbour/buoys",
    );
    let added = github_hosts(&runtime);
    // It starts on a login the repository does not read as already.
    assert_eq!(
        added["github.com"]["repositories"],
        json!({"harbour/buoys": "octo-keeper"})
    );
    hosts_now(&mut runtime, added);
    let row = "rule:github.com:repository:harbour/buoys";
    open_with(&mut runtime, row, "mira-works");
    let changed = github_hosts(&runtime);
    assert_eq!(
        changed["github.com"]["repositories"],
        json!({"harbour/buoys": "mira-works"})
    );
    hosts_now(&mut runtime, changed);
    reach(&mut runtime, "drop:github.com:repository:harbour/buoys");
    assert!(
        github_hosts(&runtime)["github.com"]
            .get("repositories")
            .is_none()
    );
}

#[test]
fn a_project_is_bound_to_a_second_team_and_unbound_from_both() {
    let mut runtime = scene("source-control-teams");
    let projects: Vec<String> = main_of(&runtime)
        .view
        .shell
        .projects
        .iter()
        .map(|one| one.id.clone())
        .collect();
    let project = projects[0].clone();
    let chooser = format!("bind:linear::{project}");
    open_with(&mut runtime, &chooser, "BUOY");
    assert_eq!(
        sent(&runtime, "issueTrackers.bindProject").pop(),
        Some(json!({"projectId": project, "binding":
            {"tracker": "linear", "scope": "TIDE", "additionalScopes": ["BUOY"]}}))
    );
    answer(&mut runtime, "issueTrackers.bindProject", Ok(json!(null)));
    answer(
        &mut runtime,
        trackers::DISCOVER,
        Ok(trackers_scenes::found()),
    );
    answer(
        &mut runtime,
        trackers::LIST,
        Ok(trackers_scenes::teams(&projects)),
    );
    reach(&mut runtime, &format!("{chooser}:TIDE"));
    assert_eq!(
        sent(&runtime, "issueTrackers.bindProject").pop(),
        Some(json!({"projectId": project, "binding": null}))
    );
    answer(&mut runtime, "issueTrackers.bindProject", Err(broke()));
    assert!(says(&runtime, "may have been changed."));
}

#[test]
fn the_writing_styles_arrow_also_takes_the_instructions_back() {
    let mut runtime = scene("source-control");
    let arrow = "reset-source-control-writing-style";
    assert!(runtime.find(arrow).is_none());
    settings_now(
        &mut runtime,
        json!({"sourceControlWritingStyle": {"mode": "repo_conventions",
            "customInstructions": "Be short."}}),
    );
    reach(&mut runtime, arrow);
    let sent = sent(&runtime, "server.updateSettings");
    let cleared = json!({"sourceControlWritingStyle": {"customInstructions": ""}});
    assert!(sent.iter().any(|one| one["patch"] == cleared), "{sent:?}");
}

#[test]
fn rules_saved_in_other_letters_are_the_servers_and_are_written_clean() {
    let mut runtime = scene("source-control-accounts");
    settings_now(
        &mut runtime,
        json!({"sourceControlHosts": {"github": {"hosts": {"GitHub.com":
            {"account": " mira-works ", "owners": {"Harbour": "octo-keeper"}}}}}}),
    );
    reach(&mut runtime, "reveal-accounts");
    assert!(says(&runtime, "GitHub account for github.com: mira-works"));
    reach(&mut runtime, "drop:github.com:owner:harbour");
    assert_eq!(
        github_hosts(&runtime),
        json!({"github.com": {"enabled": true, "account": "mira-works"}})
    );
}

#[test]
fn after_a_lost_answer_the_rules_wait_for_the_settings_as_they_are_now() {
    let mut runtime = scene("source-control-accounts");
    reach(&mut runtime, "use:github.com");
    // While it is not answered another press sends nothing.
    reach(&mut runtime, "drop:github.com:owner:harbour");
    assert_eq!(sent(&runtime, "server.updateSettings").len(), 1);
    answer(&mut runtime, "server.updateSettings", Err(broke()));
    answer(
        &mut runtime,
        trackers::DISCOVER,
        Ok(trackers_scenes::two_logins()),
    );
    answer(
        &mut runtime,
        trackers::LIST,
        Ok(trackers_scenes::accounts()),
    );
    assert!(says(&runtime, "Reading the settings again…"));
    reach(&mut runtime, "drop:github.com:owner:harbour");
    assert_eq!(sent(&runtime, "server.updateSettings").len(), 1);
    // The change had landed: the next one is made from it.
    let mut now = main_of(&runtime).server_config().settings().clone();
    now["sourceControlHosts"]["github"]["hosts"]["github.com"]["enabled"] = json!(false);
    answer(&mut runtime, "server.getSettings", Ok(now));
    reach(&mut runtime, "use:github.com");
    assert_eq!(sent(&runtime, "server.updateSettings").len(), 2);
    assert_eq!(github_hosts(&runtime)["github.com"]["enabled"], true);
}

#[test]
fn settings_that_could_not_be_read_are_offered_to_be_read_again() {
    let mut runtime = scene("source-control-accounts");
    reach(&mut runtime, "use:github.com");
    answer(&mut runtime, "server.updateSettings", Err(broke()));
    answer(
        &mut runtime,
        trackers::DISCOVER,
        Ok(trackers_scenes::two_logins()),
    );
    answer(
        &mut runtime,
        trackers::LIST,
        Ok(trackers_scenes::accounts()),
    );
    answer(&mut runtime, "server.getSettings", Err(broke()));
    assert!(says(&runtime, "The settings could not be read."));
    reach(&mut runtime, "read-settings-again");
    assert!(says(&runtime, "Reading the settings again…"));
    let settings = main_of(&runtime).server_config().settings().clone();
    answer(&mut runtime, "server.getSettings", Ok(settings));
    reach(&mut runtime, "use:github.com");
    assert_eq!(sent(&runtime, "server.updateSettings").len(), 2);
}

#[test]
fn a_managed_policy_leaves_the_rules_and_tokens_as_they_are() {
    let mut runtime = scene("source-control-accounts");
    let main = main_of_mut(&mut runtime);
    let mut config = main.server_config().value().clone();
    config["managedPolicy"] =
        json!({"organization": "Example Corp", "lockedSettings": ["sourceControlHosts"]});
    main.set_config(&config);
    settle(&mut runtime);
    assert!(says(&runtime, "Managed by Example Corp."));
    reach(&mut runtime, "use:github.com");
    reach(&mut runtime, "drop:github.com:owner:harbour");
    reach(&mut runtime, "remove:token:github:github.com");
    assert!(main_of(&runtime).forget_asked().is_none());
    assert!(sent(&runtime, "server.updateSettings").is_empty());
}

#[test]
fn a_repositorys_rule_with_a_login_that_is_gone_says_which_is_used() {
    let mut runtime = scene("source-control-accounts");
    settings_now(
        &mut runtime,
        json!({"sourceControlHosts": {"github": {"hosts": {"github.com": {
            "owners": {"harbour": "mira-works"},
            "repositories": {"harbour/buoys": "old-mira"}}}}}}),
    );
    reach(&mut runtime, "reveal-accounts");
    assert!(says(
        &runtime,
        "harbour/buoys: this login is no longer signed in, so the owner's mira-works is used."
    ));
}

#[test]
fn a_rule_not_answered_when_the_server_is_paired_again_is_mentioned() {
    let mut runtime = scene("source-control-accounts");
    reach(&mut runtime, "use:github.com");
    crate::rewind::pair_the_same_again(&mut runtime);
    assert!(says(&runtime, "The change may have been made."));
}

/// The projects of the scene, by id.
fn project_ids(runtime: &Runtime<App>) -> Vec<String> {
    let projects = &main_of(runtime).view.shell.projects;
    projects.iter().map(|one| one.id.clone()).collect()
}

#[test]
fn a_second_accounts_project_is_unbound_under_its_id() {
    let mut runtime = scene("source-control-teams");
    let project = project_ids(&runtime).remove(0);
    let mut list = trackers_scenes::accounts();
    let second = &mut list["accounts"][0];
    second["account"] = json!("juno@example.com");
    second["scopes"] = json!([{"key": "QUAY", "name": "Quay"}]);
    second["scopeNoun"] = json!("team");
    list["accountBindings"] =
        json!({&project: {"tracker": "linear", "scope": "QUAY", "accountId": "a2"}});
    let main = main_of_mut(&mut runtime);
    main.read_accounts();
    answer(&mut runtime, trackers::LIST, Ok(list));
    main_of_mut(&mut runtime).toggle_tracker_form(Target::Account("linear:a2".to_owned()));
    settle(&mut runtime);
    open_with(&mut runtime, &format!("bind:linear:a2:{project}"), "QUAY");
    assert_eq!(
        sent(&runtime, "issueTrackers.bindProject").pop(),
        Some(json!({"projectId": project, "accountId": "a2", "binding": null}))
    );
    // Another press while it is not answered sends nothing.
    open_with(&mut runtime, &format!("bind:linear:a2:{project}"), "QUAY");
    assert_eq!(sent(&runtime, "issueTrackers.bindProject").len(), 1);
}

#[test]
fn a_project_with_as_many_scopes_as_it_can_read_is_offered_no_more() {
    let mut runtime = scene("source-control-teams");
    let project = project_ids(&runtime).remove(0);
    let keys: Vec<String> = (0..250).map(|at| format!("S{at}")).collect();
    let mut list = trackers_scenes::teams(std::slice::from_ref(&project));
    let offered = ["TIDE", "BUOY"].map(str::to_owned);
    let offered = offered.iter().chain(&keys);
    list["trackers"][0]["scopes"] = offered
        .map(|key| json!({"key": key, "name": key}))
        .collect();
    list["bindings"][&project]["additionalScopes"] = json!(keys);
    main_of_mut(&mut runtime).read_accounts();
    answer(&mut runtime, trackers::LIST, Ok(list));
    let chooser = format!("bind:linear::{project}");
    reach(&mut runtime, &chooser);
    assert!(runtime.find(&format!("{chooser}:S249")).is_some());
    assert!(runtime.find(&format!("{chooser}:BUOY")).is_none());
}

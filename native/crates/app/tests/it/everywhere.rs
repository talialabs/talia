//! The settings of every connected server at once, on two of them: "Desk" is shown.

use std::sync::Arc;

use rune::{Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::settings::Page;
use talia_native::app::{App, Main, Server};
use talia_native_client::connection::State;
use talia_native_client::{Action, Call, Event, Refusal};

use crate::window::main_of;
use crate::{scene, settle};

const DESK: &str = "env-desk";
const TOWER: &str = "env-tower";
const DEFAULT: &str = "defaultModelSelection";

fn tower<T>(runtime: &mut Runtime<App>, act: impl FnOnce(&mut Main) -> T) -> T {
    act(runtime.state.scripted_aside(TOWER).expect("the tower"))
}

/// The changes of the settings sent to a server, each with its number.
fn sent(main: &Main) -> Vec<(u64, Value)> {
    let Server::Scripted(actions) = &main.server else {
        panic!("a scene has no server");
    };
    let sent = actions.iter().filter_map(|action| match action {
        Action::Call { number, call } if call.method == "server.updateSettings" => {
            Some((*number, call.payload["patch"].clone()))
        }
        _ => None,
    });
    sent.collect()
}

fn to_tower(runtime: &mut Runtime<App>) -> Vec<Value> {
    let sent = tower(runtime, |main| sent(main));
    sent.into_iter().map(|(_, patch)| patch).collect()
}

fn to_desk(runtime: &Runtime<App>) -> Vec<Value> {
    let sent = sent(main_of(runtime));
    sent.into_iter().map(|(_, patch)| patch).collect()
}

fn change(runtime: &mut Runtime<App>, act: impl FnOnce(&mut Main)) {
    runtime.update(|app, _| act(app.main_mut().expect("the main screen")));
    settle(runtime);
}

fn model(account: &str) -> Value {
    json!({"instanceId": account, "model": "claude-opus-5-5"})
}

fn click(runtime: &mut Runtime<App>, key: &str) {
    assert!(runtime.find(key).is_some(), "no {key}");
    runtime.click(key);
    settle(runtime);
}

fn pick(runtime: &mut Runtime<App>, machine: &str) {
    click(runtime, "settings-machine-trigger");
    click(runtime, &format!("settings-machine-option-{machine}"));
}

fn notices(runtime: &Runtime<App>) -> Vec<(String, Option<String>)> {
    let said = main_of(runtime).notices_said().into_iter();
    said.map(|(_, title, text)| (title, text)).collect()
}

#[test]
fn a_default_model_is_saved_on_every_server() {
    let mut runtime = scene("settings-everywhere-threads");
    settle(&mut runtime);
    change(&mut runtime, |main| {
        main.change_scoped(DEFAULT, model("claude_spare"));
    });
    let wanted = [json!({DEFAULT: model("claude_spare")})];
    assert_eq!(to_desk(&runtime), wanted);
    assert_eq!(to_tower(&mut runtime), wanted);
}

#[test]
fn a_server_that_is_picked_keeps_the_change_to_itself() {
    let mut runtime = scene("settings-everywhere-threads");
    settle(&mut runtime);
    pick(&mut runtime, DESK);
    let spare = || model("claude_spare");
    change(&mut runtime, |main| main.change_scoped(DEFAULT, spare()));
    assert_eq!(to_desk(&runtime).len(), 1);
    assert!(to_tower(&mut runtime).is_empty());
    // It stays picked on the next page of this kind.
    change(&mut runtime, |main| main.open_settings(Page::Browser));
    let agents = |main: &mut Main| main.change_scoped("enableAgentBrowserAccess", json!(false));
    change(&mut runtime, agents);
    assert_eq!(to_desk(&runtime).len(), 2);
    assert!(to_tower(&mut runtime).is_empty());

    // The other one's page is its own.
    pick(&mut runtime, TOWER);
    assert_eq!(main_of(&runtime).settings_about(), Some(TOWER));
    click(&mut runtime, "set-agent-browser-access");
    assert_eq!(to_desk(&runtime).len(), 2);
    assert_eq!(to_tower(&mut runtime).len(), 1);

    // And all of them again.
    pick(&mut runtime, "all");
    assert_eq!(main_of(&runtime).settings_about(), None);
    change(&mut runtime, agents);
    assert_eq!(to_desk(&runtime).len(), 3);
    assert_eq!(to_tower(&mut runtime).len(), 2);
}

#[test]
fn a_row_says_where_it_differs_and_one_press_makes_it_the_same() {
    let mut runtime = scene("settings-everywhere-threads");
    settle(&mut runtime);
    let words = |runtime: &Runtime<App>| {
        let texts = runtime.elements().into_iter().filter_map(|one| one.text);
        texts
            .filter(|text| text.starts_with("Different on"))
            .count()
    };
    assert_eq!(words(&runtime), 1);
    click(&mut runtime, "everywhere-defaultModelSelection");
    // Until the other server answers the row says that it saves, and cannot be pressed again.
    let saving = |runtime: &Runtime<App>| {
        let texts = runtime.elements().into_iter().filter_map(|one| one.text);
        texts.filter(|text| text.starts_with("Saving on")).count()
    };
    assert_eq!((words(&runtime), saving(&runtime)), (0, 1));
    assert!(runtime.find("everywhere-defaultModelSelection").is_none());
    // This server has it, so only the other is told.
    assert!(to_desk(&runtime).is_empty());
    let there = tower(&mut runtime, |main| sent(main));
    let [(number, patch)] = there.as_slice() else {
        panic!("{there:?}");
    };
    assert_eq!(*patch, json!({DEFAULT: model("claudeAgent")}));
    let mut settings = tower(&mut runtime, |main| main.server_config().settings().clone());
    settings[DEFAULT] = model("claudeAgent");
    let number = *number;
    tower(&mut runtime, |main| {
        let answer = Ok(settings);
        main.heard(Event::Answered { number, answer });
    });
    settle(&mut runtime);
    runtime.update(|_, _| ());
    settle(&mut runtime);
    assert_eq!((words(&runtime), saving(&runtime)), (0, 0));
    assert!(notices(&runtime).is_empty());
}

#[test]
fn a_server_that_did_not_take_a_change_is_named() {
    let mut runtime = scene("settings-everywhere-threads");
    settle(&mut runtime);
    // An account that only the shown server has is not sent to the other.
    change(&mut runtime, |main| {
        main.change_scoped(DEFAULT, model("claude_elsewhere"));
    });
    assert_eq!(to_desk(&runtime).len(), 1);
    assert!(to_tower(&mut runtime).is_empty());
    let said = notices(&runtime);
    assert_eq!(said.len(), 1, "{said:?}");
    assert_eq!(said[0].0, "Setting not saved on Tower");
    let why = said[0].1.as_deref().expect("a reason");
    assert!(why.starts_with("This model is unavailable there."));

    // One that is refused, and one that is dropped without a word.
    let answer = |runtime: &mut Runtime<App>, answer: Result<Value, Refusal>| {
        tower(runtime, |main| {
            let (number, _) = sent(main).pop().expect("a change");
            main.heard(Event::Answered { number, answer });
        });
        settle(runtime);
    };
    change(&mut runtime, |main| {
        main.change_scoped("defaultThreadEnvMode", json!("worktree"));
    });
    let refusal = Refusal {
        tag: "EnvironmentAuthorizationError".to_owned(),
        text: "Not allowed here.".to_owned(),
    };
    answer(&mut runtime, Err(refusal));
    let said = notices(&runtime);
    assert!(
        said.contains(&(
            "Setting not saved on Tower".to_owned(),
            Some("Not allowed here.".to_owned())
        )),
        "{said:?}"
    );
    change(&mut runtime, |main| {
        main.change_scoped("defaultThreadEnvMode", json!("worktree"));
    });
    let same = tower(&mut runtime, |main| main.server_config().settings().clone());
    answer(&mut runtime, Ok(same));
    let said = notices(&runtime);
    let unknown = |text: &Option<String>| {
        text.as_deref()
            .is_some_and(|text| text.contains("does not support"))
    };
    assert!(said.iter().any(|(_, text)| unknown(text)), "{said:?}");
}

/// What the list of models would not offer for all is not sent past it either.
#[test]
fn a_model_that_cannot_do_the_job_on_a_server_is_not_saved_there() {
    let mut runtime = scene("settings-everywhere-threads");
    settle(&mut runtime);
    let project = main_of(&runtime).view.shell.projects[0].id.clone();
    let there = format!("tower-{project}");
    tower(&mut runtime, |main| {
        let mut config = main.server_config().value().clone();
        let mut providers = config["providers"].as_array_mut().into_iter().flatten();
        let spare = providers.find(|one| one["instanceId"] == "claude_spare");
        spare.expect("the account")["supportsTextGeneration"] = json!(false);
        config["settings"]["projectSettingsOverrides"] =
            json!({there: {"providerInstances": {"claude_spare": {"enabled": false}}}});
        main.set_config(&config);
    });
    settle(&mut runtime);
    let give = |runtime: &mut Runtime<App>, key: &'static str| {
        change(runtime, |main| {
            main.change_scoped(key, model("claude_spare"))
        });
    };
    // It writes no text there.
    give(&mut runtime, "textGenerationModelSelection");
    assert_eq!(to_desk(&runtime).len(), 1);
    assert!(to_tower(&mut runtime).is_empty());
    assert_eq!(notices(&runtime).len(), 1);
    // It works in threads.
    give(&mut runtime, DEFAULT);
    assert_eq!(to_tower(&mut runtime).len(), 1);
    // But not in those of this project.
    change(&mut runtime, |main| {
        main.set_settings_scope(Some(project.clone()));
    });
    give(&mut runtime, DEFAULT);
    assert_eq!(to_desk(&runtime).len(), 3);
    assert_eq!(to_tower(&mut runtime).len(), 1);
}

#[test]
fn a_projects_setting_goes_to_that_project_of_every_server() {
    let mut runtime = scene("settings-everywhere-threads");
    settle(&mut runtime);
    let project = main_of(&runtime).view.shell.projects[0].id.clone();
    change(&mut runtime, |main| {
        main.set_settings_scope(Some(project.clone()));
    });
    change(&mut runtime, |main| {
        main.change_scoped("defaultRuntimeMode", json!("auto"));
    });
    let entry =
        |id: String| json!({"projectSettingsOverrides": {id: {"defaultRuntimeMode": "auto"}}});
    assert_eq!(to_desk(&runtime), [entry(project.clone())]);
    assert_eq!(to_tower(&mut runtime), [entry(format!("tower-{project}"))]);
}

#[test]
fn a_rule_that_deletes_names_every_server_it_deletes_on() {
    let mut runtime = scene("settings-everywhere-worktrees");
    settle(&mut runtime);
    let texts = |runtime: &Runtime<App>| {
        let texts = runtime.elements().into_iter().filter_map(|one| one.text);
        texts.collect::<Vec<_>>().join("\n")
    };
    assert!(texts(&runtime).contains("A rule deletes at once on Desk and Tower,"));
    change(&mut runtime, |main| {
        main.set_cleanup_flag(talia_native_client::upkeep::Flag::Unchanged, true);
    });
    let wanted = [json!({"storageCleanup": {"worktreeUnchanged": true}})];
    assert_eq!(to_desk(&runtime), wanted);
    assert_eq!(to_tower(&mut runtime), wanted);
    pick(&mut runtime, DESK);
    assert!(texts(&runtime).contains("A rule deletes at once on Desk,"));
}

/// The page of providers is one server's, but for the settings that are of no account.
#[test]
fn the_settings_for_all_providers_go_to_every_server() {
    let mut runtime = scene("settings-everywhere-providers");
    settle(&mut runtime);
    change(&mut runtime, |main| {
        main.set_background_interval(
            talia_native_client::upkeep::background::Interval::ProviderHealth,
            600,
        );
    });
    assert_eq!(to_desk(&runtime).len(), 1);
    assert_eq!(to_desk(&runtime), to_tower(&mut runtime));
}

/// What belongs to a server, and what is changed outside the settings, goes nowhere else.
#[test]
fn nothing_else_goes_to_the_other_server() {
    let mut runtime = scene("settings-everywhere-threads");
    settle(&mut runtime);
    change(&mut runtime, |main| {
        main.close_settings();
        main.change_settings(json!({"patch": {"environmentIcon": "laptop"}}));
        main.change_scoped("threadGroupsEnabled", json!(true));
    });
    assert_eq!(to_desk(&runtime).len(), 2);
    assert!(to_tower(&mut runtime).is_empty());
}

/// A server that was put aside with a page about all of them open is about itself when it is
/// picked on another's.
#[test]
fn a_page_that_was_left_open_is_of_its_server_alone_once_it_is_picked() {
    let mut runtime = scene("settings-everywhere-threads");
    settle(&mut runtime);
    change(&mut runtime, |main| main.open_settings(Page::Browser));
    tower(&mut runtime, |main| main.open_settings(Page::Browser));
    pick(&mut runtime, TOWER);
    click(&mut runtime, "set-agent-browser-access");
    assert_eq!(to_tower(&mut runtime).len(), 1);
    assert!(to_desk(&runtime).is_empty());
}

#[test]
fn what_is_typed_on_the_page_of_a_picked_server_is_its_own() {
    let mut runtime = scene("settings-everywhere-threads");
    settle(&mut runtime);
    pick(&mut runtime, TOWER);
    let now = runtime.state.now;
    let rows = |main: &mut Main| -> Vec<String> {
        let rows = main.snooze_rows(now);
        rows.iter().map(|row| row.amount.text.clone()).collect()
    };
    let before = tower(&mut runtime, rows);
    let field = runtime
        .elements()
        .into_iter()
        .filter_map(|one| one.key)
        .find(|key| key.starts_with("snooze-amount"))
        .expect("an amount");
    let desk = to_desk(&runtime);
    runtime.update(|_, tx| tx.focus(field, false));
    settle(&mut runtime);
    runtime.key(rune::KeyEvent::from(rune::Key::End));
    runtime.key(rune::KeyEvent::from(rune::Key::Text("5".to_owned())));
    settle(&mut runtime);
    assert_ne!(tower(&mut runtime, rows), before);
    assert_eq!(to_desk(&runtime), desk);
}

/// The defaults on a project's own page are those of the project wherever it is.
#[test]
fn a_projects_own_page_changes_it_on_every_server() {
    let mut runtime = scene("settings-everywhere-threads");
    settle(&mut runtime);
    let project = main_of(&runtime).view.shell.projects[0].id.clone();
    change(&mut runtime, |main| {
        main.open_settings(Page::Projects);
        main.open_project_page(&project);
    });
    assert!(runtime.find("also-changed").is_some());
    change(&mut runtime, |main| {
        main.set_project(&project, "defaultRuntimeMode", Some(json!("auto")));
    });
    let entry =
        |id: String| json!({"projectSettingsOverrides": {id: {"defaultRuntimeMode": "auto"}}});
    assert_eq!(to_desk(&runtime), [entry(project.clone())]);
    assert_eq!(to_tower(&mut runtime), [entry(format!("tower-{project}"))]);
}

/// The second rule is made from the first where a server has a policy of its own, though that
/// server has not answered: else it would turn the first back on, and delete.
#[test]
fn a_second_rule_does_not_undo_the_first_on_another_server() {
    use talia_native_client::upkeep::Flag;
    let mut runtime = scene("settings-everywhere-worktrees");
    settle(&mut runtime);
    tower(&mut runtime, |main| {
        let mut config = main.server_config().value().clone();
        config["settings"]["worktreeCleanup"] = json!({"mode": "custom", "rules": {
            "worktreeKeepWhen": "uncommitted-changes", "worktreeAfterDays": null,
            "worktreeSettledAfterDays": null, "worktreeOnMerge": true,
            "worktreeOnDelete": false, "worktreeUnchanged": true,
        }});
        main.set_config(&config);
    });
    change(&mut runtime, |main| {
        main.set_cleanup_flag(Flag::Merged, false);
    });
    change(&mut runtime, |main| {
        main.set_cleanup_flag(Flag::Unchanged, false);
    });
    let sent = to_tower(&mut runtime);
    let rules = &sent.last().expect("a change")["worktreeCleanup"]["rules"];
    assert_eq!(rules["worktreeOnMerge"], false, "{sent:?}");
    assert_eq!(rules["worktreeUnchanged"], false, "{sent:?}");
}

/// Rules of its own start for a project as those that hold on each server: the shown server's
/// would delete worktrees on one that deletes nothing.
#[test]
fn a_projects_own_rules_start_as_those_of_each_server() {
    use talia_native_client::upkeep::Mode;
    let mut runtime = scene("settings-everywhere-worktrees");
    settle(&mut runtime);
    let project = main_of(&runtime).view.shell.projects[0].id.clone();
    let with = |main: &mut Main, merged: bool| {
        let mut config = main.server_config().value().clone();
        config["settings"]["storageCleanup"] = json!({
            "worktreeKeepWhen": "any-local-files", "worktreeAfterDays": null,
            "worktreeSettledAfterDays": null, "worktreeOnMerge": merged,
            "worktreeOnDelete": false, "worktreeUnchanged": false,
            "browserArtifactsAfterDays": null, "logsAfterDays": null,
        });
        config["settings"]["worktreeCleanup"] = Value::Null;
        main.set_config(&config);
    };
    change(&mut runtime, |main| with(main, true));
    tower(&mut runtime, |main| with(main, false));
    change(&mut runtime, |main| {
        main.set_settings_scope(Some(project.clone()))
    });
    change(&mut runtime, |main| main.set_cleanup_mode(Mode::Custom));
    let merged = |sent: &[Value], id: &str| {
        let own = &sent.last().expect("a change")["projectSettingsOverrides"][id];
        assert_eq!(own["worktreeCleanup"]["mode"], "custom");
        own["worktreeCleanup"]["rules"]["worktreeOnMerge"].clone()
    };
    assert_eq!(merged(&to_desk(&runtime), &project), true);
    let there = to_tower(&mut runtime);
    assert_eq!(merged(&there, &format!("tower-{project}")), false);
}

/// Pressed while a change is not answered, the button of the page before would copy a rule for all
/// projects that is not the one that is seen.
#[test]
fn what_differs_is_forgotten_when_the_page_is_about_another_project() {
    let mut runtime = scene("settings-everywhere-threads");
    settle(&mut runtime);
    let project = main_of(&runtime).view.shell.projects[0].id.clone();
    let shown = |runtime: &Runtime<App>| runtime.find("everywhere-defaultModelSelection").is_some();
    assert!(shown(&runtime));
    change(&mut runtime, |main| {
        main.change_scoped("defaultRuntimeMode", json!("auto"));
    });
    assert!(shown(&runtime));
    change(&mut runtime, |main| {
        main.set_settings_scope(Some(project.clone()))
    });
    assert!(!shown(&runtime));
}

/// The same by way of a page that is about all projects, which keeps the project for the way back.
#[test]
fn what_differs_for_all_projects_is_not_that_of_a_project_gone_back_to() {
    use talia_native_client::upkeep::Flag;
    let mut runtime = scene("settings-everywhere-worktrees");
    settle(&mut runtime);
    let project = main_of(&runtime).view.shell.projects[0].id.clone();
    let with = |main: &mut Main, id: &str, merged: bool| {
        let rules = |merged: bool| {
            json!({
                "worktreeKeepWhen": "any-local-files", "worktreeAfterDays": null,
                "worktreeSettledAfterDays": null, "worktreeOnMerge": merged,
                "worktreeOnDelete": false, "worktreeUnchanged": false,
            })
        };
        let mut config = main.server_config().value().clone();
        config["settings"]["storageCleanup"] = rules(merged);
        config["settings"]["worktreeCleanup"] = Value::Null;
        config["settings"]["projectSettingsOverrides"] =
            json!({id: {"worktreeCleanup": {"mode": "custom", "rules": rules(false)}}});
        main.set_config(&config);
    };
    tower(&mut runtime, |main| {
        with(main, &format!("tower-{project}"), false)
    });
    change(&mut runtime, |main| with(main, &project, true));
    let key = Flag::Merged.key();
    let button = format!("everywhere-{key}");
    assert!(runtime.find(button.as_str()).is_some());

    change(&mut runtime, |main| {
        main.set_settings_scope(Some(project.clone()))
    });
    assert!(runtime.find(button.as_str()).is_none());
    change(&mut runtime, |main| main.open_settings(Page::Providers));
    change(&mut runtime, |main| {
        main.change_scoped("autoUpdateProviders", json!(true));
        main.open_settings(Page::Worktrees);
    });
    assert_eq!(main_of(&runtime).settings_scope(), Some(project.as_str()));
    assert!(runtime.find(button.as_str()).is_none());
}

/// What a server was asked for with this method, each with its number.
fn asked(main: &Main, method: &str) -> Vec<(u64, Value)> {
    let Server::Scripted(actions) = &main.server else {
        panic!("a scene has no server");
    };
    let asked = actions.iter().filter_map(|action| match action {
        Action::Call { number, call } if call.method == method => {
            let Call { payload, .. } = call;
            Some((*number, payload.clone()))
        }
        _ => None,
    });
    asked.collect()
}

fn desk<T>(runtime: &mut Runtime<App>, act: impl FnOnce(&mut Main) -> T) -> T {
    act(runtime.state.main_mut().expect("the desk"))
}

/// Answers the last question with this method.
fn answer(main: &mut Main, method: &str, answer: Result<Value, Refusal>) {
    let number = asked(main, method).last().expect("a call").0;
    main.heard(Event::Answered { number, answer });
}

fn refusal(text: &str) -> Refusal {
    Refusal {
        tag: "EnvironmentAuthorizationError".to_owned(),
        text: text.to_owned(),
    }
}

fn words(runtime: &Runtime<App>) -> String {
    let texts = runtime.elements().into_iter().filter_map(|one| one.text);
    texts.collect::<Vec<_>>().join("\n")
}

fn set(main: &mut Main, key: &str, value: Value) {
    let mut config = main.server_config().value().clone();
    config["settings"][key] = value;
    main.set_config(&config);
}

fn again(runtime: &mut Runtime<App>) {
    runtime.update(|_, _| ());
    settle(runtime);
}

fn away(main: &mut Main) {
    main.view.connection = State::Waiting {
        failures: 1,
        reason: "The network is gone.".into(),
    };
}

/// One press on a switch that is on here and off there turned it off here, where it was on.
#[test]
fn the_first_press_on_a_mixed_switch_turns_it_on_everywhere() {
    let mut runtime = scene("settings-everywhere-threads");
    change(&mut runtime, |main| main.open_settings(Page::Browser));
    let key = "enableAgentBrowserAccess";
    desk(&mut runtime, |main| set(main, key, json!(true)));
    tower(&mut runtime, |main| set(main, key, json!(false)));
    again(&mut runtime);
    assert!(words(&runtime).contains("Different on Tower (Off)"));
    click(&mut runtime, "set-agent-browser-access");
    assert_eq!(to_desk(&runtime), [json!({key: true})]);
    assert_eq!(to_tower(&mut runtime), [json!({key: true})]);
}

/// Only Return saved a text on the page of a picked server, though it went on showing.
#[test]
fn a_text_for_a_picked_server_is_saved_when_its_field_is_left() {
    let mut runtime = scene("settings-everywhere-worktrees");
    settle(&mut runtime);
    pick(&mut runtime, TOWER);
    runtime.update(|_, tx| tx.scroll_into_view("worktree-location"));
    settle(&mut runtime);
    click(&mut runtime, "worktree-location");
    for letter in ["/", "w"] {
        runtime.key(rune::KeyEvent::from(rune::Key::Text(letter.to_owned())));
    }
    settle(&mut runtime);
    assert!(to_tower(&mut runtime).is_empty());
    runtime.key(rune::KeyEvent::from(rune::Key::Tab));
    settle(&mut runtime);
    assert_eq!(
        to_tower(&mut runtime),
        [json!({"worktreesDirectory": "/w"})]
    );
    assert!(to_desk(&runtime).is_empty());
}

#[test]
fn a_binding_is_changed_on_every_server_and_the_one_that_refuses_is_named() {
    let mut runtime = scene("settings-everywhere-threads");
    let rules = json!([{"command": "thread.new", "shortcut": {"key": "9", "metaKey": false,
        "ctrlKey": false, "shiftKey": true, "altKey": false, "modKey": true}}]);
    let give = |main: &mut Main| {
        let mut config = main.server_config().value().clone();
        config["keybindings"] = rules.clone();
        main.set_config(&config);
    };
    desk(&mut runtime, give);
    tower(&mut runtime, give);
    change(&mut runtime, |main| main.open_settings(Page::Keybindings));
    let id = main_of(&runtime).binding_rows()[0].id().clone();
    change(&mut runtime, |main| main.remove_binding(&id));
    let method = "server.removeKeybinding";
    let here = desk(&mut runtime, |main| asked(main, method));
    let there = tower(&mut runtime, |main| asked(main, method));
    assert_eq!((here.len(), there.len()), (1, 1));
    assert_eq!(here[0].1, there[0].1);
    desk(&mut runtime, |main| {
        answer(main, method, Ok(json!({"keybindings": []})));
    });
    tower(&mut runtime, |main| {
        answer(main, method, Err(refusal("Not allowed here.")));
    });
    settle(&mut runtime);
    let said = notices(&runtime);
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].0.ends_with("on Tower"), "{said:?}");
    assert_eq!(said[0].1.as_deref(), Some("Not allowed here."));
}

/// It could be turned on for the others while the shown server was away, and never off again.
#[test]
fn while_the_shown_server_is_away_the_page_is_that_of_one_that_is_there() {
    let mut runtime = scene("settings-everywhere-threads");
    change(&mut runtime, |main| main.open_settings(Page::Browser));
    let key = "enableAgentBrowserAccess";
    desk(&mut runtime, |main| {
        set(main, key, json!(false));
        away(main);
    });
    tower(&mut runtime, |main| set(main, key, json!(true)));
    again(&mut runtime);
    assert_eq!(main_of(&runtime).settings_about(), Some(TOWER));
    click(&mut runtime, "set-agent-browser-access");
    assert_eq!(to_tower(&mut runtime), [json!({key: false})]);
    assert!(to_desk(&runtime).is_empty());
    assert!(!words(&runtime).contains("Not connected"));
    // It is about all of them still, and again that of the shown one once that is back.
    desk(&mut runtime, |main| {
        main.view.connection = State::Connected { failures: 0 };
    });
    again(&mut runtime);
    assert_eq!(main_of(&runtime).settings_about(), None);
    click(&mut runtime, "set-agent-browser-access");
    assert_eq!(to_desk(&runtime).len(), 1);
    assert_eq!(to_tower(&mut runtime).len(), 2);
}

#[test]
fn a_picked_server_stays_picked_past_the_pages_of_one_server() {
    let mut runtime = scene("settings-everywhere-threads");
    settle(&mut runtime);
    pick(&mut runtime, TOWER);
    for page in [Page::Providers, Page::Tools, Page::General, Page::Browser] {
        change(&mut runtime, |main| main.open_settings(page));
    }
    assert_eq!(main_of(&runtime).settings_about(), Some(TOWER));
    click(&mut runtime, "set-agent-browser-access");
    assert_eq!(to_tower(&mut runtime).len(), 1);
    assert!(to_desk(&runtime).is_empty());
    // A new visit is about all.
    change(&mut runtime, |main| {
        main.close_settings();
        main.open_settings(Page::Browser);
    });
    assert_eq!(main_of(&runtime).settings_about(), None);
}

#[test]
fn a_project_that_only_another_server_has_can_be_chosen() {
    let mut runtime = scene("settings-everywhere-threads");
    settle(&mut runtime);
    let id = tower(&mut runtime, |main| {
        let shell = Arc::make_mut(&mut main.view.shell);
        let mut only = (*shell.projects[0]).clone();
        only.id = "tower-only".to_owned();
        only.title = "Beacon".to_owned();
        only.workspace_root = "/work/beacon".to_owned();
        only.repository_identity = None;
        shell.projects.push(Arc::new(only));
        "tower-only"
    });
    again(&mut runtime);
    click(&mut runtime, "settings-scope-trigger");
    click(&mut runtime, &format!("settings-scope-option-{id}"));
    assert_eq!(main_of(&runtime).settings_about(), Some(TOWER));
    tower(&mut runtime, |main| {
        assert_eq!(main.settings_scope(), Some(id));
        main.change_scoped("defaultRuntimeMode", json!("auto"));
    });
    settle(&mut runtime);
    assert_eq!(
        to_tower(&mut runtime),
        [json!({"projectSettingsOverrides": {id: {"defaultRuntimeMode": "auto"}}})]
    );
    assert!(to_desk(&runtime).is_empty());
}

#[test]
fn the_defaults_are_restored_on_the_servers_the_settings_are_about() {
    let mut runtime = scene("settings-everywhere-threads");
    let key = "enableProviderUpdateChecks";
    tower(&mut runtime, |main| set(main, key, json!(false)));
    let restore = |runtime: &mut Runtime<App>| {
        change(runtime, |main| main.open_settings(Page::General));
        click(runtime, "restore-defaults");
        let said = words(runtime);
        crate::double_press::wait(runtime, 1.0);
        runtime.click("restore-confirm");
        settle(runtime);
        said
    };
    let said = restore(&mut runtime);
    assert!(said.contains("Provider update checks"), "{said}");
    assert!(said.contains("reset on Desk and Tower."), "{said}");
    assert!(to_tower(&mut runtime).contains(&json!({key: true})));
    // This one had it as it starts.
    assert!(!to_desk(&runtime).contains(&json!({key: true})));

    // Picked, only that one.
    let desk = to_desk(&runtime).len();
    tower(&mut runtime, |main| set(main, key, json!(false)));
    change(&mut runtime, |main| main.open_settings(Page::Browser));
    pick(&mut runtime, TOWER);
    let said = restore(&mut runtime);
    assert!(said.contains("reset on Tower."), "{said}");
    assert_eq!(to_desk(&runtime).len(), desk);
}

#[test]
fn a_device_host_is_tried_from_every_server_and_saved_on_each() {
    const TEST: &str = "device.testHost";
    const SAVE: &str = "server.updateSettings";
    let mut runtime = scene("settings-everywhere-devices");
    settle(&mut runtime);
    // One row for the host that both have, and one for that of the tower.
    let said = words(&runtime);
    assert_eq!(said.matches("builder@attic.test").count(), 1, "{said}");
    assert!(said.contains("shed.test · only on Tower"), "{said}");

    click(&mut runtime, "device-edit-attic");
    assert!(words(&runtime).contains("Connect from 2 selected environments."));
    click(&mut runtime, "device-check");
    let connected = json!({"kind": "ssh", "platforms": [{"platform": "ios", "available": true}]});
    desk(&mut runtime, |main| answer(main, TEST, Ok(connected)));
    settle(&mut runtime);
    // Not while one of them has not said.
    click(&mut runtime, "device-save");
    assert!(to_desk(&runtime).is_empty());
    tower(&mut runtime, |main| {
        answer(main, TEST, Err(refusal("No route to host.")));
    });
    settle(&mut runtime);
    let said = words(&runtime);
    for one in ["1 of 2 failed", "Connected", "Failed", "No route to host."] {
        assert!(said.contains(one), "{one} in {said}");
    }

    click(&mut runtime, "device-name");
    runtime.key(rune::KeyEvent::from(rune::Key::End));
    runtime.key(rune::KeyEvent::from(rune::Key::Text("2".to_owned())));
    settle(&mut runtime);
    click(&mut runtime, "device-save");
    let here = to_desk(&runtime).pop().expect("saved here")["deviceHosts"].clone();
    let there = to_tower(&mut runtime).pop().expect("saved there")["deviceHosts"].clone();
    let host = |id: &str| json!({"kind": "ssh", "id": id, "label": "Attic Mac2", "target": "builder@attic.test"});
    assert_eq!(here, json!([host("attic")]));
    // It keeps its own id and what else it has.
    assert_eq!(there[0], host("loft"));
    assert_eq!(there[1]["id"], "shed");

    let saved = |main: &mut Main, hosts: Value| {
        let mut settings = main.server_config().settings().clone();
        settings["deviceHosts"] = hosts;
        answer(main, SAVE, Ok(settings));
    };
    desk(&mut runtime, |main| saved(main, here));
    tower(&mut runtime, |main| {
        answer(main, SAVE, Err(refusal("Read only.")));
    });
    settle(&mut runtime);
    // The dialog stays until all have it, and what failed is named.
    let failed = (
        "Device host not saved everywhere".to_owned(),
        Some("Tower: Read only.".to_owned()),
    );
    assert_eq!(notices(&runtime), [failed]);
    click(&mut runtime, "device-save");
    let there = to_tower(&mut runtime).pop().expect("saved there")["deviceHosts"].clone();
    let here = to_desk(&runtime).pop().expect("saved here")["deviceHosts"].clone();
    desk(&mut runtime, |main| saved(main, here));
    tower(&mut runtime, |main| saved(main, there));
    settle(&mut runtime);
    assert!(runtime.find("device-save").is_none());

    // Removed where it is, and nowhere else.
    let writes = to_desk(&runtime).len();
    click(&mut runtime, "device-remove-shed");
    crate::threads::wait_out_a_double_click(&mut runtime);
    click(&mut runtime, "device-remove-yes");
    assert_eq!(to_desk(&runtime).len(), writes);
    let there = to_tower(&mut runtime).pop().expect("removed there");
    assert_eq!(there["deviceHosts"], json!([host("loft")]));
}

#[test]
fn a_saved_device_host_is_tested_from_every_server() {
    const TEST: &str = "device.testHost";
    let mut runtime = scene("settings-everywhere-devices");
    settle(&mut runtime);
    let local = || Ok(json!({"kind": "local"}));
    click(&mut runtime, "device-test-attic");
    desk(&mut runtime, |main| answer(main, TEST, local()));
    settle(&mut runtime);
    assert!(notices(&runtime).is_empty());
    tower(&mut runtime, |main| {
        answer(main, TEST, Err(refusal("Permission denied.")));
    });
    settle(&mut runtime);
    let said = notices(&runtime);
    assert_eq!(said[0].0, "Attic Mac: 1 of 2 environments failed");
    assert_eq!(said[0].1.as_deref(), Some("Tower: Permission denied."));

    // One that is away counts as failed; picked alone, only that one tries.
    tower(&mut runtime, away);
    again(&mut runtime);
    click(&mut runtime, "device-test-attic");
    desk(&mut runtime, |main| answer(main, TEST, local()));
    settle(&mut runtime);
    let said = notices(&runtime);
    assert_eq!(
        said[0].1.as_deref(),
        Some("Tower: Environment disconnected")
    );
    runtime.update(|app, _| app.open_settings_of(DESK, Page::Devices));
    settle(&mut runtime);
    click(&mut runtime, "device-test-attic");
    desk(&mut runtime, |main| answer(main, TEST, local()));
    settle(&mut runtime);
    let said = notices(&runtime);
    assert_eq!(said[0].0, "Attic Mac: connection checks passed");
}

#[test]
fn the_switch_of_the_devices_is_that_of_every_server() {
    const CONFIGURE: &str = "device.configure";
    let mut runtime = scene("settings-everywhere-devices");
    tower(&mut runtime, |main| {
        set(main, "enableDeviceSupport", json!(false))
    });
    again(&mut runtime);
    assert!(words(&runtime).contains("Different on Tower (Off)"));
    click(&mut runtime, "device-hub-switch");
    let wanted = json!({"enabled": true, "onboardingCompleted": true});
    let here = desk(&mut runtime, |main| asked(main, CONFIGURE));
    let there = tower(&mut runtime, |main| asked(main, CONFIGURE));
    assert_eq!((here.len(), there.len()), (1, 1));
    assert_eq!(here[0].1, wanted);
    assert_eq!(there[0].1, wanted);
    tower(&mut runtime, |main| {
        answer(main, CONFIGURE, Err(refusal("Not allowed here.")));
    });
    settle(&mut runtime);
    let said = notices(&runtime);
    assert_eq!(said[0].0, "Device hub not changed on Tower");
}

/// Both have a host "Attic Mac" under the same id, each another machine: saved on both, the edit of
/// one took the place of the other.
#[test]
fn hosts_that_cannot_be_told_apart_are_changed_where_they_are() {
    let mut runtime = scene("settings-everywhere-devices");
    let host = |id: &str, label: &str, target: &str| json!({"kind": "ssh", "id": id, "label": label, "target": target});
    let other = host("attic", "Attic Mac", "root@cellar.test");
    let same = host("loft", "Attic Mac", "builder@attic.test");
    let there = json!([other, same]);
    tower(&mut runtime, |main| set(main, "deviceHosts", there));
    again(&mut runtime);
    let said = words(&runtime);
    for one in [
        "builder@attic.test · only on Desk",
        "root@cellar.test · only on Tower",
        "builder@attic.test · only on Tower",
    ] {
        assert!(said.contains(one), "{one} in {said}");
    }
    click(&mut runtime, "device-edit-attic@here");
    click(&mut runtime, "device-name");
    runtime.key(rune::KeyEvent::from(rune::Key::End));
    runtime.key(rune::KeyEvent::from(rune::Key::Text("2".to_owned())));
    settle(&mut runtime);
    click(&mut runtime, "device-save");
    let here = to_desk(&runtime).pop().expect("saved here");
    assert_eq!(here["deviceHosts"][0]["label"], "Attic Mac2");
    assert!(to_tower(&mut runtime).is_empty());

    desk(&mut runtime, |main| {
        let mut settings = main.server_config().settings().clone();
        settings["deviceHosts"] = here["deviceHosts"].clone();
        answer(main, "server.updateSettings", Ok(settings));
    });
    settle(&mut runtime);
    click(&mut runtime, "device-remove-attic@env-tower");
    crate::threads::wait_out_a_double_click(&mut runtime);
    click(&mut runtime, "device-remove-yes");
    assert_eq!(to_desk(&runtime).len(), 1);
    assert_eq!(
        to_tower(&mut runtime),
        [json!({"deviceHosts": [host("loft", "Attic Mac", "builder@attic.test")]})]
    );
}

/// Turned on by a press on a switch in the middle, it would delete at once.
#[test]
fn a_press_on_a_rule_that_is_on_here_alone_turns_it_off() {
    use talia_native_client::upkeep::Flag;
    let mut runtime = scene("settings-everywhere-worktrees");
    settle(&mut runtime);
    let key = Flag::Unchanged.key();
    let with = |on: bool| {
        move |main: &mut Main| {
            let mut config = main.server_config().value().clone();
            config["settings"]["storageCleanup"][key] = json!(on);
            main.set_config(&config);
        }
    };
    desk(&mut runtime, with(true));
    tower(&mut runtime, with(false));
    again(&mut runtime);
    assert!(words(&runtime).contains("Different on Tower (Off)"));
    let row = format!("upkeep-{key}");
    runtime.update(|_, tx| tx.scroll_into_view(row.as_str()));
    settle(&mut runtime);
    click(&mut runtime, &row);
    let wanted = [json!({"storageCleanup": {key: false}})];
    assert_eq!(to_desk(&runtime), wanted);
    assert_eq!(to_tower(&mut runtime), wanted);
}

/// The page of a project that has rules of its own here, which delete nothing or what was merged,
/// and whose cleanup is off on the tower. Its id there.
fn off_on_the_tower(runtime: &mut Runtime<App>, merged: bool) -> String {
    settle(runtime);
    let project = main_of(runtime).view.shell.projects[0].id.clone();
    let there = format!("tower-{project}");
    let rules = |merged: bool| {
        json!({
            "worktreeKeepWhen": "any-local-files", "worktreeAfterDays": null,
            "worktreeSettledAfterDays": null, "worktreeOnMerge": merged,
            "worktreeOnDelete": false, "worktreeUnchanged": false,
        })
    };
    let can = |main: &mut Main| {
        let mut config = main.server_config().value().clone();
        config["environment"]["capabilities"]["projectWorktreeCleanup"] = json!(true);
        main.set_config(&config);
    };
    tower(runtime, can);
    desk(runtime, can);
    tower(runtime, |main| {
        let off = json!({there.as_str(): {"worktreeCleanup": {"mode": "off"}}});
        set(main, "storageCleanup", rules(false));
        set(main, "projectSettingsOverrides", off);
    });
    desk(runtime, |main| {
        let rules = rules(merged);
        let custom =
            json!({project.as_str(): {"worktreeCleanup": {"mode": "custom", "rules": rules}}});
        set(main, "projectSettingsOverrides", custom);
        main.set_settings_scope(Some(project.clone()));
    });
    again(runtime);
    there
}

/// The rules that delete here are not on the page then, so they are not given along.
#[test]
fn custom_used_everywhere_starts_from_the_rules_of_each_server() {
    let mut runtime = scene("settings-everywhere-worktrees");
    let there = off_on_the_tower(&mut runtime, true);
    runtime.update(|_, tx| tx.scroll_into_view("everywhere-worktreeCleanup"));
    settle(&mut runtime);
    click(&mut runtime, "everywhere-worktreeCleanup");
    let sent = to_tower(&mut runtime);
    let own = &sent[0]["projectSettingsOverrides"][there.as_str()]["worktreeCleanup"];
    assert_eq!(own["mode"], "custom", "{sent:?}");
    assert_eq!(own["rules"]["worktreeOnMerge"], false, "{sent:?}");
}

/// A rule sent to a project whose cleanup is off there would turn it on.
#[test]
fn a_projects_rules_are_not_given_to_one_that_has_none() {
    use talia_native_client::upkeep::{Flag, Mode};
    let mut runtime = scene("settings-everywhere-worktrees");
    let there = off_on_the_tower(&mut runtime, false);
    let row = format!("upkeep-{}", Flag::Merged.key());
    assert!(runtime.find("worktree-cleanup-mode-trigger").is_some());
    assert!(runtime.find(row.as_str()).is_none());
    change(&mut runtime, |main| {
        main.set_cleanup_flag(Flag::Merged, true);
    });
    assert_eq!(to_desk(&runtime).len(), 1);
    assert!(to_tower(&mut runtime).is_empty());
    let said = notices(&runtime);
    assert_eq!(said[0].0, "Setting not saved on Tower", "{said:?}");

    // Custom on both, they are changed on both.
    change(&mut runtime, |main| main.set_cleanup_mode(Mode::Custom));
    change(&mut runtime, |main| {
        main.set_cleanup_flag(Flag::Merged, false);
    });
    let sent = to_tower(&mut runtime);
    let own = &sent.last().expect("a change")["projectSettingsOverrides"][there.as_str()];
    assert_eq!(own["worktreeCleanup"]["mode"], "custom", "{sent:?}");
    assert_eq!(own["worktreeCleanup"]["rules"]["worktreeOnMerge"], false);
}

/// A folder of threads without a project is one server's: while that is away the page is not about
/// all projects.
#[test]
fn a_project_that_is_not_there_does_not_become_all_projects() {
    let mut runtime = scene("settings-everywhere-threads");
    settle(&mut runtime);
    let id = tower(&mut runtime, |main| {
        let shell = Arc::make_mut(&mut main.view.shell);
        let mut only = (*shell.projects[0]).clone();
        only.id = "tower-only".to_owned();
        only.workspace_root = "/work/beacon".to_owned();
        only.repository_identity = None;
        shell.projects.push(Arc::new(only));
        "tower-only"
    });
    again(&mut runtime);
    click(&mut runtime, "settings-scope-trigger");
    click(&mut runtime, &format!("settings-scope-option-{id}"));
    assert_eq!(main_of(&runtime).settings_about(), Some(TOWER));
    tower(&mut runtime, |main| {
        let shell = Arc::make_mut(&mut main.view.shell);
        shell.projects.retain(|one| one.id != id);
    });
    tower(&mut runtime, away);
    again(&mut runtime);
    let about = main_of(&runtime).settings_about().map(str::to_owned);
    let shown = match about {
        Some(_) => tower(&mut runtime, |main| {
            main.settings_scope().map(str::to_owned)
        }),
        None => main_of(&runtime).settings_scope().map(str::to_owned),
    };
    assert_eq!(shown.as_deref(), Some(id));
}

const RUN: &str = "server.runStorageCleanup";

fn runs(runtime: &mut Runtime<App>) -> (usize, usize) {
    let here = desk(runtime, |main| asked(main, RUN).len());
    (here, tower(runtime, |main| asked(main, RUN).len()))
}

fn ran(removed: u64, failed: Option<&str>) -> Value {
    let entries: Vec<Value> = { failed.into_iter() }
        .map(|why| json!({"kind": "logs", "outcome": "failed", "reason": why}))
        .collect();
    json!({
        "finishedAt": "2026-07-08T11:56:30.000Z", "bytesFreed": 0, "omittedCount": 0,
        "counts": {"removed": removed, "kept": 0, "failed": entries.len()}, "entries": entries,
    })
}

/// About all servers it cleaned the shown one alone.
#[test]
fn delete_now_asks_for_every_server_and_says_what_came_of_each() {
    let mut runtime = scene("settings-everywhere-maintenance");
    settle(&mut runtime);
    let said = words(&runtime);
    assert!(said.contains("Desk: Last run"), "{said}");
    assert!(said.contains("Tower: Last run"), "{said}");
    assert!(said.contains("Desk: 1 removed, 0 kept · Tower: 2 removed, 0 kept"));
    click(&mut runtime, "delete-now");
    let said = words(&runtime);
    assert!(said.contains("Delete now on Desk and Tower?"), "{said}");
    // By the rule of the tower alone.
    let merged = "Worktrees whose pull request is merged";
    assert_eq!(said.matches(merged).count(), 1, "{said}");
    crate::double_press::wait(&mut runtime, 1.0);
    click(&mut runtime, "delete-now-confirm");
    assert_eq!(runs(&mut runtime), (1, 1));
    assert!(words(&runtime).contains("Deleting…"));
    desk(&mut runtime, |main| answer(main, RUN, Ok(ran(3, None))));
    settle(&mut runtime);
    // Not again while one is at it.
    click(&mut runtime, "delete-now");
    assert!(runtime.find("delete-now-question").is_none());
    tower(&mut runtime, |main| {
        answer(main, RUN, Ok(ran(0, Some("The disk is read only."))));
    });
    settle(&mut runtime);
    let said = notices(&runtime);
    let one = |title: &str, text: &str| (title.to_owned(), Some(text.to_owned()));
    assert!(
        said.contains(&one("Cleanup finished on Desk", "3 removed, 0 kept")),
        "{said:?}"
    );
    assert!(
        said.contains(&one("Cleanup failed on Tower", "The disk is read only.")),
        "{said:?}"
    );
}

/// What was not said in the question is not deleted, on any of them.
#[test]
fn delete_now_asks_again_when_the_rules_of_another_server_change() {
    let mut runtime = scene("settings-everywhere-maintenance");
    settle(&mut runtime);
    let logs = |days: u64| {
        move |main: &mut Main| {
            let mut config = main.server_config().value().clone();
            config["settings"]["storageCleanup"]["logsAfterDays"] = json!(days);
            main.set_config(&config);
        }
    };
    click(&mut runtime, "delete-now");
    crate::double_press::wait(&mut runtime, 1.0);
    tower(&mut runtime, logs(7));
    again(&mut runtime);
    // One more line moves the button, and it takes no press that was on its way to it.
    crate::double_press::wait(&mut runtime, 1.0);
    click(&mut runtime, "delete-now-confirm");
    assert_eq!(runs(&mut runtime), (0, 0));
    assert!(words(&runtime).contains("The rules changed while you were asked."));

    // Changed after the word was given and before it was sent there.
    crate::double_press::wait(&mut runtime, 1.0);
    runtime.update(|app, _| {
        app.main_mut()
            .expect("the desk")
            .confirm_delete_now(1e9, 0.5);
        logs(1)(app.scripted_aside(TOWER).expect("the tower"));
    });
    settle(&mut runtime);
    assert_eq!(runs(&mut runtime), (1, 0));
    let said = notices(&runtime);
    assert_eq!(said[0].0, "Could not run cleanup on Tower", "{said:?}");
}

#[test]
fn delete_now_for_a_picked_server_cleans_that_one() {
    let mut runtime = scene("settings-everywhere-maintenance");
    settle(&mut runtime);
    pick(&mut runtime, TOWER);
    click(&mut runtime, "delete-now");
    assert!(words(&runtime).contains("Delete now on Tower?"));
    crate::double_press::wait(&mut runtime, 1.0);
    click(&mut runtime, "delete-now-confirm");
    assert_eq!(runs(&mut runtime), (0, 1));
}

/// The ages of the artifacts and logs are settings too: sent there and not answered, the server
/// could go by them already, though the question does not name them.
#[test]
fn delete_now_waits_for_a_rule_used_everywhere() {
    let mut runtime = scene("settings-everywhere-maintenance");
    settle(&mut runtime);
    desk(&mut runtime, |main| {
        let mut config = main.server_config().value().clone();
        config["settings"]["storageCleanup"]["logsAfterDays"] = json!(7);
        main.set_config(&config);
    });
    again(&mut runtime);
    let key = "everywhere-storageCleanup.logsAfterDays";
    runtime.update(|_, tx| tx.scroll_into_view(key));
    settle(&mut runtime);
    click(&mut runtime, key);
    assert_eq!(
        to_tower(&mut runtime),
        [json!({"storageCleanup": {"logsAfterDays": 7}})]
    );
    assert!(!main_of(&runtime).may_delete_now());
    assert!(words(&runtime).contains("Tower: Saving the rules…"));
}

/// Its right to clean is asked for again when it is there again.
#[test]
fn delete_now_leaves_out_a_server_that_is_away_and_takes_it_back() {
    let mut runtime = scene("settings-everywhere-maintenance");
    settle(&mut runtime);
    let follows = |runtime: &mut Runtime<App>| {
        tower(runtime, |main| {
            let Server::Scripted(actions) = &main.server else {
                panic!("a scene has no server");
            };
            let report = "server.getStorageCleanupReport";
            let followed = |one: &&Action| matches!(one, Action::Follow { follow, .. } if follow.method == report);
            actions.iter().filter(followed).count()
        })
    };
    let before = follows(&mut runtime);
    tower(&mut runtime, away);
    again(&mut runtime);
    click(&mut runtime, "delete-now");
    // The rule was the tower's.
    assert!(runtime.find("delete-now-question").is_none());
    assert!(!words(&runtime).contains("Tower: Last run"));
    tower(&mut runtime, |main| {
        main.view.connection = State::Connected { failures: 0 };
    });
    again(&mut runtime);
    assert!(words(&runtime).contains("Tower: Last run"));
    assert!(follows(&mut runtime) > before);
}

/// The words of the search are typed on this server's screen, and what they find is the picked one's.
#[test]
fn what_a_search_found_is_changed_on_the_picked_server() {
    let mut runtime = scene("settings-everywhere-threads");
    settle(&mut runtime);
    change(&mut runtime, |main| {
        main.open_settings(Page::Home);
        main.preferences.search.replace_text("agent browser access");
    });
    pick(&mut runtime, TOWER);
    click(&mut runtime, "set-agent-browser-access");
    assert!(to_desk(&runtime).is_empty());
    assert_eq!(to_tower(&mut runtime).len(), 1);
}

/// A machine that is away is told from the others, and picked alone its switches are not there to be
/// pressed.
#[test]
fn a_machine_that_is_away_says_so_and_offers_nothing() {
    let mut runtime = scene("settings-everywhere-threads");
    settle(&mut runtime);
    tower(&mut runtime, away);
    again(&mut runtime);
    click(&mut runtime, "settings-machine-trigger");
    let label = |runtime: &Runtime<App>, id: &str| {
        let key = format!("settings-machine-option-{id}");
        let found =
            { runtime.elements().into_iter() }.find(|one| one.key.as_deref() == Some(&*key));
        found.and_then(|one| one.accessible_name).expect("its name")
    };
    assert!(label(&runtime, TOWER).ends_with("Offline"));
    assert!(!label(&runtime, DESK).ends_with("Offline"));
    assert!(label(&runtime, "all").contains("Without Tower"));
    click(&mut runtime, &format!("settings-machine-option-{TOWER}"));
    assert!(runtime.find("settings-machine-away").is_some());
    assert!(runtime.find("set-response-streaming-trigger").is_none());
}

/// The menu is used with the keyboard too, and gives it back. Measured on the web app's `Menu`: one
/// that the keys open has its mark at the first row at once, and one that the pointer opens has none
/// until the first arrow.
#[test]
fn the_arrows_pick_a_machine() {
    const BUTTON: &str = "settings-machine-trigger";
    for by_keys in [true, false] {
        let mut runtime = scene("settings-everywhere-threads");
        settle(&mut runtime);
        let first = if by_keys {
            runtime.update(|_, tx| tx.focus(BUTTON.to_owned(), true));
            settle(&mut runtime);
            Key::Enter
        } else {
            click(&mut runtime, BUTTON);
            Key::Down
        };
        for key in [first, Key::Down, Key::Down, Key::Enter] {
            runtime.key(KeyEvent::from(key));
            settle(&mut runtime);
        }
        let main = main_of(&runtime);
        assert_eq!(main.settings_about(), Some(TOWER), "by keys: {by_keys}");
        assert!(runtime.find("settings-machine-option-all").is_none());
        let button =
            { runtime.elements().into_iter() }.find(|one| one.key.as_deref() == Some(BUTTON));
        assert!(button.expect("the button").focused, "by keys: {by_keys}");
    }
}

/// Where a later one is chosen the arrows begin there. In the web app they begin at the first.
#[test]
fn the_arrows_begin_at_the_machine_that_is_chosen() {
    for (keys, to) in [
        (vec![Key::Down, Key::Enter], "Tower"),
        (vec![Key::Down, Key::Up, Key::Enter], "Desk"),
    ] {
        let mut runtime = scene("settings-everywhere-threads");
        settle(&mut runtime);
        pick(&mut runtime, TOWER);
        click(&mut runtime, "settings-machine-trigger");
        for key in keys {
            runtime.key(KeyEvent::from(key));
            settle(&mut runtime);
        }
        assert!(runtime.find("settings-machine-option-all").is_none());
        let button = { runtime.elements().into_iter() }
            .find(|one| one.key.as_deref() == Some("settings-machine-trigger"));
        let name = button.and_then(|one| one.accessible_name);
        assert_eq!(name, Some(format!("Environment scope: {to}")));
    }
}

/// The list under a row is of the picked machine: a project in it opens there, and a reset changes
/// nothing on another one.
#[test]
fn who_overrides_a_setting_is_shown_and_reset_on_the_picked_machine_alone() {
    let mut runtime = scene("settings-everywhere-threads");
    settle(&mut runtime);
    let project = main_of(&runtime).view.shell.projects[0].id.clone();
    let there = format!("tower-{project}");
    let own = |id: &str| json!({id: {"defaultRuntimeMode": "auto"}});
    let (here, tower_s) = (own(&project), own(&there));
    change(&mut runtime, |main| {
        set(main, "projectSettingsOverrides", here);
    });
    tower(&mut runtime, |main| {
        set(main, "projectSettingsOverrides", tower_s);
    });
    // Of all machines the list is that of the shown one, and so is its reset.
    click(&mut runtime, "overriders-defaultRuntimeMode");
    click(&mut runtime, "reset-overriders-defaultRuntimeMode");
    assert_eq!(
        to_desk(&runtime),
        [json!({"projectSettingsOverrides": {project.as_str(): null}})]
    );
    assert!(to_tower(&mut runtime).is_empty());

    pick(&mut runtime, TOWER);
    click(&mut runtime, "overriders-defaultRuntimeMode");
    click(&mut runtime, &format!("overrider-{there}/open"));
    let main = main_of(&runtime);
    assert_eq!(main.settings_page(), Some(Page::Threads));
    assert_eq!(main.settings_about(), Some(TOWER));
    let scope = tower(&mut runtime, |main| {
        main.settings_scope().map(str::to_owned)
    });
    assert_eq!(scope, Some(there));
}

/// "Fast worktree checkout" would be set on every server: one that cannot clone takes it away.
#[test]
fn fast_worktree_checkout_is_not_offered_where_a_server_cannot_clone() {
    let mut runtime = scene("settings-everywhere-threads");
    settle(&mut runtime);
    let clones = |main: &mut Main, can: bool| {
        let mut config = main.server_config().value().clone();
        config["environment"]["capabilities"]["fastWorktreeCheckout"] = json!(can);
        main.set_config(&config);
    };
    change(&mut runtime, |main| {
        clones(main, true);
        main.open_settings(Page::Labs);
    });
    tower(&mut runtime, |main| clones(main, true));
    settle(&mut runtime);
    click(&mut runtime, "labs-accept");
    assert!(runtime.find("set-worktree-fast-checkout").is_some());

    tower(&mut runtime, |main| clones(main, false));
    settle(&mut runtime);
    assert!(runtime.find("set-worktree-fast-checkout").is_none());

    // The desk alone is a Mac.
    pick(&mut runtime, DESK);
    assert!(runtime.find("set-worktree-fast-checkout").is_some());
}

/// The search does not find the switch for a picked server that cannot clone, by the shown one's
/// word.
#[test]
fn the_search_does_not_find_fast_worktree_checkout_for_a_server_that_cannot_clone() {
    let mut runtime = scene("settings-everywhere-threads");
    settle(&mut runtime);
    let clones = |main: &mut Main, can: bool| {
        let mut config = main.server_config().value().clone();
        config["environment"]["capabilities"]["fastWorktreeCheckout"] = json!(can);
        main.set_config(&config);
    };
    change(&mut runtime, |main| clones(main, true));
    tower(&mut runtime, |main| clones(main, false));
    let found = |runtime: &mut Runtime<App>, machine: &str| {
        change(runtime, |main| main.open_settings(Page::Labs));
        pick(runtime, machine);
        change(runtime, |main| main.open_settings(Page::Home));
        click(runtime, "settings-search");
        for letter in "Fast worktree".chars() {
            runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
        }
        settle(runtime);
        let found = runtime.find("found-worktree-fast-checkout").is_some();
        change(runtime, Main::leave_search);
        found
    };
    assert!(found(&mut runtime, DESK), "the desk can");
    assert!(!found(&mut runtime, TOWER));
}

//! The settings of every connected server at once, on two of them: "Desk" is shown.

use rune::Runtime;
use serde_json::{Value, json};
use talia_native::app::settings::Page;
use talia_native::app::{App, Main, Server};
use talia_native_client::{Action, Event, Refusal};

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

#[test]
fn a_projects_setting_goes_to_that_project_of_every_server() {
    let mut runtime = scene("settings-everywhere-threads");
    settle(&mut runtime);
    let project = main_of(&runtime).view.shell.projects[0].id.clone();
    change(&mut runtime, |main| {
        main.set_settings_scope(Some(project.clone()));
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

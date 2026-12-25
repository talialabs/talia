//! What agents may do without asking, picked on a page about two machines: "Desk" is shown.

use rune::Runtime;
use serde_json::{Value, json};
use talia_native::app::settings::Page;
use talia_native::app::{App, Main, Server};
use talia_native_client::Action;
use talia_native_client::connection::State as Connection;

use crate::window::main_of;
use crate::{scene, settle};

const KEY: &str = "defaultRuntimeMode";

fn tower<T>(runtime: &mut Runtime<App>, act: impl FnOnce(&mut Main) -> T) -> T {
    act(runtime
        .state
        .scripted_aside("env-tower")
        .expect("the tower"))
}

fn desk(runtime: &mut Runtime<App>, act: impl FnOnce(&mut Main)) {
    act(runtime.state.main_mut().expect("the main screen"));
    settle(runtime);
}

/// The changes of the settings sent to a server.
fn sent(main: &mut Main) -> Vec<Value> {
    let Server::Scripted(actions) = &main.server else {
        panic!("a scene has no server");
    };
    let sent = actions.iter().filter_map(|action| match action {
        Action::Call { call, .. } if call.method == "server.updateSettings" => {
            Some(call.payload["patch"].clone())
        }
        _ => None,
    });
    sent.collect()
}

fn shows(runtime: &Runtime<App>, words: &str) -> bool {
    let mut all = runtime.elements().into_iter().filter_map(|one| one.text);
    all.any(|text| text == words)
}

fn titles(runtime: &Runtime<App>) -> Vec<String> {
    let said = main_of(runtime).notices_said().into_iter();
    said.map(|(_, title, _)| title).collect()
}

fn set(main: &mut Main, key: &str, value: Value) {
    let mut config = main.server_config().value().clone();
    config["settings"][key] = value;
    main.set_config(&config);
}

fn connection(runtime: &mut Runtime<App>, there: bool) {
    tower(runtime, |main| {
        main.view.connection = if there {
            Connection::Connected { failures: 0 }
        } else {
            Connection::Connecting { failures: 3 }
        };
    });
    settle(runtime);
}

/// The page "Threads" about one project, which the page is asked for once the machines are as they
/// are.
fn about_project(runtime: &mut Runtime<App>) -> String {
    let project = main_of(runtime).view.shell.projects[0].id.clone();
    let scope = Some(project.clone());
    desk(runtime, |main| main.set_settings_scope(scope));
    project
}

fn entry(project: &str, access: &str) -> Value {
    json!({project: {KEY: access}})
}

#[test]
fn the_page_names_the_machines_before_and_gives_them_what_was_picked() {
    let mut runtime = scene("settings-everywhere-threads");
    settle(&mut runtime);
    assert!(shows(&runtime, "Saved on Desk and Tower."));
    desk(&mut runtime, |main| main.change_scoped(KEY, json!("auto")));
    assert_eq!(tower(&mut runtime, sent), [json!({KEY: "auto"})]);

    let project = about_project(&mut runtime);
    assert!(shows(&runtime, "Saved on Desk and Tower."));
    desk(&mut runtime, |main| {
        main.change_scoped(KEY, json!("approval-required"));
    });
    let there = entry(&format!("tower-{project}"), "approval-required");
    let last = tower(&mut runtime, sent).pop();
    assert_eq!(last, Some(json!({"projectSettingsOverrides": there})));
}

#[test]
fn a_machine_that_is_away_or_came_later_is_named_and_gets_nothing() {
    for own_page in [false, true] {
        let mut runtime = scene("settings-everywhere-threads");
        settle(&mut runtime);
        connection(&mut runtime, false);
        let project = if own_page {
            let project = main_of(&runtime).view.shell.projects[0].id.clone();
            desk(&mut runtime, |main| {
                main.open_settings(Page::Projects);
                main.open_project_page(&project);
            });
            project
        } else {
            about_project(&mut runtime)
        };
        let pick = |runtime: &mut Runtime<App>, access: &str| {
            desk(runtime, |main| {
                if own_page {
                    main.set_project(&project, KEY, Some(json!(access)));
                } else {
                    main.change_scoped(KEY, json!(access));
                }
            });
        };
        let away = "Saved on Desk only. Not connected, so left out: Tower.";
        assert!(shows(&runtime, away), "own page: {own_page}");

        tower(&mut runtime, |main| set(main, KEY, json!("auto")));
        connection(&mut runtime, true);
        assert!(shows(&runtime, left_out()), "own page: {own_page}");
        let differs = "Different on Tower (Auto, as all projects)";
        assert!(shows(&runtime, differs), "own page: {own_page}");
        assert!(runtime.find("everywhere-defaultRuntimeMode").is_none());
        let but = "Also changed on Tower. Permissions go only where their row says.";
        assert_eq!(shows(&runtime, but), own_page);
        pick(&mut runtime, "full-access");
        assert!(tower(&mut runtime, sent).is_empty());
        assert_eq!(main_of(&runtime).notices_said().len(), 0);
    }
}

fn left_out() -> &'static str {
    "Saved on Desk only. Left out until this is opened again: Tower."
}

/// The page said that it is left out, and may have been believed.
#[test]
fn a_machine_that_was_away_while_the_page_is_open_gets_nothing_until_it_is_opened_again() {
    let mut runtime = scene("settings-everywhere-threads");
    settle(&mut runtime);
    connection(&mut runtime, false);
    connection(&mut runtime, true);
    assert!(shows(&runtime, left_out()));
    desk(&mut runtime, |main| main.change_scoped(KEY, json!("auto")));
    assert!(tower(&mut runtime, sent).is_empty());

    desk(&mut runtime, Main::close_settings);
    desk(&mut runtime, |main| main.open_settings(Page::Threads));
    assert!(shows(&runtime, "Saved on Desk and Tower."));
}

/// The page, or the search of the settings, in which the row of the permissions is found.
fn open_row(runtime: &mut Runtime<App>, searched: bool) {
    desk(runtime, Main::close_settings);
    desk(runtime, |main| {
        if searched {
            main.open_settings(Page::Home);
            main.preferences.search.replace_text("permissions");
        } else {
            main.open_settings(Page::Threads);
        }
    });
}

fn own(runtime: &mut Runtime<App>, there: bool) {
    desk(runtime, |main| {
        main.view.connection = if there {
            Connection::Connected { failures: 0 }
        } else {
            Connection::Connecting { failures: 3 }
        };
    });
}

/// Another machine draws the page meanwhile. What draws it always takes what is picked, so once the
/// shown one is back, which was named as left out, there is nothing to pick.
#[test]
fn the_shown_machine_that_was_away_gets_nothing_until_the_page_is_opened_again() {
    for (away_before, searched) in [(false, false), (true, false), (false, true), (true, true)] {
        let case = format!("before: {away_before}, searched: {searched}");
        let mut runtime = scene("settings-everywhere-threads");
        settle(&mut runtime);
        if away_before {
            own(&mut runtime, false);
        }
        open_row(&mut runtime, searched);
        own(&mut runtime, false);
        let stands_in = "Saved on Tower only. Not connected, so left out: Desk.";
        assert!(shows(&runtime, stands_in), "{case}");

        own(&mut runtime, true);
        nothing_to_pick(&mut runtime, "Desk", &case);
        desk(&mut runtime, |main| {
            main.change_scoped(KEY, json!("auto"));
            assert!(sent(main).is_empty(), "{case}");
        });
        assert!(tower(&mut runtime, sent).is_empty(), "{case}");

        open_row(&mut runtime, searched);
        assert!(shows(&runtime, "Saved on Desk and Tower."), "{case}");
        assert!(runtime.find("default-access-trigger").is_some(), "{case}");
    }
}

fn nothing_to_pick(runtime: &mut Runtime<App>, machine: &str, case: &str) {
    let words = format!("Not saved on {machine} until this is opened again.");
    assert!(shows(runtime, &words), "{case}");
    assert!(runtime.find("default-access-trigger").is_none(), "{case}");
    assert!(runtime.find("reset-access").is_none(), "{case}");
}

/// The other way round: the machine that was left out is the one that then draws the page.
#[test]
fn a_machine_that_was_left_out_and_then_stands_in_gets_nothing() {
    let mut runtime = scene("settings-everywhere-threads");
    settle(&mut runtime);
    connection(&mut runtime, false);
    connection(&mut runtime, true);
    assert!(shows(&runtime, left_out()));
    own(&mut runtime, false);
    assert_eq!(main_of(&runtime).settings_about(), Some("env-tower"));
    nothing_to_pick(&mut runtime, "Tower", "stands in");
    tower(&mut runtime, |main| main.change_scoped(KEY, json!("auto")));
    settle(&mut runtime);
    assert!(tower(&mut runtime, sent).is_empty());
}

/// On its own page no other machine stands in: what is shown stays, and so it does elsewhere.
#[test]
fn a_projects_page_whose_machine_is_away_saves_nothing_anywhere() {
    let mut runtime = scene("settings-everywhere-project");
    settle(&mut runtime);
    let (_, project) = main_of(&runtime).project_page().expect("the page");
    let project = project.id.clone();
    desk(&mut runtime, |main| {
        main.view.connection = Connection::Connecting { failures: 3 };
    });
    let words = "Not connected, so nothing is saved: Desk.";
    assert!(shows(&runtime, words));
    let but = "Also changed on Tower. Permissions go only where their row says.";
    assert!(shows(&runtime, but));
    desk(&mut runtime, |main| {
        main.set_project(&project, KEY, Some(json!("full-access")));
    });
    assert!(tower(&mut runtime, sent).is_empty());
}

/// The page still named it as the person pressed.
#[test]
fn a_machine_that_is_lost_at_the_press_is_said_not_to_have_it() {
    let mut runtime = scene("settings-everywhere-threads");
    settle(&mut runtime);
    tower(&mut runtime, |main| {
        main.view.connection = Connection::Connecting { failures: 1 };
    });
    desk(&mut runtime, |main| main.change_scoped(KEY, json!("auto")));
    assert!(tower(&mut runtime, sent).is_empty());
    assert_eq!(titles(&runtime), ["Default permissions not saved on Tower"]);
}

/// The way back leads to what holds for all projects, which on another machine can be more.
#[test]
fn a_reset_gives_no_machine_another_access_than_the_page_shows() {
    let reset = |all_there: &str| {
        let mut runtime = scene("settings-everywhere-threads");
        settle(&mut runtime);
        let project = about_project(&mut runtime);
        let there = format!("tower-{project}");
        let own = "projectSettingsOverrides";
        desk(&mut runtime, |main| {
            set(main, KEY, json!("approval-required"));
            set(main, own, entry(&project, "auto"));
        });
        tower(&mut runtime, |main| {
            set(main, KEY, json!(all_there));
            set(main, own, entry(&there, "auto"));
        });
        settle(&mut runtime);
        desk(&mut runtime, |main| main.inherit(KEY));
        (tower(&mut runtime, sent), titles(&runtime), there)
    };
    let (sent, said, _) = reset("full-access");
    assert!(sent.is_empty(), "{sent:?}");
    assert_eq!(said, ["Default permissions not reset on Tower"]);

    let (sent, said, there) = reset("approval-required");
    assert_eq!(sent, [json!({"projectSettingsOverrides": {there: null}})]);
    assert!(said.is_empty(), "{said:?}");
}

/// The project has no access of its own here, so the way back would be the same as a reset there.
#[test]
fn use_this_everywhere_gives_the_access_that_is_shown() {
    let mut runtime = scene("settings-everywhere-threads");
    settle(&mut runtime);
    let project = about_project(&mut runtime);
    let there = format!("tower-{project}");
    desk(&mut runtime, |main| {
        set(main, KEY, json!("approval-required"));
    });
    tower(&mut runtime, |main| {
        set(main, KEY, json!("full-access"));
        set(main, "projectSettingsOverrides", entry(&there, "auto"));
    });
    settle(&mut runtime);
    let button = "everywhere-defaultRuntimeMode";
    assert!(runtime.find(button).is_some());
    runtime.update(|_, tx| tx.scroll_into_view(button));
    settle(&mut runtime);
    runtime.click(button);
    settle(&mut runtime);
    let given = entry(&there, "approval-required");
    let wanted = [json!({"projectSettingsOverrides": given})];
    assert_eq!(tower(&mut runtime, sent), wanted);
}

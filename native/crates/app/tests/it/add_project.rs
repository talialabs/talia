//! "Add project" with more than one machine known.

use std::sync::Arc;

use rune::{Key, KeyEvent, Mods, Runtime};
use serde_json::{Value, json};
use talia_native::app::places::Step;
use talia_native::app::{App, Main, Server};
use talia_native_client::access::{Ask, Reply};
use talia_native_client::connection::State as Connection;
use talia_native_client::{Action, Event};

use crate::{scene, settle};

/// What the open step says about its machine.
fn machine(runtime: &Runtime<App>) -> Option<String> {
    let mut elements = runtime.elements().into_iter();
    let row = elements.find(|one| one.key.as_deref() == Some("add-machine"))?;
    row.label
}

/// Goes through every step, and gives what each says about its machine.
fn steps(name: &str) -> Vec<Option<String>> {
    let mut runtime = scene(name);
    let mut said = Vec::new();
    let steps = [
        None,
        Some(Step::Folder),
        Some(Step::Address),
        Some(Step::Destination(
            "https://example.com/acme/lamp".to_owned(),
        )),
    ];
    for step in steps {
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            main.set_config(&json!({"newProjectsRoot": "/home/keeper/new", "settings": {}}));
            main.open_add_project();
            if let Some(step) = step {
                main.choose_source(step);
            }
        });
        settle(&mut runtime);
        assert!(runtime.find("add-dialog").is_some());
        said.push(machine(&runtime));
    }
    runtime.update(|app, _| {
        app.main_mut().expect("the main screen").open_new_project();
    });
    settle(&mut runtime);
    assert!(runtime.find("making-dialog").is_some());
    said.push(machine(&runtime));
    let github = &talia_native_client::starts::projects::HOSTS[0];
    runtime.update(|app, _| {
        app.main_mut().expect("the main screen").open_lookup(github);
    });
    settle(&mut runtime);
    said.push(machine(&runtime));
    said
}

#[test]
fn every_step_names_its_machine_once_there_is_a_second_one() {
    let desk = Some("On Desk".to_owned());
    assert_eq!(steps("spread"), vec![desk; 6]);
}

#[test]
fn with_one_machine_no_step_names_it() {
    assert_eq!(steps("field"), vec![None; 6]);
}

const DESK: &str = "env-desk";
const TOWER: &str = "env-tower";
const CREATE: &str = "projects.createNew";
const ADD: &str = "projects.mutate";
const CLONE: &str = "projectClone.start";
const LOOKUP: &str = "sourceControl.lookupRepository";
const HOSTS_OF: &str = "server.discoverSourceControl";
const BROWSE: &str = "filesystem.browse";

fn at<'a>(runtime: &'a mut Runtime<App>, server: &str) -> &'a mut Main {
    runtime.state.screen_of_mut(server).expect("the machine")
}

fn actions<'a>(runtime: &'a mut Runtime<App>, server: &str) -> &'a [Action] {
    let Server::Scripted(actions) = &at(runtime, server).server else {
        panic!("a scene has no server");
    };
    actions
}

/// What the machine was asked for with this method.
fn asked(runtime: &mut Runtime<App>, server: &str, method: &str) -> Vec<(u64, Value)> {
    let sent = { actions(runtime, server).iter() }.filter_map(|action| match action {
        Action::Call { number, call } if call.method == method => {
            Some((*number, call.payload.clone()))
        }
        _ => None,
    });
    sent.collect()
}

/// How often the machine was told to do something, and not only asked.
fn told(runtime: &mut Runtime<App>, server: &str) -> usize {
    let does = [CREATE, CLONE, LOOKUP, ADD];
    let methods = { does.iter() }.map(|method| asked(runtime, server, method).len());
    methods.sum()
}

fn poll(runtime: &mut Runtime<App>) {
    runtime.update(|app, tx| {
        talia_native::app::poll(app, 0.0, tx);
    });
    settle(runtime);
}

fn answer(runtime: &mut Runtime<App>, server: &str, method: &str, value: Value) {
    let (number, _) = asked(runtime, server, method).pop().expect(method);
    at(runtime, server).heard(Event::Answered {
        number,
        answer: Ok(value),
    });
    settle(runtime);
    poll(runtime);
}

fn connection(runtime: &mut Runtime<App>, server: &str, connected: bool) {
    at(runtime, server).view.connection = if connected {
        Connection::Connected { failures: 0 }
    } else {
        Connection::Waiting {
            failures: 1,
            reason: "gone".to_owned(),
        }
    };
    settle(runtime);
}

/// The session of the machine turns out to have these scopes.
fn may(runtime: &mut Runtime<App>, server: &str, scopes: &[&str]) {
    let number = { actions(runtime, server).iter().rev() }.find_map(|action| match action {
        Action::Access {
            number,
            ask: Ask::Session,
        } => Some(*number),
        _ => None,
    });
    let answer = Ok(Reply::Session {
        scopes: scopes.iter().map(|one| (*one).to_owned()).collect(),
        policy: None,
    });
    at(runtime, server).heard(Event::Access {
        number: number.expect("the session was asked"),
        answer,
    });
    settle(runtime);
}

/// Which machine the window shows.
fn shown(runtime: &Runtime<App>) -> &str {
    let main = runtime.state.main().expect("the main screen");
    &main.environment
}

fn offered(runtime: &Runtime<App>) -> Vec<String> {
    let elements = runtime.elements().into_iter();
    let rows = elements.filter(|one| {
        !one.exiting && { one.key.as_deref() }.is_some_and(|key| key.starts_with("add-on:"))
    });
    rows.filter_map(|one| one.label).collect()
}

/// What the open step says went wrong.
fn error(runtime: &mut Runtime<App>) -> Option<String> {
    [DESK, TOWER].into_iter().find_map(|server| {
        let adding = at(runtime, server).places.adding.as_ref()?;
        adding.error.clone()
    })
}

fn said(runtime: &Runtime<App>) -> Vec<String> {
    let main = runtime.state.main().expect("the main screen");
    let said = main.notices_said().into_iter();
    said.map(|(_, title, text)| format!("{title}{}", text.unwrap_or_default()))
        .collect()
}

fn hit(runtime: &mut Runtime<App>, key: Key) {
    runtime.key(KeyEvent::from(key));
    settle(runtime);
}

fn type_in(runtime: &mut Runtime<App>, words: &str) {
    for letter in words.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(runtime);
}

fn press(runtime: &mut Runtime<App>, key: &str) {
    assert!(runtime.find(key).is_some(), "{key} is not there");
    runtime.click(key);
    settle(runtime);
}

/// "Desk" is shown, "Tower" is the second machine; both make new projects.
fn two() -> Runtime<App> {
    let mut runtime = scene("spread");
    for (server, root) in [(DESK, "/desk/new"), (TOWER, "/tower/new")] {
        connection(&mut runtime, server, true);
        let main = at(&mut runtime, server);
        main.set_config(&json!({"newProjectsRoot": root, "settings": {}}));
    }
    settle(&mut runtime);
    runtime
}

fn begin(runtime: &mut Runtime<App>) {
    runtime.update(|app, _| app.add_project());
    settle(runtime);
}

/// The sources of "Tower", chosen from the list.
fn on_tower() -> Runtime<App> {
    let mut runtime = two();
    begin(&mut runtime);
    press(&mut runtime, "add-on:env-tower");
    assert_eq!(machine(&runtime).as_deref(), Some("On Tower"));
    let github = json!({"sourceControlProviders": [{"kind": "github", "label": "GitHub",
        "status": "available", "installHint": "Install it", "auth": {"status": "authenticated",
        "account": {"_tag": "Some", "value": "keeper"}, "detail": {"_tag": "None"}}}]});
    answer(&mut runtime, TOWER, HOSTS_OF, github);
    runtime
}

/// "Tower" has added the project; its list has it already.
fn added(runtime: &mut Runtime<App>, method: &str, value: Value) {
    assert_eq!(shown(runtime), "Desk");
    answer(runtime, TOWER, method, value);
    assert_eq!(shown(runtime), "Tower");
}

fn project_of_tower(runtime: &mut Runtime<App>) -> String {
    let main = at(runtime, TOWER);
    main.view.shell.projects[0].id.clone()
}

#[test]
fn with_two_machines_the_machine_is_asked_first() {
    let mut runtime = two();
    let before = asked(&mut runtime, TOWER, HOSTS_OF).len();
    begin(&mut runtime);
    assert_eq!(offered(&runtime), ["Desk", "Tower"]);
    assert_eq!(machine(&runtime), None);
    assert!(runtime.find("source-new").is_none());
    // Nothing is asked of a machine that is only offered.
    assert_eq!(asked(&mut runtime, TOWER, HOSTS_OF).len(), before);
    hit(&mut runtime, Key::Down);
    hit(&mut runtime, Key::Enter);
    assert_eq!(machine(&runtime).as_deref(), Some("On Tower"));
    assert_eq!(asked(&mut runtime, TOWER, HOSTS_OF).len(), before + 1);
    assert!(asked(&mut runtime, DESK, HOSTS_OF).is_empty());
    assert_eq!(shown(&runtime), "Desk");
    // Back to the machines, and out.
    hit(&mut runtime, Key::Escape);
    assert_eq!(offered(&runtime), ["Desk", "Tower"]);
    hit(&mut runtime, Key::Enter);
    assert_eq!(machine(&runtime).as_deref(), Some("On Desk"));
    press(&mut runtime, "add-back");
    hit(&mut runtime, Key::Escape);
    assert!(runtime.find("add-dialog").is_none());
    assert_eq!(shown(&runtime), "Desk");
}

#[test]
fn with_one_machine_there_is_no_choice() {
    let mut runtime = scene("field");
    begin(&mut runtime);
    assert_eq!(offered(&runtime), Vec::<String>::new());
    assert!(runtime.find("source-folder").is_some());
    hit(&mut runtime, Key::Escape);
    assert!(runtime.find("add-dialog").is_none());
}

#[test]
fn a_new_project_is_made_on_the_chosen_machine_only() {
    let mut runtime = on_tower();
    press(&mut runtime, "source-new");
    assert_eq!(machine(&runtime).as_deref(), Some("On Tower"));
    type_in(&mut runtime, "The Lamp Room");
    let mut elements = runtime.elements().into_iter();
    let summary = elements.find(|one| one.key.as_deref() == Some("new-project-summary"));
    let summary = summary.and_then(|one| one.accessible_name);
    // The folder is under the one of that machine.
    let creates = "Creates /tower/new/the-lamp-room";
    assert_eq!(summary.as_deref(), Some(creates));
    press(&mut runtime, "making-go");
    let made = asked(&mut runtime, TOWER, CREATE);
    assert_eq!(made.len(), 1);
    assert_eq!(made[0].1, json!({"name": "The Lamp Room"}));
    assert_eq!(told(&mut runtime, DESK), 0);
    let project = project_of_tower(&mut runtime);
    let root = "/tower/new/the-lamp-room";
    let value = json!({"projectId": project, "workspaceRoot": root});
    added(&mut runtime, CREATE, value);
    let main = runtime.state.main().expect("the main screen");
    let draft = main.new_draft().expect("a new thread");
    assert_eq!(draft.row.project_id, project);
    assert_eq!(told(&mut runtime, DESK), 0);
}

#[test]
fn a_repository_is_looked_up_and_cloned_on_the_chosen_machine_only() {
    let mut runtime = on_tower();
    press(&mut runtime, "source-github");
    assert_eq!(machine(&runtime).as_deref(), Some("On Tower"));
    type_in(&mut runtime, "acme/lamp");
    hit(&mut runtime, Key::Enter);
    let looked = asked(&mut runtime, TOWER, LOOKUP);
    assert_eq!(looked.len(), 1);
    let found = json!({"provider": "github", "nameWithOwner": "acme/lamp",
        "url": "https://example.com/acme/lamp", "sshUrl": "git@example.com:acme/lamp"});
    answer(&mut runtime, TOWER, LOOKUP, found);
    assert_eq!(machine(&runtime).as_deref(), Some("On Tower"));
    press(&mut runtime, "add-submit");
    let cloned = asked(&mut runtime, TOWER, CLONE);
    assert_eq!(cloned.len(), 1);
    assert_eq!(cloned[0].1["destinationPath"], "~/lamp");
    assert_eq!(told(&mut runtime, DESK), 0);
    assert!(asked(&mut runtime, DESK, BROWSE).is_empty());
    assert_eq!(shown(&runtime), "Desk");
}

#[test]
fn a_folder_is_listed_and_added_on_the_chosen_machine_only() {
    let mut runtime = on_tower();
    press(&mut runtime, "source-folder");
    let listed = asked(&mut runtime, TOWER, BROWSE);
    assert!(!listed.is_empty());
    assert!(asked(&mut runtime, DESK, BROWSE).is_empty());
    type_in(&mut runtime, "lighthouse");
    press(&mut runtime, "add-submit");
    let made = asked(&mut runtime, TOWER, ADD);
    assert_eq!(made.len(), 1);
    assert_eq!(made[0].1["workspaceRoot"], "~/lighthouse");
    assert_eq!(told(&mut runtime, DESK), 0);
}

#[test]
fn a_machine_that_leaves_gives_a_sentence_and_not_another_machine() {
    // While the machines are offered, with the keys on it.
    let mut runtime = two();
    begin(&mut runtime);
    hit(&mut runtime, Key::Down);
    connection(&mut runtime, TOWER, false);
    assert_eq!(offered(&runtime), ["Desk"]);
    hit(&mut runtime, Key::Enter);
    assert_eq!(
        error(&mut runtime).as_deref(),
        Some("Tower is not connected.")
    );
    assert_eq!(machine(&runtime), None);

    // The one that the keys are on from the start.
    let mut runtime = two();
    begin(&mut runtime);
    connection(&mut runtime, DESK, false);
    hit(&mut runtime, Key::Enter);
    assert_eq!(
        error(&mut runtime).as_deref(),
        Some("Desk is not connected.")
    );
    assert_eq!(offered(&runtime), ["Tower"]);
    assert_eq!(told(&mut runtime, TOWER), 0);

    // After it was chosen: at the folder, and in both forms.
    let mut runtime = on_tower();
    press(&mut runtime, "source-folder");
    type_in(&mut runtime, "lighthouse");
    connection(&mut runtime, TOWER, false);
    let away = Some("Tower is not connected".to_owned());
    assert_eq!(machine(&runtime), away);
    press(&mut runtime, "add-submit");
    assert_eq!(
        error(&mut runtime).as_deref(),
        Some("Tower is not connected.")
    );
    for (source, words) in [("source-new", "The Lamp Room"), ("source-github", "a/b")] {
        let mut runtime = on_tower();
        press(&mut runtime, source);
        type_in(&mut runtime, words);
        connection(&mut runtime, TOWER, false);
        assert_eq!(machine(&runtime), away);
        hit(&mut runtime, Key::Enter);
        press(&mut runtime, "making-go");
        let said = said(&runtime);
        assert!(
            said.contains(&"Tower is not connected.".to_owned()),
            "{said:?}"
        );
        assert_eq!(told(&mut runtime, TOWER), 0, "{source}");
        assert_eq!(told(&mut runtime, DESK), 0, "{source}");
    }
    assert_eq!(told(&mut runtime, TOWER), 0);
    assert_eq!(told(&mut runtime, DESK), 0);
}

#[test]
fn a_machine_that_is_removed_meanwhile_ends_it_with_a_sentence() {
    let mut runtime = on_tower();
    press(&mut runtime, "source-folder");
    runtime.update(|app, tx| app.remove_machine(TOWER, tx));
    settle(&mut runtime);
    assert!(runtime.find("add-dialog").is_none());
    let said = said(&runtime);
    let words = "No project was addedTower was removed.".to_owned();
    assert!(said.contains(&words), "{said:?}");
    assert_eq!(told(&mut runtime, DESK), 0);
}

#[test]
fn only_a_machine_that_can_have_it_is_offered() {
    // One that is away is not; with one left there is nothing to choose.
    let mut runtime = two();
    connection(&mut runtime, TOWER, false);
    begin(&mut runtime);
    assert_eq!(offered(&runtime), Vec::<String>::new());
    assert_eq!(machine(&runtime).as_deref(), Some("On Desk"));

    // One where the session may only look leaves the list when that is known.
    let mut runtime = two();
    begin(&mut runtime);
    may(&mut runtime, DESK, &["orchestration:read"]);
    may(&mut runtime, TOWER, &["orchestration:operate"]);
    assert_eq!(offered(&runtime), ["Tower"]);
    begin(&mut runtime);
    assert_eq!(machine(&runtime).as_deref(), Some("On Tower"));
    assert_eq!(shown(&runtime), "Desk");

    // None at all.
    let mut runtime = two();
    connection(&mut runtime, TOWER, false);
    connection(&mut runtime, DESK, false);
    begin(&mut runtime);
    assert_eq!(offered(&runtime), Vec::<String>::new());
    assert!(runtime.find("add-said").is_some());
    hit(&mut runtime, Key::Enter);
    assert_eq!(told(&mut runtime, DESK) + told(&mut runtime, TOWER), 0);
}

#[test]
fn a_new_project_asks_for_a_machine_that_makes_them() {
    let mut runtime = two();
    runtime.update(|app, _| app.new_project());
    settle(&mut runtime);
    assert_eq!(offered(&runtime), ["Desk", "Tower"]);
    press(&mut runtime, "add-on:env-tower");
    assert!(runtime.find("making-dialog").is_some());
    assert_eq!(machine(&runtime).as_deref(), Some("On Tower"));
    // Without a folder for new projects a machine is not one of them.
    let mut runtime = two();
    at(&mut runtime, DESK).set_config(&json!({"settings": {}}));
    runtime.update(|app, _| app.new_project());
    settle(&mut runtime);
    assert_eq!(machine(&runtime).as_deref(), Some("On Tower"));
}

/// A part that has only one server's screen opens the dialog there; the app then asks.
#[test]
fn the_machine_is_asked_wherever_it_is_opened() {
    let mut runtime = two();
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        Arc::make_mut(&mut main.view.shell).projects.clear();
        main.new_thread();
    });
    poll(&mut runtime);
    assert_eq!(offered(&runtime), ["Desk", "Tower"]);
}

/// The palette would leave what is written in the dialog of a machine that is not shown.
#[test]
fn the_palette_stays_closed_over_the_dialog_of_another_machine() {
    let mut runtime = on_tower();
    press(&mut runtime, "source-folder");
    let mac = cfg!(target_os = "macos");
    let mods = Mods {
        cmd: true,
        ctrl: !mac,
        logo: mac,
        shift: false,
        alt: false,
    };
    let key = Key::Text("k".to_owned());
    runtime.key(KeyEvent { key, mods });
    settle(&mut runtime);
    assert!(runtime.find("add-dialog").is_some());
    assert!(runtime.find("palette").is_none());
}

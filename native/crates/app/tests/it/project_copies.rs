//! The name, icon, pin and archiving of a project that two machines have: "Desk" is shown.

use std::path::Path;
use std::sync::Arc;

use rune::Runtime;
use serde_json::{Value, json};
use talia_native::app::project_setup::picker::Tab;
use talia_native::app::{App, Main, Server};
use talia_native_client::attached::File;
use talia_native_client::connection::State as Connection;
use talia_native_client::thread_pulls::identity::Identity;
use talia_native_client::wire::Project;
use talia_native_client::{Action, Event, Refusal};

use crate::window::main_of;
use crate::{scene, settle};

const TOWER: &str = "env-tower";

fn tower<T>(runtime: &mut Runtime<App>, act: impl FnOnce(&mut Main) -> T) -> T {
    act(runtime.state.scripted_aside(TOWER).expect("the tower"))
}

/// What a server was told of its projects, each with its number.
fn sent(main: &Main) -> Vec<(u64, Value)> {
    let Server::Scripted(actions) = &main.server else {
        panic!("a scene has no server");
    };
    let sent = actions.iter().filter_map(|action| match action {
        Action::Call { number, call } if call.method == "projects.mutate" => {
            Some((*number, call.payload.clone()))
        }
        _ => None,
    });
    sent.collect()
}

fn page() -> Runtime<App> {
    let mut runtime = scene("settings-everywhere-project");
    settle(&mut runtime);
    runtime
}

/// The open project's id on the shown machine; on the other it is `tower-` and the same.
fn project(runtime: &Runtime<App>) -> String {
    let (_, project) = main_of(runtime).project_page().expect("the page");
    project.id.clone()
}

fn change_project(main: &mut Main, id: &str, act: impl FnOnce(&mut Project)) {
    let shell = Arc::make_mut(&mut main.view.shell);
    let mut projects = shell.projects.iter_mut();
    let project = projects.find(|one| one.id == id).expect("the project");
    act(Arc::make_mut(project));
}

fn rename(runtime: &mut Runtime<App>, title: &str) {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let name = main.project_title_mut().expect("the name");
        name.replace_text(title.to_owned());
        main.save_project_title();
    });
    settle(runtime);
}

fn answer(main: &mut Main, answer: Result<Value, Refusal>) {
    let (number, _) = sent(main).pop().expect("a change");
    main.heard(Event::Answered { number, answer });
}

fn refusal(text: &str) -> Refusal {
    Refusal {
        tag: "ProjectMutationError".to_owned(),
        text: text.to_owned(),
    }
}

fn notices(runtime: &Runtime<App>) -> Vec<(String, Option<String>)> {
    let said = main_of(runtime).notices_said().into_iter();
    said.map(|(_, title, text)| (title, text)).collect()
}

fn shows(runtime: &Runtime<App>, words: &str) -> bool {
    let mut all = runtime.elements().into_iter().filter_map(|one| one.text);
    all.any(|text| text.contains(words))
}

fn leave(runtime: &mut Runtime<App>) {
    tower(runtime, |main| {
        main.view.connection = Connection::Connecting { failures: 3 };
    });
    settle(runtime);
}

#[test]
fn a_name_goes_to_every_machine_and_the_page_says_so_before() {
    let mut runtime = page();
    let id = project(&runtime);
    assert!(shows(&runtime, "thread lists. Also changed on Tower."));
    assert!(shows(&runtime, "Automatic. Also changed on Tower."));
    rename(&mut runtime, "Harbour");
    let here = sent(main_of(&runtime));
    let there = tower(&mut runtime, |main| sent(main));
    assert_eq!((here.len(), there.len()), (1, 1));
    assert_eq!(here[0].1["projectId"], id);
    assert_eq!(here[0].1["title"], "Harbour");
    assert_eq!(there[0].1["projectId"], format!("tower-{id}"));
    assert_eq!(there[0].1["title"], "Harbour");
    assert!(notices(&runtime).is_empty());
}

#[test]
fn a_machine_that_is_away_keeps_the_change_from_all_and_is_named() {
    let mut runtime = page();
    leave(&mut runtime);
    assert!(shows(&runtime, "Tower is not connected"));
    rename(&mut runtime, "Harbour");
    assert!(sent(main_of(&runtime)).is_empty());
    assert!(tower(&mut runtime, |main| sent(main)).is_empty());
    let why = Some("Connect Tower and try again.".to_owned());
    let said = |title: &str| (title.to_owned(), why.clone());
    assert_eq!(notices(&runtime), [said("Failed to rename project")]);
    assert!(shows(&runtime, "“Harbour” is not saved."));

    runtime.click("pin-project");
    settle(&mut runtime);
    assert!(sent(main_of(&runtime)).is_empty());
    assert!(notices(&runtime).contains(&said("Failed to pin project")));

    // Once it is back the same name can be sent.
    tower(&mut runtime, |main| {
        main.view.connection = Connection::Connected { failures: 0 };
    });
    rename(&mut runtime, "Harbour");
    assert_eq!(sent(main_of(&runtime)).len(), 1);
    assert_eq!(tower(&mut runtime, |main| sent(main)).len(), 1);
    assert!(!shows(&runtime, "is not saved."));
}

#[test]
fn a_machine_that_refuses_a_name_is_named_and_one_press_tries_again() {
    let mut runtime = page();
    let id = project(&runtime);
    rename(&mut runtime, "Harbour");
    let main = runtime.state.main_mut().expect("the main screen");
    answer(main, Ok(json!({})));
    change_project(main, &id, |one| one.title = "Harbour".to_owned());
    settle(&mut runtime);
    assert!(runtime.find("name-everywhere").is_none(), "not answered");
    let old = tower(&mut runtime, |main| {
        answer(main, Err(refusal("The list is read only.")));
        main.view.shell.projects[0].title.clone()
    });
    settle(&mut runtime);
    let said = (
        "Failed to rename project on Tower".to_owned(),
        Some("The list is read only.".to_owned()),
    );
    assert_eq!(notices(&runtime), [said]);
    assert!(shows(&runtime, &format!("Called “{old}” on Tower.")));
    runtime.click("name-everywhere");
    settle(&mut runtime);
    let there = tower(&mut runtime, |main| sent(main));
    assert_eq!(there.len(), 2);
    assert_eq!(there[1].1["title"], "Harbour");
}

#[test]
fn a_pin_goes_to_every_machine_and_a_refusal_shows_where_it_holds() {
    let mut runtime = page();
    let id = project(&runtime);
    runtime.click("pin-project");
    settle(&mut runtime);
    assert_eq!(sent(main_of(&runtime))[0].1["pinned"], true);
    let there = tower(&mut runtime, |main| sent(main));
    assert_eq!(there[0].1["projectId"], format!("tower-{id}"));
    assert_eq!(there[0].1["pinned"], true);

    let main = runtime.state.main_mut().expect("the main screen");
    answer(main, Ok(json!({})));
    change_project(main, &id, |one| one.pinned = true);
    tower(&mut runtime, |main| {
        answer(main, Err(refusal("The list is read only.")));
    });
    settle(&mut runtime);
    assert_eq!(notices(&runtime)[0].0, "Failed to pin project on Tower");
    assert!(shows(&runtime, "Pinned on Desk only."));
    // It counts as pinned, so the press takes it off everywhere.
    runtime.click("pin-project");
    settle(&mut runtime);
    let last = |sent: Vec<(u64, Value)>| sent.last().expect("a change").1["pinned"].clone();
    assert_eq!(last(sent(main_of(&runtime))), false);
    assert_eq!(last(tower(&mut runtime, |main| sent(main))), false);
}

#[test]
fn a_server_that_keeps_no_pins_is_named() {
    let mut runtime = page();
    tower(&mut runtime, |main| {
        let mut config = main.server_config().value().clone();
        config["environment"]["capabilities"]["projectOrganization"] = json!(false);
        main.set_config(&config);
    });
    settle(&mut runtime);
    runtime.click("pin-project");
    settle(&mut runtime);
    assert!(sent(main_of(&runtime)).is_empty());
    let (_, why) = notices(&runtime).pop().expect("a notice");
    assert!(why.is_some_and(|why| why.starts_with("Tower does not keep pins.")));
}

/// Another folder of the same repository is a project with a name of its own, though the list
/// shows both as one, which is pinned as one.
#[test]
fn another_folder_of_the_repository_keeps_its_name() {
    let mut runtime = page();
    let id = project(&runtime);
    tower(&mut runtime, |main| {
        change_project(main, &format!("tower-{id}"), |one| {
            let known = one.repository_identity.take().expect("a repository");
            one.workspace_root = "/home/keeper/whole/part".to_owned();
            one.repository_identity = Some(Identity {
                root_path: Some("/home/keeper/whole".to_owned()),
                ..known
            });
        });
    });
    settle(&mut runtime);
    rename(&mut runtime, "Harbour");
    assert_eq!(sent(main_of(&runtime)).len(), 1);
    assert!(tower(&mut runtime, |main| sent(main)).is_empty());
    runtime.click("pin-project");
    settle(&mut runtime);
    assert_eq!(tower(&mut runtime, |main| sent(main)).len(), 1);
}

/// Of two at that folder the one that was put away does not stand for the machine.
#[test]
fn a_name_goes_to_the_copy_that_was_not_put_away() {
    let mut runtime = page();
    let id = project(&runtime);
    tower(&mut runtime, |main| {
        let shell = Arc::make_mut(&mut main.view.shell);
        let mut old = (*shell.projects[0]).clone();
        old.id = "old".to_owned();
        old.workspace_root = "/home/keeper/old".to_owned();
        old.archived = true;
        shell.projects.insert(0, Arc::new(old));
    });
    settle(&mut runtime);
    rename(&mut runtime, "Harbour");
    let there = tower(&mut runtime, |main| sent(main));
    assert_eq!(there.len(), 1);
    assert_eq!(there[0].1["projectId"], format!("tower-{id}"));
}

/// The shown machine refused and the other took the name: the button sends what is in the field.
#[test]
fn the_button_sends_the_name_that_is_written() {
    let mut runtime = page();
    let id = project(&runtime);
    rename(&mut runtime, "Harbour");
    let main = runtime.state.main_mut().expect("the main screen");
    answer(main, Err(refusal("The list is read only.")));
    tower(&mut runtime, |main| {
        answer(main, Ok(json!({})));
        change_project(main, &format!("tower-{id}"), |one| {
            one.title = "Harbour".to_owned();
        });
    });
    settle(&mut runtime);
    assert!(shows(&runtime, "“Harbour” is not saved."));
    runtime.click("name-everywhere");
    settle(&mut runtime);
    let here = sent(main_of(&runtime));
    assert_eq!(here.len(), 2);
    assert_eq!(here[1].1["title"], "Harbour");
    let there = tower(&mut runtime, |main| sent(main));
    assert_eq!(there.last().expect("a name").1["title"], "Harbour");
}

fn press(runtime: &mut Runtime<App>, key: &str) {
    runtime.update(|_, tx| tx.scroll_into_view(key));
    settle(runtime);
    runtime.click(key);
    settle(runtime);
}

/// Picks an emoji and saves it.
fn choose(runtime: &mut Runtime<App>, emoji: &str) {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.open_icon_picker();
        let picker = main.icon_picker_mut().expect("the picker");
        picker.tab = Tab::Emoji;
        picker.pick_emoji(emoji);
        main.save_icon();
    });
    settle(runtime);
}

/// Picks a file with the dialog of this machine's files, from a place in the project's folder or
/// from anywhere.
fn choose_file(runtime: &mut Runtime<App>, path: &str) {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.open_icon_files();
        let folder = main.icon_files().expect("the dialog").cwd.clone();
        main.pick_icon_file_here(&Path::new(&folder).join(path));
    });
    settle(runtime);
}

#[test]
fn an_icon_goes_to_every_machine_and_one_that_refused_it_can_be_told_again() {
    let mut runtime = page();
    let id = project(&runtime);
    let rocket = json!({"kind": "emoji", "emoji": "🚀"});
    choose(&mut runtime, "🚀");
    let here = sent(main_of(&runtime));
    let there = tower(&mut runtime, |main| sent(main));
    assert_eq!((here.len(), there.len()), (1, 1));
    assert_eq!(here[0].1["projectIcon"], rocket);
    assert_eq!(there[0].1["projectId"], format!("tower-{id}"));
    assert_eq!(there[0].1["projectIcon"], rocket);
    assert_eq!(there[0].1["faviconPath"], Value::Null);

    let main = runtime.state.main_mut().expect("the main screen");
    answer(main, Ok(json!({})));
    change_project(main, &id, |one| one.project_icon = Some(rocket.clone()));
    settle(&mut runtime);
    assert!(runtime.find("icon-everywhere").is_none(), "not answered");
    tower(&mut runtime, |main| {
        answer(main, Err(refusal("The list is read only.")));
    });
    settle(&mut runtime);
    let title = "Failed to update project icon on Tower";
    assert_eq!(notices(&runtime)[0].0, title);
    // The lists draw it for both, but Tower does not have it.
    assert!(shows(&runtime, "Chosen on Desk only."));
    press(&mut runtime, "icon-everywhere");
    let there = tower(&mut runtime, |main| sent(main));
    assert_eq!(there.len(), 2);
    assert_eq!(there[1].1["projectIcon"], rocket);
}

const OUTSIDE: &str = "/srv/pictures/mark.png";
const BYTES: &[u8] = b"the picture";

fn actions(main: &Main) -> &[Action] {
    let Server::Scripted(actions) = &main.server else {
        panic!("a scene has no server");
    };
    actions
}

fn last_call(main: &Main, method: &str) -> (u64, Value) {
    let mut calls = actions(main).iter().rev();
    let found = calls.find_map(|action| match action {
        Action::Call { number, call } if call.method == method => {
            Some((*number, call.payload.clone()))
        }
        _ => None,
    });
    found.unwrap_or_else(|| panic!("{method} was not asked"))
}

/// The machine is asked for its own picture through the project's icon, and gives it.
fn read_picture(main: &mut Main, path: &str) {
    let (number, asked) = last_call(main, "assets.createUrl");
    assert_eq!(asked["resource"]["_tag"], "project-favicon");
    assert_eq!(asked["resource"]["path"], path);
    let answer = Ok(json!({"relativeUrl": "/api/assets/a/v1-mark.png", "sourcePath": path}));
    main.heard(Event::Answered { number, answer });
    let mut last = actions(main).iter().rev();
    let number = last.find_map(|action| match action {
        Action::Fetch { number, .. } => Some(*number),
        _ => None,
    });
    let file = Ok(File {
        decoded: None,
        bytes: Arc::from(BYTES),
    });
    let number = number.expect("the picture is fetched");
    main.heard(Event::Fetched { number, file });
}

/// The machine takes the picture as an upload; what its project is then told.
fn take_picture(main: &mut Main) -> Value {
    let (number, asked) = last_call(main, "attachments.createUploadUrl");
    assert!(asked["name"].as_str().expect("a name").ends_with(".png"));
    assert_eq!(asked["sizeBytes"], BYTES.len());
    let answer = Ok(json!({
        "attachmentId": "pending-1", "relativeUrl": "/api/attachments/upload/t.s",
        "expiresAt": 1,
    }));
    main.heard(Event::Answered { number, answer });
    let number = match actions(main).last() {
        Some(Action::Upload { number, bytes, .. }) => {
            assert_eq!(&**bytes, BYTES);
            *number
        }
        _ => panic!("the picture is sent"),
    };
    let answer = Ok(Value::Null);
    main.heard(Event::Answered { number, answer });
    let (_, told) = sent(main).pop().expect("a change");
    told
}

/// A file of the project is one on every machine; one from elsewhere goes to each.
#[test]
fn a_picture_from_outside_the_project_goes_to_every_machine() {
    let mut runtime = page();
    let id = project(&runtime);
    choose_file(&mut runtime, "art/mark.png");
    let here = sent(main_of(&runtime));
    let there = tower(&mut runtime, |main| sent(main));
    assert_eq!(here[0].1["faviconPath"], "art/mark.png");
    assert_eq!(there[0].1["faviconPath"], "art/mark.png");
    let main = runtime.state.main_mut().expect("the main screen");
    answer(main, Ok(json!({})));
    tower(&mut runtime, |main| answer(main, Ok(json!({}))));
    settle(&mut runtime);

    choose_file(&mut runtime, OUTSIDE);
    let here = sent(main_of(&runtime));
    assert_eq!(here.len(), 2);
    assert_eq!(here[1].1["faviconPath"], OUTSIDE);
    let main = runtime.state.main_mut().expect("the main screen");
    answer(main, Ok(json!({})));
    read_picture(main, OUTSIDE);
    assert!(main.giving_icon());
    settle(&mut runtime);
    // The path is told to no other machine.
    assert_eq!(tower(&mut runtime, |main| sent(main)).len(), 1);
    let main = runtime.state.main_mut().expect("the main screen");
    let here = take_picture(main);
    answer(main, Ok(json!({})));
    let there = tower(&mut runtime, |main| {
        let told = take_picture(main);
        answer(main, Err(refusal("The disk is full.")));
        told
    });
    for (told, project) in [(here, id.clone()), (there, format!("tower-{id}"))] {
        assert_eq!(told["projectId"], project);
        assert_eq!(told["faviconUpload"], "pending-1");
        assert_eq!(told["projectIcon"], Value::Null);
        assert_eq!(told.get("faviconPath"), None);
    }
    settle(&mut runtime);
    let refusals = |runtime: &Runtime<App>| {
        let title = "Failed to update project icon on Tower";
        notices(runtime).iter().filter(|one| one.0 == title).count()
    };
    assert_eq!(refusals(&runtime), 1);
    assert!(!main_of(&runtime).giving_icon());

    // Each has it in a folder of its own.
    let kept = |folder: &str| Some(format!("{folder}/project-icons/{}.png", "0a".repeat(32)));
    let main = runtime.state.main_mut().expect("the main screen");
    change_project(main, &id, |one| one.favicon_path = kept("/srv/desk"));
    settle(&mut runtime);
    assert!(shows(&runtime, "Chosen on Desk only."));
    // Again: only Tower still needs it, and it is named as before.
    let told_here = sent(main_of(&runtime)).len();
    press(&mut runtime, "icon-everywhere");
    let path = kept("/srv/desk").expect("a path");
    read_picture(runtime.state.main_mut().expect("the main screen"), &path);
    settle(&mut runtime);
    tower(&mut runtime, |main| {
        take_picture(main);
        answer(main, Err(refusal("The disk is still full.")));
    });
    settle(&mut runtime);
    assert_eq!(sent(main_of(&runtime)).len(), told_here);
    assert_eq!(refusals(&runtime), 2);
    let other = format!("tower-{id}");
    tower(&mut runtime, |main| {
        change_project(main, &other, |one| {
            one.favicon_path = kept("/home/keeper");
        });
    });
    settle(&mut runtime);
    assert!(shows(&runtime, "Your picture."));
    assert!(runtime.find("icon-everywhere").is_none());
}

/// The button takes the picture from the machine that has it, though another one is shown.
#[test]
fn the_picture_of_one_machine_is_given_to_all() {
    let mut runtime = page();
    let id = project(&runtime);
    let other = format!("tower-{id}");
    tower(&mut runtime, |main| {
        change_project(main, &other, |one| {
            one.favicon_path = Some(OUTSIDE.to_owned());
        });
    });
    // It is shown here too as soon as its own machine has answered with it.
    settle(&mut runtime);
    tower(&mut runtime, read_picture_shown);
    settle(&mut runtime);
    assert!(shows(&runtime, "Chosen on Tower only."));
    press(&mut runtime, "icon-everywhere");
    assert!(sent(main_of(&runtime)).is_empty());
    tower(&mut runtime, |main| {
        assert!(sent(main).is_empty());
        read_picture(main, OUTSIDE);
    });
    settle(&mut runtime);
    let main = runtime.state.main_mut().expect("the main screen");
    assert_eq!(take_picture(main)["projectId"], id);
    let told = tower(&mut runtime, take_picture);
    assert_eq!(told["projectId"], other);
}

/// As [`read_picture`], with one that can be drawn.
fn read_picture_shown(main: &mut Main) {
    const DRAWN: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8">
<rect width="8" height="8" fill="#c02"/></svg>"##;
    let (number, asked) = last_call(main, "assets.createUrl");
    assert_eq!(asked["resource"]["path"], OUTSIDE);
    let answer = Ok(json!({"relativeUrl": "/api/assets/a/v1-mark.svg", "sourcePath": OUTSIDE}));
    main.heard(Event::Answered { number, answer });
    let mut last = actions(main).iter().rev();
    let fetch = last.find_map(|action| match action {
        Action::Fetch { number, decode, .. } => Some((*number, *decode)),
        _ => None,
    });
    let (number, decode) = fetch.expect("the picture is fetched");
    let file = Ok(File {
        decoded: decode(DRAWN),
        bytes: Arc::from(DRAWN),
    });
    main.heard(Event::Fetched { number, file });
}

/// While one machine is away, or cannot keep a picture, no machine is changed.
#[test]
fn a_picture_goes_to_none_while_one_machine_cannot_take_it() {
    let mut runtime = page();
    leave(&mut runtime);
    choose_file(&mut runtime, OUTSIDE);
    tower(&mut runtime, |main| {
        main.view.connection = Connection::Connected { failures: 0 };
        let mut config = main.server_config().value().clone();
        config["environment"]["capabilities"]["projectIconUploads"] = json!(false);
        main.set_config(&config);
    });
    settle(&mut runtime);
    choose_file(&mut runtime, OUTSIDE);
    let old = "Tower cannot keep a picture from outside the project. Update it and try again.";
    let said = notices(&runtime);
    for why in ["Connect Tower and try again.", old] {
        let one = (
            "Failed to update project icon".to_owned(),
            Some(why.to_owned()),
        );
        assert!(said.contains(&one), "{said:?}");
    }
    assert!(sent(main_of(&runtime)).is_empty());
    assert!(tower(&mut runtime, |main| sent(main)).is_empty());
}

#[test]
fn a_machine_that_is_away_keeps_the_icon_and_the_archive_from_all() {
    let mut runtime = page();
    leave(&mut runtime);
    choose(&mut runtime, "🚀");
    press(&mut runtime, "archive-project");
    assert!(sent(main_of(&runtime)).is_empty());
    assert!(tower(&mut runtime, |main| sent(main)).is_empty());
    let why = Some("Connect Tower and try again.".to_owned());
    let said = notices(&runtime);
    for title in ["Failed to update project icon", "Failed to archive project"] {
        assert!(said.contains(&(title.to_owned(), why.clone())), "{said:?}");
    }
    // Neither is held back for later.
    tower(&mut runtime, |main| {
        main.view.connection = Connection::Connected { failures: 0 };
    });
    settle(&mut runtime);
    assert!(sent(main_of(&runtime)).is_empty());
    assert!(tower(&mut runtime, |main| sent(main)).is_empty());
}

#[test]
fn a_project_is_archived_on_every_machine_and_taken_back_the_same_way() {
    let mut runtime = page();
    let id = project(&runtime);
    let other = format!("tower-{id}");
    let last = |sent: Vec<(u64, Value)>| sent.last().expect("a change").1.clone();
    press(&mut runtime, "archive-project");
    let there = last(tower(&mut runtime, |main| sent(main)));
    assert_eq!(last(sent(main_of(&runtime)))["archived"], true);
    assert_eq!(there["archived"], true);
    assert_eq!(there["type"], "project.update");
    assert_eq!(there["projectId"], other);

    let main = runtime.state.main_mut().expect("the main screen");
    answer(main, Ok(json!({})));
    change_project(main, &id, |one| one.archived = true);
    tower(&mut runtime, |main| {
        answer(main, Ok(json!({})));
        change_project(main, &other, |one| one.archived = true);
    });
    settle(&mut runtime);
    assert!(shows(&runtime, "Hidden from project pickers."));
    assert!(runtime.find("unarchive-project").is_none());
    press(&mut runtime, "archive-project");
    assert_eq!(last(sent(main_of(&runtime)))["archived"], false);
    let there = last(tower(&mut runtime, |main| sent(main)));
    assert_eq!(there["archived"], false);

    // One refuses: it is named, and both ways are there.
    let main = runtime.state.main_mut().expect("the main screen");
    answer(main, Ok(json!({})));
    change_project(main, &id, |one| one.archived = false);
    tower(&mut runtime, |main| {
        answer(main, Err(refusal("The list is read only.")));
    });
    settle(&mut runtime);
    let title = "Failed to unarchive project on Tower";
    assert_eq!(notices(&runtime)[0].0, title);
    assert!(shows(&runtime, "Archived on Tower only."));
    press(&mut runtime, "unarchive-project");
    assert_eq!(tower(&mut runtime, |main| sent(main)).len(), 3);
    let there = last(tower(&mut runtime, |main| sent(main)));
    assert_eq!(there["archived"], false);
}

/// A second clone is one project with the first in the lists: the row names it by its folder, and
/// says which of them is archived.
#[test]
fn another_clone_is_named_before_it_is_archived_too() {
    let mut runtime = page();
    let id = project(&runtime);
    let main = runtime.state.main_mut().expect("the main screen");
    let shell = Arc::make_mut(&mut main.view.shell);
    let own = shell.projects.iter().find(|one| one.id == id);
    let mut old = (**own.expect("the project")).clone();
    old.id = "old".to_owned();
    old.workspace_root = "/home/keeper/old".to_owned();
    old.archived = true;
    let name = format!("“{}” (/home/keeper/old) on Desk", old.title);
    shell.projects.push(Arc::new(old));
    settle(&mut runtime);
    assert!(shows(&runtime, &format!("Goes along: {name}.")));
    assert!(shows(&runtime, &format!("Archived: {name}.")));
    press(&mut runtime, "archive-project");
    let here = sent(main_of(&runtime)).into_iter();
    let mut here: Vec<Value> = here.map(|(_, one)| one["projectId"].clone()).collect();
    here.sort_by_key(Value::to_string);
    let mut both = [json!(id), json!("old")];
    both.sort_by_key(Value::to_string);
    assert_eq!(here, both);
    assert_eq!(tower(&mut runtime, |main| sent(main)).len(), 1);
}

/// What came after the row was drawn was not named there.
#[test]
fn a_copy_that_was_not_named_is_not_archived() {
    let mut runtime = page();
    let id = project(&runtime);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.archive_project(&id, true, Vec::new());
    });
    settle(&mut runtime);
    assert_eq!(sent(main_of(&runtime)).len(), 1);
    assert!(tower(&mut runtime, |main| sent(main)).is_empty());
}

/// The project was added through a link, and the dialog gives the real place.
#[cfg(unix)]
#[test]
fn a_picture_in_the_folder_is_found_through_a_link() {
    let home = tempfile::tempdir().expect("a folder");
    let real = home.path().join("real");
    std::fs::create_dir(&real).expect("the project");
    std::fs::write(real.join("mark.png"), b"").expect("the picture");
    let link = home.path().join("link");
    std::os::unix::fs::symlink(&real, &link).expect("the link");
    let mut runtime = page();
    let id = project(&runtime);
    let main = runtime.state.main_mut().expect("the main screen");
    change_project(main, &id, |one| {
        one.workspace_root = link.to_str().expect("a path").to_owned();
    });
    settle(&mut runtime);
    choose_file(
        &mut runtime,
        real.join("mark.png").to_str().expect("a path"),
    );
    assert_eq!(sent(main_of(&runtime))[0].1["faviconPath"], "mark.png");
}

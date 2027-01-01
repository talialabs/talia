//! Setting up a project, the settings page "Projects".

use std::cell::Cell;
use std::sync::Arc;

use rune::{Env, Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::app::settings::Page;
use talia_native::{host_with, scenes};
use talia_native_client::connection::State as Connection;
use talia_native_client::settings::defaults;
use talia_native_client::shell::Access;
use talia_native_client::{Action, Event, NOT_REACHED, Refusal, Store};
use talia_native_testing::{Home, PROJECT, Server};

use crate::machines::open;
use crate::one_list::{pair_both, serve};
use crate::pulls::says;
use crate::server::until;
use crate::window::{actions, main_of};
use crate::{FRAME, enter, settle};

/// The last request of this method, with its number.
fn asked(runtime: &Runtime<App>, method: &str) -> (u64, Value) {
    let found = actions(runtime)
        .iter()
        .rev()
        .find_map(|action| match action {
            Action::Call { number, call } if call.method == method => {
                Some((*number, call.payload.clone()))
            }
            _ => None,
        });
    found.unwrap_or_else(|| panic!("no {method} was asked"))
}

fn entry(payload: &Value) -> &Value {
    &payload["patch"]["projectSettingsOverrides"]["p1"]
}

/// Tall enough for the whole of a project's page.
const TALL: (f32, f32) = (1360.0, 2000.0);

thread_local! {
    static LATER: Cell<i64> = const { Cell::new(0) };
}

/// Time goes by: what has just come has stood long enough to be pressed.
fn wait() {
    LATER.set(LATER.get() + 600);
}

pub fn page_of_p1() -> Runtime<App> {
    let folder = crate::scene_folder();
    let host = host_with(Store::new(folder), || scenes::NOW + LATER.get());
    let mut runtime = host.headless_runtime(TALL, Env::new(false, 1.0));
    let (_, fill) = { scenes::ALL.iter() }
        .find(|(scene, _)| *scene == "projects")
        .expect("a scene");
    fill(&mut runtime.state);
    settle(&mut runtime);
    runtime.click("open-project-p1");
    settle(&mut runtime);
    runtime
}

#[test]
fn a_project_of_the_list_opens_and_keeps_its_own_model() {
    let mut runtime = page_of_p1();
    // The project sets the workspace and the model, and nothing else.
    assert!(runtime.find("inherit-defaultModelSelection").is_some());
    assert!(runtime.find("inherit-defaultThreadEnvMode").is_some());
    assert!(runtime.find("inherit-defaultRuntimeMode").is_none());

    runtime.click("project-model-trigger");
    settle(&mut runtime);
    crate::setting_models::take_model(&mut runtime, "claudeAgent", "claude-sonnet-5-5");
    settle(&mut runtime);
    let (_, payload) = asked(&runtime, "server.updateSettings");
    assert_eq!(
        entry(&payload)["defaultModelSelection"]["model"],
        "claude-sonnet-5-5"
    );
    // The rest of the project's settings goes with it: the server replaces them whole.
    assert_eq!(entry(&payload)["defaultThreadEnvMode"], "worktree");

    runtime.click("inherit-defaultModelSelection");
    settle(&mut runtime);
    let (_, payload) = asked(&runtime, "server.updateSettings");
    assert_eq!(
        entry(&payload),
        &json!({"defaultThreadEnvMode": "worktree"})
    );
    assert!(runtime.find("inherit-defaultModelSelection").is_none());

    // The last of them: the project's entry goes.
    runtime.click("inherit-defaultThreadEnvMode");
    settle(&mut runtime);
    let (_, payload) = asked(&runtime, "server.updateSettings");
    assert_eq!(entry(&payload), &Value::Null);
}

#[test]
fn changes_that_are_not_answered_yet_keep_each_other() {
    let mut runtime = page_of_p1();
    runtime.click("project-access-trigger");
    settle(&mut runtime);
    runtime.click("project-access-option-auto");
    settle(&mut runtime);
    let (first, _) = asked(&runtime, "server.updateSettings");
    runtime.click("defaultAutoPull");
    settle(&mut runtime);
    let (second, payload) = asked(&runtime, "server.updateSettings");
    assert_ne!(first, second);
    assert_eq!(entry(&payload)["defaultRuntimeMode"], "auto");
    assert_eq!(entry(&payload)["defaultAutoPull"], true);
    assert_eq!(entry(&payload)["defaultThreadEnvMode"], "worktree");

    // Another page that sets something for this project builds on the same entry.
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_settings(Page::Threads);
    main.set_settings_scope(Some("p1".to_owned()));
    main.change_scoped("responseStreamingMode", json!("turn"));
    settle(&mut runtime);
    let (second, payload) = asked(&runtime, "server.updateSettings");
    assert_eq!(entry(&payload)["defaultRuntimeMode"], "auto");
    assert_eq!(entry(&payload)["defaultAutoPull"], true);
    assert_eq!(entry(&payload)["responseStreamingMode"], "turn");
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_settings(Page::Projects);
    settle(&mut runtime);

    // A refusal of the last one shows what the server still has.
    let main = runtime.state.main_mut().expect("the main screen");
    main.heard(Event::Answered {
        number: second,
        answer: Err(talia_native_client::Refusal {
            tag: "ServerSettingsError".to_owned(),
            text: "The settings file is read only.".to_owned(),
        }),
    });
    settle(&mut runtime);
    assert!(runtime.find("inherit-defaultAutoPull").is_none());
}

#[test]
fn a_name_is_saved_when_it_is_left_and_by_escape() {
    let mut runtime = page_of_p1();
    runtime.click("project-name");
    settle(&mut runtime);
    enter_words(&mut runtime, " two");
    runtime.click("projects-back");
    settle(&mut runtime);
    let (_, payload) = asked(&runtime, "projects.mutate");
    assert_eq!(payload["title"], "Lighthouse two");
    assert!(runtime.find("open-project-p2").is_some());

    // Neither another project's page nor the end of the settings drops a written name, and a
    // dialog does not go along to them.
    let (before, _) = asked(&runtime, "projects.mutate");
    runtime.click("open-project-p2");
    settle(&mut runtime);
    runtime.click("project-name");
    settle(&mut runtime);
    enter_words(&mut runtime, " three");
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_add_folder();
    main.close_settings();
    assert!(main.adding_folder().is_none());
    settle(&mut runtime);
    let (number, payload) = asked(&runtime, "projects.mutate");
    assert_ne!(number, before);
    assert_eq!(payload["projectId"], "p2");
    assert!(
        payload["title"]
            .as_str()
            .is_some_and(|title| title.ends_with(" three"))
    );
}

fn enter_words(runtime: &mut Runtime<App>, words: &str) {
    for letter in words.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(runtime);
}

fn not_asked(runtime: &Runtime<App>, method: &str) -> bool {
    let mut all = actions(runtime).iter();
    !all.any(|one| matches!(one, Action::Call { call, .. } if call.method == method))
}

fn answer(runtime: &mut Runtime<App>, number: u64, answer: Value) {
    let main = runtime.state.main_mut().expect("the main screen");
    main.heard(Event::Answered {
        number,
        answer: Ok(answer),
    });
    settle(runtime);
}

/// The server's list says that the first project is archived, or not.
fn put_away(runtime: &mut Runtime<App>, archived: bool) {
    let main = runtime.state.main_mut().expect("the main screen");
    let shell = Arc::make_mut(&mut main.view.shell);
    Arc::make_mut(&mut shell.projects[0]).archived = archived;
    settle(runtime);
}

fn offered(runtime: &Runtime<App>, project: &str) -> bool {
    let all = main_of(runtime).pickable_projects();
    all.iter().any(|one| one.id == project)
}

#[test]
fn a_project_is_pinned_archived_and_brought_back() {
    let mut runtime = page_of_p1();
    runtime.click("pin-project");
    settle(&mut runtime);
    let (first, payload) = asked(&runtime, "projects.mutate");
    assert_eq!(payload["type"], "project.update");
    assert_eq!(payload["projectId"], "p1");
    assert_eq!(payload["pinned"], true);
    assert!(payload.get("archived").is_none());
    // Nothing else is sent while the pin is not answered.
    runtime.click("archive-project");
    settle(&mut runtime);
    assert_eq!(asked(&runtime, "projects.mutate").0, first);
    answer(&mut runtime, first, json!({}));

    runtime.click("archive-project");
    settle(&mut runtime);
    let (second, payload) = asked(&runtime, "projects.mutate");
    assert_eq!(payload["archived"], true);
    assert!(payload.get("pinned").is_none());
    answer(&mut runtime, second, json!({}));
    assert!(offered(&runtime, "p1"));
    put_away(&mut runtime, true);
    assert!(!offered(&runtime, "p1"), "no picker offers it");

    runtime.click("archive-project");
    settle(&mut runtime);
    let (third, payload) = asked(&runtime, "projects.mutate");
    assert_eq!(payload["archived"], false);
    let main = runtime.state.main_mut().expect("the main screen");
    main.heard(Event::Answered {
        number: third,
        answer: Err(Refusal {
            tag: "ProjectMutationError".to_owned(),
            text: "The list is read only.".to_owned(),
        }),
    });
    settle(&mut runtime);
    assert!(says(&runtime, "Failed to unarchive project"));
}

#[test]
fn archiving_a_project_keeps_the_keyboard_also_when_it_fails() {
    let mut runtime = page_of_p1();
    press_by_key(&mut runtime, "archive-project");
    let (first, _) = asked(&runtime, "projects.mutate");
    assert_eq!(at(&runtime).as_deref(), Some("archive-project"));
    // Not twice while the server has not answered.
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    assert_eq!(asked(&runtime, "projects.mutate").0, first);
    let main = runtime.state.main_mut().expect("the main screen");
    main.heard(Event::Answered {
        number: first,
        answer: Err(Refusal {
            tag: "ProjectMutationError".to_owned(),
            text: "The list is read only.".to_owned(),
        }),
    });
    settle(&mut runtime);
    assert_eq!(at(&runtime).as_deref(), Some("archive-project"));
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    let (second, payload) = asked(&runtime, "projects.mutate");
    assert_ne!(second, first);
    assert_eq!(payload["archived"], true);
}

/// The actions of the list that the last save of p1 sends, its number, and the whole entry.
fn saved_actions(runtime: &Runtime<App>) -> (u64, Value, Value) {
    let (number, payload) = asked(runtime, "server.updateSettings");
    let entry = entry(&payload).clone();
    (number, entry["defaultProjectScripts"].clone(), entry)
}

fn took(runtime: &mut Runtime<App>, number: u64, entry: Value) {
    let settings = json!({"projectSettingsOverrides": {"p1": entry}});
    answer(runtime, number, settings);
}

#[test]
fn an_action_is_added_changed_and_deleted_on_the_page() {
    let mut runtime = page_of_p1();
    assert!(runtime.find("page-action-0").is_none());
    assert!(runtime.find("inherit-defaultProjectScripts").is_none());
    runtime.click("add-page-action");
    settle(&mut runtime);
    enter_words(&mut runtime, "Build");
    runtime.click("action-command");
    settle(&mut runtime);
    enter_words(&mut runtime, "make all");
    runtime.click("save-action");
    settle(&mut runtime);
    let (number, list, entry) = saved_actions(&runtime);
    assert_eq!(list[0]["name"], "Build");
    assert_eq!(list[0]["command"], "make all");
    // What the project set already goes with it.
    assert_eq!(entry["defaultThreadEnvMode"], "worktree");
    took(&mut runtime, number, entry);
    assert!(runtime.find("action-form").is_none());
    assert!(runtime.find("page-action-0").is_some());
    assert!(runtime.find("inherit-defaultProjectScripts").is_some());

    // Escape leaves the form, and only the form.
    runtime.click("edit-page-action-0");
    settle(&mut runtime);
    runtime.click("action-icon");
    settle(&mut runtime);
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert!(runtime.find("action-icon-test").is_none());
    assert!(runtime.find("action-form").is_some());
    assert_eq!(at(&runtime).as_deref(), Some("action-icon"));
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert!(runtime.find("action-form").is_none());
    assert!(runtime.find("add-page-action").is_some());
    assert_eq!(at(&runtime).as_deref(), Some("edit-page-action-0"));

    runtime.click("edit-page-action-0");
    settle(&mut runtime);
    runtime.click("delete-action");
    runtime.frame(1.0);
    runtime.click("confirm-delete-action");
    settle(&mut runtime);
    let (number, list, entry) = saved_actions(&runtime);
    assert_eq!(list, json!([]));
    took(&mut runtime, number, entry);
    assert!(runtime.find("page-action-0").is_none());
}

#[test]
fn a_written_action_of_the_page_stays_when_another_form_is_asked_for() {
    let mut runtime = page_of_p1();
    let typed = |runtime: &Runtime<App>| {
        let main = runtime.state.main().expect("the main screen");
        main.page_form().map(|form| form.name.text.clone())
    };
    runtime.click("add-page-action");
    settle(&mut runtime);
    enter_words(&mut runtime, "Build");
    runtime.click("action-command");
    settle(&mut runtime);
    enter_words(&mut runtime, "make all");
    runtime.click("save-action");
    settle(&mut runtime);
    let (number, _, entry) = saved_actions(&runtime);
    took(&mut runtime, number, entry);

    runtime.click("add-page-action");
    settle(&mut runtime);
    enter_words(&mut runtime, "Deploy");
    runtime.click("add-page-action");
    settle(&mut runtime);
    assert_eq!(typed(&runtime).as_deref(), Some("Deploy"));
    runtime.click("edit-page-action-0");
    settle(&mut runtime);
    assert_eq!(typed(&runtime).as_deref(), Some("Deploy"));
}

#[test]
fn what_the_folders_file_offers_is_imported_on_the_page() {
    let mut runtime = page_of_p1();
    assert!(runtime.find("import-scripts").is_none());
    let file = r#"{"scripts": [{"name": "Dev", "command": "npm run dev"}]}"#;
    reply_to(
        &mut runtime,
        "projects.readFile",
        json!({"contents": file, "truncated": false}),
    );
    runtime.click("import-scripts");
    settle(&mut runtime);
    runtime.click("import-action-0");
    settle(&mut runtime);
    let (_, list, _) = saved_actions(&runtime);
    assert_eq!(list[0]["command"], "npm run dev");

    // Read again when the list was opened: a file that cannot be read says so.
    reply_to(
        &mut runtime,
        "projects.readFile",
        json!({"contents": "{", "truncated": false}),
    );
    assert!(runtime.find("import-scripts").is_none());
    assert!(main_of(&runtime).t3_file_invalid());
}

/// What has the keyboard.
fn at(runtime: &Runtime<App>) -> Option<String> {
    let mut all = runtime.elements().into_iter();
    all.find(|one| one.focused).and_then(|one| one.key)
}

/// Return on what has this key.
fn press_by_key(runtime: &mut Runtime<App>, key: &'static str) {
    runtime.update(|_, tx| tx.focus(key, true));
    settle(runtime);
    assert_eq!(at(runtime).as_deref(), Some(key));
    runtime.key(KeyEvent::from(Key::Enter));
    settle(runtime);
}

#[test]
fn saving_an_icon_gives_the_keyboard_back_to_the_button_that_chose_it() {
    let mut runtime = page_of_p1();
    press_by_key(&mut runtime, "choose-icon");
    runtime.click("icon-search");
    settle(&mut runtime);
    enter_words(&mut runtime, "anchor");
    runtime.click("icon-anchor");
    press_by_key(&mut runtime, "icon-save");
    let (number, _) = asked(&runtime, "projects.mutate");
    assert!(runtime.find("icon-save").is_none(), "the picker stayed");
    assert_eq!(at(&runtime).as_deref(), Some("choose-icon"));
    // It opens nothing until the server has answered.
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    assert!(runtime.find("icon-save").is_none());
    answer(&mut runtime, number, json!({}));
    assert_eq!(at(&runtime).as_deref(), Some("choose-icon"));
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    assert!(runtime.find("icon-save").is_some());
}

#[test]
fn an_icon_of_each_kind_is_chosen_in_the_picker() {
    let mut runtime = page_of_p1();
    runtime.click("choose-icon");
    settle(&mut runtime);
    runtime.click("icon-search");
    settle(&mut runtime);
    enter_words(&mut runtime, "anchor");
    runtime.click("icon-anchor");
    runtime.click("color-red");
    runtime.click("icon-save");
    settle(&mut runtime);
    let (number, payload) = asked(&runtime, "projects.mutate");
    assert_eq!(payload["type"], "project.update");
    assert_eq!(payload["projectId"], "p1");
    assert_eq!(payload["faviconPath"], Value::Null);
    assert_eq!(
        payload["projectIcon"],
        json!({"kind": "lucide", "name": "anchor", "color": "red"})
    );
    assert!(runtime.find("icon-save").is_none(), "the picker stayed");
    answer(&mut runtime, number, json!({}));

    // Three letters are one too many, and cannot be saved.
    runtime.click("choose-icon");
    settle(&mut runtime);
    runtime.click("icon-tab-monogram");
    settle(&mut runtime);
    runtime.click("icon-letters");
    settle(&mut runtime);
    enter_words(&mut runtime, "xyz");
    runtime.click("icon-save");
    settle(&mut runtime);
    assert_eq!(asked(&runtime, "projects.mutate").0, number);
    assert!(runtime.find("icon-save").is_some());

    runtime.click("icon-tab-emoji");
    settle(&mut runtime);
    runtime.click("icon-emoji");
    settle(&mut runtime);
    enter_words(&mut runtime, "🚀");
    runtime.click("icon-save");
    settle(&mut runtime);
    let (_, payload) = asked(&runtime, "projects.mutate");
    assert_eq!(
        payload["projectIcon"],
        json!({"kind": "emoji", "emoji": "🚀"})
    );
}

#[test]
fn a_picture_of_the_project_is_chosen_from_what_the_server_finds() {
    let mut runtime = page_of_p1();
    assert!(not_asked(&runtime, "projects.searchEntries"));
    runtime.click("upload-icon");
    settle(&mut runtime);
    let (number, payload) = asked(&runtime, "projects.searchEntries");
    assert_eq!(payload["imageOnly"], true);
    assert_eq!(payload["kind"], "file");
    let found = json!({"entries": [{"path": "art/mark.png", "kind": "file"}]});
    answer(&mut runtime, number, found);
    runtime.click("icon-file-art/mark.png");
    settle(&mut runtime);
    let (_, payload) = asked(&runtime, "projects.mutate");
    assert_eq!(payload["faviconPath"], "art/mark.png");
    assert_eq!(payload["projectIcon"], Value::Null);
    assert!(runtime.find("icon-files-search").is_none());
}

/// Answers the newest request of this method.
fn reply_to(runtime: &mut Runtime<App>, method: &str, with: Value) {
    let (number, _) = asked(runtime, method);
    answer(runtime, number, with);
}

#[test]
fn the_pictures_of_the_drawn_rows_alone_are_asked_for() {
    let mut runtime = page_of_p1();
    runtime.click("upload-icon");
    settle(&mut runtime);
    let entries: Vec<Value> = (0..100)
        .map(|number| json!({"path": format!("art/{number:03}.png"), "kind": "file"}))
        .collect();
    reply_to(
        &mut runtime,
        "projects.searchEntries",
        json!({"entries": entries, "truncated": false}),
    );
    let wanted: Vec<String> = actions(&runtime)
        .iter()
        .filter_map(|action| match action {
            Action::Call { call, .. } if call.method == "assets.createUrl" => {
                let resource = &call.payload["resource"];
                (resource["_tag"] == "draft-workspace-file")
                    .then(|| resource["path"].as_str().map(str::to_owned))
                    .flatten()
            }
            _ => None,
        })
        .collect();
    assert_eq!(wanted.first().map(String::as_str), Some("art/000.png"));
    assert!(wanted.len() < 30, "{}", wanted.len());
}

#[test]
fn a_folder_is_added_from_the_listing_and_taken_out_again() {
    let mut runtime = page_of_p1();
    let had = json!({"folders": [
        {"path": "/srv/lighthouse/lamp", "name": "lamp", "discovered": true, "state": "git"},
        {"path": "/srv/optics", "name": "optics", "state": "missing"},
    ]});
    reply_to(&mut runtime, "workspace.listFolders", had);
    // What is inside the project's folder stays as long as it is on disk.
    assert!(runtime.find("untrack-/srv/lighthouse/lamp").is_none());
    let scanned = json!({"folders": [
        {"path": "/srv/charts", "name": "charts", "source": "code-workspace"},
    ]});
    reply_to(&mut runtime, "workspace.scanFolders", scanned);
    assert!(runtime.find("track-/srv/charts").is_some());

    runtime.click("add-folder");
    settle(&mut runtime);
    let (_, payload) = asked(&runtime, "filesystem.browse");
    let beside = payload["partialPath"]
        .as_str()
        .expect("a folder")
        .to_owned();
    assert!(beside.ends_with('/'), "{beside}");
    let listed = json!({"parentPath": beside, "entries": [
        {"name": "lenses", "fullPath": format!("{beside}lenses")},
    ]});
    reply_to(&mut runtime, "filesystem.browse", listed);
    runtime.click("folder-lenses");
    settle(&mut runtime);
    let (_, payload) = asked(&runtime, "filesystem.browse");
    assert_eq!(payload["partialPath"], format!("{beside}lenses/"));
    let inside = json!({"parentPath": format!("{beside}lenses"), "entries": []});
    reply_to(&mut runtime, "filesystem.browse", inside);
    runtime.click("folder-add");
    settle(&mut runtime);
    let (number, payload) = asked(&runtime, "projects.mutate");
    assert_eq!(payload["projectId"], "p1");
    let added = json!([{"path": format!("{beside}lenses"), "name": "lenses"}]);
    assert_eq!(payload["trackFolders"], added);
    assert!(runtime.find("folder-path").is_none(), "the dialog stayed");
    answer(&mut runtime, number, json!({}));

    reply_to(
        &mut runtime,
        "workspace.listFolders",
        json!({"folders": [
            {"path": "/srv/optics", "name": "optics", "state": "plain"},
        ]}),
    );
    runtime.click("untrack-/srv/optics");
    settle(&mut runtime);
    let (_, payload) = asked(&runtime, "projects.mutate");
    assert_eq!(payload["untrackFolders"], json!(["/srv/optics"]));
}

#[test]
fn a_command_is_approved_as_it_reads_and_the_approval_taken_back() {
    let mut runtime = page_of_p1();
    assert!(runtime.find("approve-create").is_none());
    let commands = |approved| {
        json!({"commands": [
            {"kind": "create", "command": "./lay.sh --all", "approved": approved},
        ]})
    };
    reply_to(&mut runtime, "workspace.layoutCommands", commands(false));
    // A press on what has only just come is not one on what was read.
    runtime.click("approve-create");
    settle(&mut runtime);
    assert!(not_asked(&runtime, "workspace.approveLayoutCommands"));
    wait();
    runtime.click("approve-create");
    settle(&mut runtime);
    let (number, payload) = asked(&runtime, "workspace.approveLayoutCommands");
    assert_eq!(payload["projectId"], "p1");
    assert_eq!(
        payload["approvals"],
        json!([{"kind": "create", "command": "./lay.sh --all"}])
    );
    answer(&mut runtime, number, commands(true));
    // The button is another one now: the second press of a double click does not take back.
    runtime.click("approve-create");
    settle(&mut runtime);
    assert_eq!(asked(&runtime, "workspace.approveLayoutCommands").0, number);
    wait();
    runtime.click("approve-create");
    settle(&mut runtime);
    let (revoke, payload) = asked(&runtime, "workspace.approveLayoutCommands");
    assert_eq!(
        payload["approvals"],
        json!([{"kind": "create", "command": null}])
    );

    // No answer: it may have been done, so the server is asked what holds.
    let (read, _) = asked(&runtime, "workspace.layoutCommands");
    let main = runtime.state.main_mut().expect("the main screen");
    main.heard(Event::Answered {
        number: revoke,
        answer: Err(Refusal {
            tag: NOT_REACHED.to_owned(),
            text: "The server did not answer.".to_owned(),
        }),
    });
    settle(&mut runtime);
    let (again, _) = asked(&runtime, "workspace.layoutCommands");
    assert_ne!(again, read);
    answer(&mut runtime, again, commands(false));
    wait();
    runtime.click("approve-create");
    settle(&mut runtime);
    let (_, payload) = asked(&runtime, "workspace.approveLayoutCommands");
    assert_eq!(payload["approvals"][0]["command"], "./lay.sh --all");
}

/// The press lands on the button as it was drawn: a command that has changed since is not
/// approved by it.
#[test]
fn a_command_that_changed_under_the_press_is_not_approved() {
    let mut runtime = page_of_p1();
    let commands =
        |text| json!({"commands": [{"kind": "create", "command": text, "approved": false}]});
    reply_to(
        &mut runtime,
        "workspace.layoutCommands",
        commands("./lay.sh"),
    );
    wait();
    runtime.click("approve-create");
    settle(&mut runtime);
    let (number, _) = asked(&runtime, "workspace.approveLayoutCommands");
    let main = runtime.state.main_mut().expect("the main screen");
    main.heard(Event::Answered {
        number,
        answer: Err(Refusal {
            tag: NOT_REACHED.to_owned(),
            text: "The server did not answer.".to_owned(),
        }),
    });
    settle(&mut runtime);
    // It is read again, a while later, and the text is another one: a press that was on its
    // way to the old one does nothing.
    let (read, _) = asked(&runtime, "workspace.layoutCommands");
    wait();
    settle(&mut runtime);
    let main = runtime.state.main_mut().expect("the main screen");
    main.heard(Event::Answered {
        number: read,
        answer: Ok(commands("./lay.sh --wipe")),
    });
    runtime.click("approve-create");
    settle(&mut runtime);
    assert_eq!(asked(&runtime, "workspace.approveLayoutCommands").0, number);
    // Read, it is approved as it now reads.
    wait();
    runtime.click("approve-create");
    settle(&mut runtime);
    let (_, payload) = asked(&runtime, "workspace.approveLayoutCommands");
    assert_eq!(payload["approvals"][0]["command"], "./lay.sh --wipe");
}

/// A read that failed is asked for again, and a new connection reads the open page anew, where
/// an approval given elsewhere then shows.
#[test]
fn the_commands_are_read_again_after_a_failure_and_on_a_new_connection() {
    let mut runtime = page_of_p1();
    let (read, _) = asked(&runtime, "workspace.layoutCommands");
    let main = runtime.state.main_mut().expect("the main screen");
    main.heard(Event::Answered {
        number: read,
        answer: Err(Refusal {
            tag: NOT_REACHED.to_owned(),
            text: "The server did not answer.".to_owned(),
        }),
    });
    settle(&mut runtime);
    runtime.click("retry-commands");
    settle(&mut runtime);
    let (again, _) = asked(&runtime, "workspace.layoutCommands");
    assert_ne!(again, read);
    let commands = |approved| json!({"commands": [{"kind": "create", "command": "./lay.sh", "approved": approved}]});
    answer(&mut runtime, again, commands(false));
    assert!(runtime.find("approve-create").is_some());

    let main = runtime.state.main_mut().expect("the main screen");
    let mut view = main.view.clone();
    view.connection = Connection::Connecting { failures: 1 };
    main.show_at_once(view.clone());
    view.connection = Connection::Connected { failures: 0 };
    main.show_at_once(view);
    settle(&mut runtime);
    let (anew, _) = asked(&runtime, "workspace.layoutCommands");
    assert_ne!(anew, again);
    answer(&mut runtime, anew, commands(true));
    let main = main_of(&runtime);
    assert!(
        main.project_places()
            .commands
            .iter()
            .all(|one| one.approved)
    );
}

/// With two servers the question before a removal says which one the project is on.
#[test]
fn the_question_before_a_removal_names_the_server() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (first, second, own) = (Home::new(), Home::new(), Home::new());
    let (a, link_a) = serve(&tokio, &first, "one", "First thread");
    let (b, link_b) = serve(&tokio, &second, "two", "Second thread");
    let store = Store::in_home(&own.path().join("home"));
    pair_both(&store, &link_a, &link_b);

    let host = host_with(store, talia_native::clock);
    let mut runtime = host.headless_runtime_with_on_ready(TALL, Env::new(false, 1.0));
    runtime.frame(FRAME);
    until(&mut runtime, "both servers' threads", |runtime| {
        open(runtime) == Some("two") && runtime.find("one/card").is_some()
    });
    runtime.click("open-settings");
    runtime.frame(FRAME);
    runtime.click("nav-projects");
    until(&mut runtime, "the project of the list", |runtime| {
        runtime.find(&format!("open-project-{PROJECT}")).is_some()
    });
    runtime.click(&format!("open-project-{PROJECT}"));
    runtime.frame(FRAME);
    runtime.click("remove-project");
    runtime.frame(FRAME);
    let label = main_of(&runtime).environment.clone();
    assert!(!label.is_empty());
    assert!(says(&runtime, &format!("Environment: {label}")));
    drop(runtime);
    tokio.block_on(a.kill());
    tokio.block_on(b.kill());
}

/// What the server keeps, which is what the web app reads.
fn kept(home: &Home) -> Value {
    let settings = home.path().join("base/userdata/settings.json");
    let written = std::fs::read_to_string(settings).unwrap_or_default();
    serde_json::from_str(&written).unwrap_or_default()
}

/// A model and an access set for one project are the server's, and its new thread takes them.
#[test]
fn a_new_thread_takes_what_the_project_was_set_to() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let (server, link) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        let commands = r#"{"worktreeLayout": {"create": "./lay.sh"}}"#;
        std::fs::write(home.path().join("project/t3.json"), commands).expect("t3.json");
        std::fs::create_dir(home.path().join("optics")).expect("a folder");
        let link = server.new_pairing_url(&session).await;
        (server, link)
    });
    let store = Store::in_home(&home.path().join("home"));
    let host = host_with(store, talia_native::clock);
    let mut runtime = host.headless_runtime_with_on_ready(TALL, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(&mut runtime, "two models and the project", |runtime| {
        let Some(main) = runtime.state.main() else {
            return false;
        };
        let config = main.server_config();
        let catalog = config.catalog();
        let claude = catalog.provider("claudeAgent");
        !main.view.shell.projects.is_empty()
            && defaults(config).effective.is_some()
            && claude.is_some_and(|one| one.models.len() > 1)
    });
    // A model the server would not pick by itself.
    let other = {
        let config = main_of(&runtime).server_config();
        let picked = defaults(config).effective.expect("a model").model;
        let catalog = config.catalog();
        let claude = catalog.provider("claudeAgent").expect("claude");
        let mut models = claude.models.iter().map(|model| model.slug.clone());
        models.find(|slug| *slug != picked).expect("a second model")
    };

    runtime.click("open-settings");
    runtime.frame(FRAME);
    runtime.click("nav-projects");
    runtime.frame(FRAME);
    runtime.click(&format!("open-project-{PROJECT}"));
    runtime.frame(FRAME);
    runtime.click("project-model-trigger");
    runtime.frame(FRAME);
    crate::setting_models::take_model(&mut runtime, "claudeAgent", &other);
    until(&mut runtime, "the project's model", |_| {
        kept(&home)["projectSettingsOverrides"][PROJECT]["defaultModelSelection"]["model"]
            == json!(other)
    });
    runtime.click("project-access-trigger");
    runtime.frame(FRAME);
    runtime.click("project-access-option-approval-required");
    until(&mut runtime, "the project's access", |_| {
        let own = &kept(&home)["projectSettingsOverrides"][PROJECT];
        own["defaultRuntimeMode"] == json!("approval-required")
            && own["defaultModelSelection"]["model"] == json!(other)
    });
    // The server's own default is not touched.
    assert_ne!(kept(&home)["defaultModelSelection"]["model"], json!(other));

    // An icon chosen here is the project's for every app.
    runtime.click("choose-icon");
    runtime.frame(FRAME);
    runtime.click("icon-tab-emoji");
    runtime.frame(FRAME);
    runtime.click("icon-emoji");
    runtime.frame(FRAME);
    enter_words(&mut runtime, "🚀");
    runtime.click("icon-save");
    until(&mut runtime, "the project's icon", |runtime| {
        let mut projects = main_of(runtime).view.shell.projects.iter();
        let chosen = projects.find(|one| one.id == PROJECT);
        let icon = chosen.and_then(|one| one.project_icon.clone());
        icon == Some(json!({"kind": "emoji", "emoji": "🚀"}))
    });

    // A folder added here is the project's, and its command runs only once approved.
    until(&mut runtime, "the project's folders", |runtime| {
        runtime.find("add-folder").is_some() && runtime.find("approve-create").is_some()
    });
    runtime.click("add-folder");
    until(&mut runtime, "the folder beside the project", |runtime| {
        runtime.find("folder-optics").is_some()
    });
    runtime.click("folder-optics");
    until(&mut runtime, "a folder to add", |runtime| {
        let main = main_of(runtime);
        main.adding_folder()
            .is_some_and(|one| one.shown().is_some())
    });
    runtime.click("folder-add");
    until(&mut runtime, "the folder in the list", |runtime| {
        let places = main_of(runtime).project_places();
        let mut tracked = places.tracked.iter().flatten();
        tracked.any(|one| one.name == "optics")
    });
    // A press counts only once the command has stood there to be read, and the row moves while the
    // list of folders grows: pressed again, as a person would, until it is approved.
    let approved = |runtime: &Runtime<App>| {
        let places = main_of(runtime).project_places();
        places.commands.iter().any(|one| one.approved)
    };
    for _ in 0..20 {
        if approved(&runtime) {
            break;
        }
        if !main_of(&runtime).project_places().approving {
            runtime.click("approve-create");
        }
        for _ in 0..40 {
            runtime.frame(FRAME);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }
    until(&mut runtime, "the approval", approved);

    runtime.click("close-settings");
    until(&mut runtime, "a new thread", |runtime| {
        runtime.find("new-thread").is_some()
    });
    runtime.click("new-thread");
    crate::take_the_current(&mut runtime);
    until(&mut runtime, "its model and access", |runtime| {
        let main = main_of(runtime);
        main.selection()
            .is_some_and(|selection| selection.model == other)
            && main
                .thread_row()
                .is_some_and(|row| row.access == Access::Supervised)
    });
    drop(runtime);
    tokio.block_on(server.kill());
}

/// A scene of three machines, in a window tall enough for a project's page.
fn of_three(name: &str) -> Runtime<App> {
    crate::scene_with(crate::scene_folder(), name, TALL, || scenes::NOW)
}

/// What a screen reader says of the rows of the list, in their order.
fn rows(runtime: &Runtime<App>) -> Vec<String> {
    let rows = runtime.elements().into_iter();
    rows.filter(|one| one.role == "button" && one.path.contains("open-project-"))
        .filter_map(|one| one.label)
        .collect()
}

/// One repository on three machines is one project of the list. Two projects of one name are two,
/// and say their machines.
#[test]
fn the_list_has_one_row_for_the_copies_of_a_repository() {
    let runtime = of_three("projects-machines");
    assert_eq!(
        rows(&runtime),
        [
            "Open Buoys settings",
            "Open Harbour settings",
            "Open Harbour settings on Tower",
            "Open Lighthouse settings",
            "Open Notes settings",
            "Open Tide gauge settings on Quay",
        ]
    );
    for place in [
        "Archived · /work/buoys",
        "Desk · /work/harbour",
        "Tower · /srv/harbour",
        "/work/lighthouse",
        "/work/notes",
        "/home/keeper/tide",
    ] {
        assert!(says(&runtime, place), "{place}");
    }
    assert!(!says(&runtime, "/srv/lighthouse"));
}

/// A row opens the shown machine's copy, whose page leads to the others, one that is away too. A
/// name that is written is sent before, as when the page is left in any other way.
#[test]
fn the_other_copies_are_reached_from_the_page_of_one() {
    let mut runtime = of_three("projects-machines");
    let connect = |runtime: &mut Runtime<App>, connection: Connection| {
        let quay = runtime.state.scripted_aside("env-quay").expect("the quay");
        quay.view.connection = connection;
        settle(runtime);
    };
    // No machine takes a name while one that has the project is away.
    connect(&mut runtime, Connection::Connected { failures: 0 });
    runtime.click("open-project-desk-light");
    settle(&mut runtime);
    let shown = |runtime: &Runtime<App>| {
        let main = main_of(runtime);
        let about = main.settings_about().map(str::to_owned);
        let (_, project) = { about.as_deref() }
            .map_or(Some(main), |id| runtime.state.machines.parked(id))
            .and_then(|main| main.project_page())
            .expect("the page");
        (about, project.id.clone())
    };
    assert_eq!(shown(&runtime), (None, "desk-light".to_owned()));
    assert!(runtime.find("checkout-open-env-desk:desk-light").is_none());
    runtime.click("project-name");
    settle(&mut runtime);
    enter_words(&mut runtime, " two");
    runtime.click("checkout-open-env-tower:tower-light");
    settle(&mut runtime);
    let (_, payload) = asked(&runtime, "projects.mutate");
    assert_eq!(payload["title"], "Lighthouse two");
    let tower = Some("env-tower".to_owned());
    assert_eq!(shown(&runtime), (tower, "tower-light".to_owned()));
    connect(&mut runtime, Connection::Connecting { failures: 1 });
    runtime.click("checkout-open-env-quay:quay-light");
    settle(&mut runtime);
    let quay = Some("env-quay".to_owned());
    assert_eq!(shown(&runtime), (quay, "quay-light".to_owned()));
    runtime.click("checkout-open-env-desk:desk-light");
    settle(&mut runtime);
    assert_eq!(shown(&runtime), (None, "desk-light".to_owned()));
    runtime.click("projects-back");
    settle(&mut runtime);
    assert!(runtime.find("open-project-desk-light").is_some());
}

/// While the shown machine is away, a copy that can be changed opens.
#[test]
fn a_row_opens_a_copy_whose_machine_is_there() {
    let mut runtime = of_three("projects-machines");
    let main = runtime.state.main_mut().expect("the main screen");
    let mut view = main.view.clone();
    view.connection = Connection::Connecting { failures: 1 };
    main.show_at_once(view);
    settle(&mut runtime);
    assert!(says(&runtime, "/srv/lighthouse"));
    runtime.click("open-project-env-tower:tower-light");
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).settings_about(), Some("env-tower"));
    assert!(runtime.find("project-name").is_some());
}

/// Two projects at one folder of one machine are one row, and each still has its page.
#[test]
fn a_second_project_at_the_same_folder_is_reached_from_the_first() {
    let mut runtime = of_three("projects-machines");
    let main = runtime.state.main_mut().expect("the main screen");
    let mut view = main.view.clone();
    let shell = Arc::make_mut(&mut view.shell);
    let mut second = (*shell.projects[0]).clone();
    second.id = "desk-second".to_owned();
    shell.projects.push(Arc::new(second));
    main.show_at_once(view);
    settle(&mut runtime);
    let all = ["desk-light", "desk-second"];
    let there = |key: &str| runtime.find(&format!("open-project-{key}")).is_some();
    let listed: Vec<&str> = all.into_iter().filter(|key| there(key)).collect();
    let [first] = listed[..] else {
        panic!("one row, not {listed:?}");
    };
    let other = all.into_iter().find(|key| *key != first).expect("two");
    runtime.click(&format!("open-project-{first}"));
    settle(&mut runtime);
    runtime.click(&format!("checkout-open-env-desk:{other}"));
    settle(&mut runtime);
    let (_, project) = main_of(&runtime).project_page().expect("the page");
    assert_eq!(project.id, other);
}

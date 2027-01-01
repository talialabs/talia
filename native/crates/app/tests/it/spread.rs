//! New threads spread by load: two made-up machines with the same projects.

use std::sync::Arc;

use rune::{Key, KeyEvent, Mods, Runtime};
use serde_json::{Value, json};
use talia_native::app::right::Surface;
use talia_native::app::tidy::show_servers;
use talia_native::app::{App, Main, Server};
use talia_native::scenes;
use talia_native_client::Action;
use talia_native_client::client::Event;
use talia_native_client::connection::State as Connection;
use talia_native_client::send::Picture;
use talia_native_client::tabs::{Direction, Tab};

use crate::attached_words::told;
use crate::keyboard::{letter, primary};
use crate::one_list::shift;
use crate::{scene, scene_in, settle};

const RESOURCES: &str = "server.getHostResources";
const PERSIST: &str = "assets.persistChatAttachments";
const LAUNCH: &str = "orchestration.launchThread";

fn main_of<'a>(app: &'a mut App, machine: &str) -> &'a mut talia_native::app::Main {
    app.screen_of_mut(machine).expect("the machine")
}

/// Which machine is on the screen.
fn shown(runtime: &Runtime<App>) -> &str {
    let main = runtime.state.main().expect("the main screen");
    &main.environment
}

fn poll(runtime: &mut Runtime<App>) {
    runtime.update(|app, tx| {
        talia_native::app::poll(app, 0.0, tx);
    });
    settle(runtime);
}

/// How many questions of this kind the machine's screen has sent.
fn asked(runtime: &mut Runtime<App>, machine: &str, method: &str) -> Vec<(u64, Value)> {
    let main = main_of(&mut runtime.state, machine);
    let Server::Scripted(actions) = &main.server else {
        panic!("a scene has no server");
    };
    let sent = actions.iter().filter_map(|action| match action {
        Action::Call { number, call } if call.method == method => {
            Some((*number, call.payload.clone()))
        }
        _ => None,
    });
    sent.collect()
}

fn answer(runtime: &mut Runtime<App>, machine: &str, method: &str, value: Value) {
    let (number, _) = asked(runtime, machine, method).pop().expect(method);
    let machine = machine.to_owned();
    runtime.update(move |app, _| {
        main_of(app, &machine).heard(Event::Answered {
            number,
            answer: Ok(value),
        });
    });
}

/// A machine of eight cores with this share of them busy.
fn load(busy: f64) -> Value {
    json!({"sampledAt": 1, "cpuUtilization": busy, "cpuCount": 8,
        "availableMemoryBytes": 600, "totalMemoryBytes": 1000})
}

fn loads(runtime: &mut Runtime<App>, desk: f64, tower: f64) {
    answer(runtime, "env-desk", RESOURCES, load(desk));
    answer(runtime, "env-tower", RESOURCES, load(tower));
    poll(runtime);
}

fn refs(runtime: &mut Runtime<App>, machine: &str) {
    let refs = json!({"isRepo": true, "refs": [{"name": "main", "isDefault": true,
        "current": true}]});
    answer(runtime, machine, "vcs.listRefs", refs);
    poll(runtime);
}

/// The project's own worktree commands are read before a start; it has none.
fn no_commands(runtime: &mut Runtime<App>, machine: &str) {
    let none = json!({"commands": []});
    answer(runtime, machine, "workspace.layoutCommands", none);
    poll(runtime);
}

fn type_words(runtime: &mut Runtime<App>, words: &str) {
    let words = words.to_owned();
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("the main screen");
        main.draft.replace_text(&words);
    });
}

fn words(runtime: &Runtime<App>) -> String {
    runtime.state.main().expect("main").draft.text.clone()
}

fn said(runtime: &Runtime<App>) -> Vec<String> {
    let main = runtime.state.main().expect("the main screen");
    let said = main.notices_said().into_iter();
    said.map(|(_, title, text)| format!("{title}: {}", text.unwrap_or_default()))
        .collect()
}

fn send(runtime: &mut Runtime<App>) {
    runtime.update(|app, tx| app.main_mut().expect("main").send(tx));
    settle(runtime);
    poll(runtime);
}

fn label(runtime: &Runtime<App>) -> String {
    let facts = runtime.state.spread_facts().expect("a new thread");
    facts.label()
}

#[test]
fn a_new_thread_goes_to_the_machine_with_more_to_spare_with_what_was_written() {
    let mut runtime = scene("spread");
    type_words(&mut runtime, "sound the horn");
    poll(&mut runtime);
    assert_eq!(label(&runtime), "Checking machines…");
    loads(&mut runtime, 0.9, 0.1);
    assert_eq!(shown(&runtime), "Tower");
    assert_eq!(words(&runtime), "sound the horn");
    assert_eq!(label(&runtime), "Auto balance");
    // It stays there, and no load is asked again for it.
    let count = asked(&mut runtime, "env-tower", RESOURCES).len();
    poll(&mut runtime);
    assert_eq!(shown(&runtime), "Tower");
    assert_eq!(asked(&mut runtime, "env-tower", RESOURCES).len(), count);
}

#[test]
fn what_only_this_machine_has_keeps_the_thread_here() {
    let mut runtime = scene("spread");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        let png = vec![0x89, b'P', b'N', b'G', 13, 10, 26, 10];
        main.attach(Picture::new("buoy.png", png).expect("a picture"));
    });
    // The loads were asked before there was a picture. Their answers move nothing now.
    loads(&mut runtime, 0.9, 0.1);
    assert_eq!(shown(&runtime), "Desk");
    assert_eq!(label(&runtime), "Desk");
    let count = asked(&mut runtime, "env-desk", RESOURCES).len();
    poll(&mut runtime);
    assert_eq!(asked(&mut runtime, "env-desk", RESOURCES).len(), count);
    runtime.update(|app, tx| app.choose_auto_machine(tx));
    assert!(
        said(&runtime)
            .iter()
            .any(|one| one.starts_with("Keep attachments on this machine")),
        "{:?}",
        said(&runtime)
    );
}

#[test]
fn a_machine_chosen_by_hand_keeps_the_thread_and_takes_its_attachments() {
    let mut runtime = scene("spread-menu");
    type_words(&mut runtime, "paint the rail");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        let png = vec![0x89, b'P', b'N', b'G', 13, 10, 26, 10];
        main.attach(Picture::new("rail.png", png).expect("a picture"));
    });
    settle(&mut runtime);
    runtime.click("run-on:env-tower");
    settle(&mut runtime);
    assert_eq!(shown(&runtime), "Tower");
    // The picture stands in the words as a chip, there too.
    assert_eq!(words(&runtime), "paint the rail rail.png · 8 B ");
    let main = runtime.state.main().expect("main");
    assert_eq!((main.draft.pills().count(), main.pictures().len()), (1, 1));
    assert_eq!(label(&runtime), "Tower");
    // Nothing moves it again, and its send does not wait.
    refs(&mut runtime, "env-tower");
    send(&mut runtime);
    no_commands(&mut runtime, "env-tower");
    assert_eq!(shown(&runtime), "Tower");
    // The picture goes there once, then the message that names it, and nothing to the other.
    let stored = asked(&mut runtime, "env-tower", PERSIST);
    assert_eq!(stored.len(), 1);
    let pictures = stored[0].1["attachments"].as_array().expect("pictures");
    let names: Vec<_> = pictures.iter().map(|one| &one["name"]).collect();
    assert_eq!(names, ["rail.png"]);
    let kept = json!({"type": "image", "id": "kept", "name": "rail.png",
        "mimeType": "image/png", "sizeBytes": 8});
    let kept = json!({"attachments": [kept]});
    answer(&mut runtime, "env-tower", PERSIST, kept);
    settle(&mut runtime);
    let started = asked(&mut runtime, "env-tower", LAUNCH);
    assert_eq!(started.len(), 1);
    let message = &started[0].1["initialMessage"];
    let sent = message["attachments"].as_array().expect("attachments");
    let ids: Vec<_> = sent.iter().map(|one| &one["id"]).collect();
    assert_eq!(ids, ["kept"]);
    let text = told(message["text"].as_str().expect("words"));
    assert_eq!(text.trim(), "paint the rail <rail.png>");
    assert_eq!(asked(&mut runtime, "env-tower", PERSIST).len(), 1);
    for method in [PERSIST, LAUNCH] {
        assert!(asked(&mut runtime, "env-desk", method).is_empty());
    }
}

#[test]
fn a_send_asks_the_loads_again_and_starts_where_there_is_room() {
    let mut runtime = scene("spread");
    poll(&mut runtime);
    loads(&mut runtime, 0.1, 0.9);
    assert_eq!(shown(&runtime), "Desk");
    type_words(&mut runtime, "light the lamp");
    let before = asked(&mut runtime, "env-tower", RESOURCES).len();
    send(&mut runtime);
    assert_eq!(
        asked(&mut runtime, "env-tower", RESOURCES).len(),
        before + 1
    );
    assert!(asked(&mut runtime, "env-desk", "orchestration.launchThread").is_empty());
    // By now Desk is the busy one.
    loads(&mut runtime, 0.9, 0.1);
    assert_eq!(shown(&runtime), "Tower");
    assert_eq!(words(&runtime), "light the lamp");
    refs(&mut runtime, "env-tower");
    no_commands(&mut runtime, "env-tower");
    let started = asked(&mut runtime, "env-tower", "orchestration.launchThread");
    assert_eq!(started.len(), 1, "{:?}", said(&runtime));
    assert!(
        started[0].1["projectId"]
            .as_str()
            .expect("a project")
            .starts_with("tower-")
    );
    assert!(asked(&mut runtime, "env-desk", "orchestration.launchThread").is_empty());
}

/// The other app is on this computer, so load does not choose another one for its import, and the
/// import does not wait for that choice.
#[test]
fn the_import_from_t3_code_starts_here() {
    let mut runtime = scene("spread");
    runtime.update(|app, _| {
        let main = main_of(app, "env-desk");
        let mut config = main.server_config().value().clone();
        config["environment"]["capabilities"]["appImport"] = json!(true);
        main.set_config(&config);
        app.import_other_app();
    });
    settle(&mut runtime);
    poll(&mut runtime);
    assert_eq!(asked(&mut runtime, "env-desk", LAUNCH).len(), 1);
    assert_eq!(asked(&mut runtime, "env-tower", LAUNCH).len(), 0);
    assert_eq!(shown(&runtime), "Desk");
}

/// The pane of a machine gets the keyboard, as by a press in it.
fn go_to(runtime: &mut Runtime<App>, machine: &str) {
    let pane = main_of(&mut runtime.state, machine).keyboard_pane();
    runtime.update(move |app, tx| app.keyboard_in(pane, tx));
    settle(runtime);
}

/// What the buttons for the machine say, in all panes. The details card names it once more.
fn runs_on(runtime: &Runtime<App>) -> Vec<String> {
    let elements = runtime.elements();
    let fields = elements
        .iter()
        .filter(|one| !of_the_card(one.key.as_deref()));
    let labels = fields.filter_map(|one| one.label.clone());
    let mut all: Vec<_> = { labels }
        .filter(|label| label.starts_with("Run on: "))
        .collect();
    all.sort();
    all
}

/// The button of a pane names the server of that pane, whichever has the keyboard (finding 289).
#[test]
fn two_new_threads_side_by_side_each_name_their_own_machine() {
    let mut runtime = scene("spread-beside");
    runtime.update(|app, _| {
        app.set_balancing(false);
        let main = main_of(app, "env-tower");
        let projects = &main.view.shell.projects;
        let project = projects.first().expect("a project").id.clone();
        main.new_thread_in(&project);
    });
    settle(&mut runtime);
    for machine in ["env-desk", "env-tower"] {
        go_to(&mut runtime, machine);
        assert_eq!(
            runs_on(&runtime),
            ["Run on: Desk", "Run on: Tower"],
            "{machine}"
        );
    }
}

/// A project that only the server of a pane has offers no other machine there, whichever server
/// has the keyboard (finding 289).
#[test]
fn a_project_of_one_server_has_no_button_in_its_pane_beside_another() {
    let mut runtime = scene("spread-beside");
    runtime.update(|app, _| {
        app.set_balancing(false);
        let main = main_of(app, "env-tower");
        let shell = Arc::make_mut(&mut main.view.shell);
        let project = Arc::make_mut(shell.projects.last_mut().expect("a project"));
        let identity = project.repository_identity.as_mut().expect("a repository");
        identity.canonical_key = "example.test/keeper/only-here".to_owned();
        let project = project.id.clone();
        main.new_thread_in(&project);
    });
    settle(&mut runtime);
    for machine in ["env-desk", "env-tower"] {
        go_to(&mut runtime, machine);
        assert_eq!(
            runs_on(&runtime),
            ["Run on: Desk", "Run on: Tower"],
            "{machine}"
        );
        assert_eq!(choices(&runtime), ["Run on: Desk"], "{machine}");
    }
}

fn of_the_card(key: Option<&str>) -> bool {
    matches!(key, Some("card-machine" | "environment"))
}

/// Of what says the machine, only what can be pressed.
fn choices(runtime: &Runtime<App>) -> Vec<String> {
    let elements = runtime.elements().into_iter();
    let elements = elements.filter(|one| !of_the_card(one.key.as_deref()));
    let buttons = elements.filter(|one| one.focusable && one.role == "button");
    let labels = buttons.filter_map(|one| one.label);
    labels
        .filter(|label| label.starts_with("Run on: "))
        .collect()
}

/// The first message starts an agent there, so the machine is named also where there is nothing
/// to choose (list-20).
#[test]
fn the_machine_is_named_where_a_project_is_on_one_of_two() {
    let mut runtime = scene("spread-one");
    assert_eq!(runs_on(&runtime), ["Run on: Desk"]);
    assert_eq!(choices(&runtime), [""; 0]);
    assert!(read(&runtime).lines().any(|line| line == "Desk"));

    runtime.update(|app, _| {
        main_of(app, "env-desk").view.connection = Connection::Waiting {
            failures: 2,
            reason: "".into(),
        };
    });
    settle(&mut runtime);
    assert_eq!(runs_on(&runtime), ["Run on: Desk (offline)"]);
}

/// In a pane with no room for both, the branch goes under the machine, and both are read whole.
#[test]
fn in_a_narrow_pane_the_machine_keeps_its_name() {
    let place = |runtime: &Runtime<App>, end: &str| {
        let elements = runtime.elements().into_iter();
        { elements.filter(|one| one.path.ends_with(end)) }
            .map(|one| one.rect)
            .next()
            .unwrap_or_else(|| panic!("no {end}"))
    };
    let wide = scene_in("spread-one", (1360.0, 860.0), || scenes::NOW);
    let narrow = scene_in("spread-one", (520.0, 620.0), || scenes::NOW);
    let name = place(&wide, "/run-on-only")[2];
    assert!(name > 20.0, "{name}");
    let machine = place(&narrow, "/run-on-only");
    assert_eq!(machine[2], name);
    let [left, top, branch, _] = place(&narrow, "/base-branch");
    assert!(top >= machine[1] + machine[3], "{top} {machine:?}");
    assert!((branch - place(&wide, "/base-branch")[2]).abs() < 0.5);
    assert!(left + branch <= 520.0, "{left} {branch}");
}

#[test]
fn a_thread_without_a_project_names_its_machine_too() {
    let mut runtime = scene("spread");
    runtime.update(|app, _| {
        let main = main_of(app, "env-desk");
        let folder = main.new_draft().expect("a new thread").row.root.clone();
        let mut config = main.server_config().value().clone();
        config["scratchWorkspaceRoot"] = json!(folder);
        main.set_config(&config);
    });
    settle(&mut runtime);
    assert!(runtime.state.main().expect("main").draft_is_scratch());
    assert_eq!(runs_on(&runtime), ["Run on: Desk"]);
    assert_eq!(choices(&runtime), [""; 0]);
}

/// Both machines have a folder for threads without a project; a server makes its project when
/// asked.
fn scratch(runtime: &mut Runtime<App>) {
    runtime.update(|app, _| {
        for machine in ["env-desk", "env-tower"] {
            let main = main_of(app, machine);
            main.view.connection = Connection::Connected { failures: 0 };
            let mut config = main.server_config().value().clone();
            config["scratchWorkspaceRoot"] = json!("/home/keeper/scratch");
            main.set_config(&config);
        }
    });
    settle(runtime);
}

/// The server has made the project of its folder, and its list says so.
fn scratch_made(runtime: &mut Runtime<App>, machine: &str) {
    let id = format!("{machine}-scratch");
    let made = id.clone();
    let at = machine.to_owned();
    runtime.update(move |app, _| {
        let shell = Arc::make_mut(&mut main_of(app, &at).view.shell);
        let mut project = (*shell.projects[0]).clone();
        project.id = made;
        project.title = "Scratch".to_owned();
        project.workspace_root = "/home/keeper/scratch".to_owned();
        project.repository_identity = None;
        shell.projects.push(Arc::new(project));
    });
    answer(
        runtime,
        machine,
        "projects.ensureScratch",
        json!({ "projectId": id }),
    );
    poll(runtime);
}

/// `useLogicalProjectEnvironments`: with no project the thread can run on every machine that has
/// a folder for one, and its words go along.
#[test]
fn a_thread_without_a_project_has_a_machine_to_choose() {
    let mut runtime = scene("spread");
    runtime.update(|app, _| app.set_balancing(false));
    scratch(&mut runtime);
    type_words(&mut runtime, "coil the rope");
    settle(&mut runtime);
    runtime.click("no-project");
    settle(&mut runtime);
    scratch_made(&mut runtime, "env-desk");
    let main = runtime.state.main().expect("main");
    assert!(main.draft_is_scratch());
    assert_eq!(words(&runtime), "coil the rope");
    assert_eq!(choices(&runtime), ["Run on: Desk"]);

    runtime.click("run-on");
    settle(&mut runtime);
    runtime.click("run-on:env-tower");
    settle(&mut runtime);
    // That machine has to make its folder first; until then the thread stays.
    assert_eq!(shown(&runtime), "Desk");
    scratch_made(&mut runtime, "env-tower");
    assert_eq!(shown(&runtime), "Tower");
    let main = runtime.state.main().expect("main");
    assert!(main.draft_is_scratch());
    assert_eq!(words(&runtime), "coil the rope");
    let left = main_of(&mut runtime.state, "env-desk");
    assert!(left.listed_drafts().is_empty());
}

/// What was chosen while the other machine makes its folder is not undone when it has it.
#[test]
fn a_thread_that_went_on_meanwhile_is_not_moved_to_the_folder_of_the_other_machine() {
    let mut runtime = scene("spread");
    runtime.update(|app, _| app.set_balancing(false));
    scratch(&mut runtime);
    type_words(&mut runtime, "coil the rope");
    settle(&mut runtime);
    runtime.click("no-project");
    settle(&mut runtime);
    scratch_made(&mut runtime, "env-desk");
    runtime.click("run-on");
    settle(&mut runtime);
    runtime.click("run-on:env-tower");
    settle(&mut runtime);
    let shell = &main_of(&mut runtime.state, "env-desk").view.shell;
    let row = format!("project:{}", shell.projects[0].id);
    runtime.click("draft-project");
    settle(&mut runtime);
    runtime.click(&row);
    settle(&mut runtime);
    scratch_made(&mut runtime, "env-tower");
    assert_eq!(shown(&runtime), "Desk");
    let main = runtime.state.main().expect("main");
    assert!(!main.draft_is_scratch());
    assert_eq!(words(&runtime), "coil the rope");
}

/// The last choice counts: a machine that was taken back does not get the thread when it has its
/// folder, and until then nothing is sent from the machine it is to leave.
#[test]
fn a_machine_that_was_taken_back_does_not_get_the_thread() {
    let mut runtime = scene("spread");
    runtime.update(|app, _| app.set_balancing(false));
    scratch(&mut runtime);
    type_words(&mut runtime, "coil the rope");
    settle(&mut runtime);
    runtime.click("no-project");
    settle(&mut runtime);
    scratch_made(&mut runtime, "env-desk");
    runtime.click("run-on");
    settle(&mut runtime);
    runtime.click("run-on:env-tower");
    settle(&mut runtime);
    assert_eq!(choices(&runtime), ["Run on: Preparing machine\u{2026}"]);
    send(&mut runtime);
    let launched = asked(&mut runtime, "env-desk", "orchestration.launchThread");
    assert!(launched.is_empty(), "{launched:?}");
    assert_eq!(words(&runtime), "coil the rope");

    runtime.click("run-on");
    settle(&mut runtime);
    runtime.click("run-on:env-desk");
    settle(&mut runtime);
    assert_eq!(choices(&runtime), ["Run on: Desk"]);
    scratch_made(&mut runtime, "env-tower");
    assert_eq!(shown(&runtime), "Desk");
    assert_eq!(words(&runtime), "coil the rope");
}

/// The list of the heading has the projects of both machines, each once; what is only on the
/// other takes the thread there with its words.
#[test]
fn a_project_of_the_other_machine_is_chosen_in_the_heading() {
    let mut runtime = scene("spread");
    runtime.update(|app, _| {
        app.set_balancing(false);
        let shell = Arc::make_mut(&mut main_of(app, "env-tower").view.shell);
        let mut project = (*shell.projects[0]).clone();
        project.id = "tower-only".to_owned();
        project.title = "Signal mast".to_owned();
        project.workspace_root = "/home/keeper/code/signal-mast".to_owned();
        project.repository_identity = None;
        shell.projects.push(Arc::new(project));
    });
    type_words(&mut runtime, "hoist the cone");
    settle(&mut runtime);
    let projects = main_of(&mut runtime.state, "env-desk")
        .view
        .shell
        .projects
        .len();
    runtime.click("draft-project");
    settle(&mut runtime);
    let elements = runtime.elements();
    let keys = elements.iter().filter_map(|one| one.key.as_deref());
    let rows: Vec<_> = keys.filter(|key| key.starts_with("project:")).collect();
    assert_eq!(rows.len(), projects + 1, "{rows:?}");
    runtime.click("project:env-tower:tower-only");
    settle(&mut runtime);
    assert_eq!(shown(&runtime), "Tower");
    let main = runtime.state.main().expect("main");
    let draft = main.new_draft().expect("the new thread");
    assert_eq!(draft.row.project_id, "tower-only");
    assert_eq!(words(&runtime), "hoist the cone");
    let left = main_of(&mut runtime.state, "env-desk");
    assert!(left.listed_drafts().is_empty());
}

#[test]
fn with_one_machine_known_none_is_named() {
    assert_eq!(runs_on(&scene("new-thread")), [""; 0]);
}

/// Everything the window says.
fn read(runtime: &Runtime<App>) -> String {
    let elements = runtime.elements().into_iter().filter(|one| !one.exiting);
    let words = elements.flat_map(|one| [one.label, one.text]);
    words.flatten().collect::<Vec<_>>().join("\n")
}

fn fields(runtime: &Runtime<App>) -> usize {
    let elements = runtime.elements();
    { elements.iter() }
        .filter(|one| one.path.ends_with("/composer"))
        .count()
}

/// Its tab goes with it: one that nothing can be written in was left (finding 320).
#[test]
fn a_new_thread_that_moves_beside_another_server_leaves_no_tab_behind() {
    for by_hand in [false, true] {
        let mut runtime = scene("spread-beside");
        type_words(&mut runtime, "sound the horn");
        poll(&mut runtime);
        if by_hand {
            runtime.update(|app, tx| app.choose_machine("env-tower", tx));
            settle(&mut runtime);
            poll(&mut runtime);
        } else {
            loads(&mut runtime, 0.9, 0.1);
        }
        assert_eq!(shown(&runtime), "Tower", "by hand: {by_hand}");
        assert_eq!(words(&runtime), "sound the horn");
        let read = read(&runtime);
        assert!(!read.contains("Choose a thread."), "{read}");
        // The other field is that of the pane that was there.
        assert_eq!(fields(&runtime), 2, "{read}");
    }
}

#[test]
fn a_new_thread_that_moves_leaves_the_other_tabs_of_its_server() {
    let mut runtime = scene("spread-beside");
    let desk = main_of(&mut runtime.state, "env-desk");
    let thread = desk.view.shell.threads[0].id.clone();
    let other = thread.clone();
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("the main screen");
        let draft = main.thread_id().expect("a new thread").to_owned();
        main.open_to_side(&other);
        main.open_thread(&draft);
    });
    settle(&mut runtime);
    type_words(&mut runtime, "sound the horn");
    poll(&mut runtime);
    loads(&mut runtime, 0.9, 0.1);
    assert_eq!(shown(&runtime), "Tower");
    assert_eq!(words(&runtime), "sound the horn");
    let read = read(&runtime);
    assert!(!read.contains("Choose a thread."), "{read}");
    // Its own, that of the thread on the other side, and that of the pane that was there.
    assert_eq!(fields(&runtime), 3, "{read}");
    let main = runtime.state.main().expect("the main screen");
    let layout = main.layout().expect("tabs");
    let is_its = |tab: &Tab| tab.content.key() == format!("chat:env-desk:{thread}");
    assert!(layout.tabs().any(is_its));
}

/// "Tower" has a thread, and it is open there.
fn open_on_tower(runtime: &mut Runtime<App>) -> String {
    let desk = main_of(&mut runtime.state, "env-desk");
    let mut row = (*desk.view.shell.threads[0]).clone();
    row.id = "there".to_owned();
    row.title = "Paint the door".to_owned();
    let tower = main_of(&mut runtime.state, "env-tower");
    row.project_id.clone_from(&tower.view.shell.projects[0].id);
    Arc::make_mut(&mut tower.view.shell)
        .threads
        .push(Arc::new(row));
    tower.open_thread("there");
    settle(runtime);
    "there".to_owned()
}

/// The threads whose tab is shown in each pane of a server.
fn in_panes(runtime: &mut Runtime<App>, machine: &str) -> Vec<Option<String>> {
    let main = main_of(&mut runtime.state, machine);
    let panes = main.pane_columns().into_iter().flat_map(|one| one.panes);
    let panes: Vec<_> = panes.map(|(pane, _)| pane).collect();
    { panes.into_iter() }
        .map(|pane| main.with_pane(pane, |main| main.thread_id().map(str::to_owned)))
        .map(Option::flatten)
        .collect()
}

/// The new thread stands where it stood, and what the other server showed beside it stays
/// (finding 387).
#[test]
fn a_new_thread_that_moves_takes_no_pane_from_the_other_server() {
    for by_hand in [false, true] {
        let mut runtime = scene("spread-beside");
        let there = open_on_tower(&mut runtime);
        let draft = main_of(&mut runtime.state, "env-desk").thread_id();
        let draft = draft.expect("a new thread").to_owned();
        type_words(&mut runtime, "sound the horn");
        poll(&mut runtime);
        if by_hand {
            runtime.update(|app, tx| app.choose_machine("env-tower", tx));
            settle(&mut runtime);
            poll(&mut runtime);
        } else {
            loads(&mut runtime, 0.9, 0.1);
        }
        assert_eq!(shown(&runtime), "Tower", "by hand: {by_hand}");
        assert_eq!(words(&runtime), "sound the horn");
        assert_eq!(fields(&runtime), 2, "by hand: {by_hand}");
        assert_eq!(
            in_panes(&mut runtime, "env-tower"),
            [Some(draft), Some(there)],
            "by hand: {by_hand}"
        );
    }
}

/// The new thread stands in the place of the tab it was pressed in, as in the web app.
#[test]
fn a_new_thread_that_starts_elsewhere_stands_where_it_was_pressed() {
    for by_hand in [false, true] {
        let mut runtime = scene("spread-beside");
        let there = open_on_tower(&mut runtime);
        let desk = main_of(&mut runtime.state, "env-desk");
        let first = desk.view.shell.threads[0].id.clone();
        let project = desk.view.shell.projects[0].id.clone();
        runtime.update(move |app, _| {
            let main = app.main_mut().expect("the main screen");
            main.open_thread(&first);
            main.new_thread_in(&project);
        });
        settle(&mut runtime);
        poll(&mut runtime);
        let draft = main_of(&mut runtime.state, "env-desk").thread_id();
        let draft = draft.expect("a new thread").to_owned();
        if by_hand {
            runtime.update(|app, tx| app.choose_machine("env-tower", tx));
            settle(&mut runtime);
            poll(&mut runtime);
        } else {
            loads(&mut runtime, 0.9, 0.1);
        }
        assert_eq!(shown(&runtime), "Tower", "by hand: {by_hand}");
        assert_eq!(fields(&runtime), 2, "by hand: {by_hand}");
        assert_eq!(
            in_panes(&mut runtime, "env-tower"),
            [Some(draft), Some(there)],
            "by hand: {by_hand}"
        );
    }
}

/// It stood left of all that the other server shows, and stands there still.
#[test]
fn a_new_thread_that_moves_stands_at_the_edge_of_the_other_servers_panes() {
    let mut runtime = scene("spread-beside");
    let there = open_on_tower(&mut runtime);
    let tower = main_of(&mut runtime.state, "env-tower");
    let mut row = tower
        .view
        .shell
        .threads
        .last()
        .expect("a thread")
        .as_ref()
        .clone();
    row.id = "further".to_owned();
    Arc::make_mut(&mut tower.view.shell)
        .threads
        .push(Arc::new(row));
    tower.open_beside("further", Direction::Right);
    settle(&mut runtime);
    let further = Some("further".to_owned());
    assert_eq!(
        in_panes(&mut runtime, "env-tower"),
        [Some(there.clone()), further.clone()]
    );
    let draft = main_of(&mut runtime.state, "env-desk").thread_id();
    let draft = draft.expect("a new thread").to_owned();
    type_words(&mut runtime, "sound the horn");
    poll(&mut runtime);
    loads(&mut runtime, 0.9, 0.1);
    assert_eq!(shown(&runtime), "Tower");
    assert_eq!(
        in_panes(&mut runtime, "env-tower"),
        [Some(draft), Some(there), further]
    );
}

/// The project was removed from the other server after its load was asked.
#[test]
fn a_new_thread_stays_with_its_words_where_the_other_server_has_lost_the_project() {
    let mut runtime = scene("spread-beside");
    type_words(&mut runtime, "sound the horn");
    poll(&mut runtime);
    runtime.update(|app, _| {
        let main = main_of(app, "env-tower");
        Arc::make_mut(&mut main.view.shell).projects.clear();
    });
    loads(&mut runtime, 0.9, 0.1);
    assert_eq!(shown(&runtime), "Desk");
    assert_eq!(words(&runtime), "sound the horn");
}

#[test]
fn a_send_that_waits_goes_out_when_the_other_servers_pane_is_pressed_meanwhile() {
    let mut runtime = scene("spread-beside");
    poll(&mut runtime);
    loads(&mut runtime, 0.1, 0.9);
    assert_eq!(shown(&runtime), "Desk");
    type_words(&mut runtime, "light the lamp");
    send(&mut runtime);
    go_to(&mut runtime, "env-tower");
    assert_eq!(shown(&runtime), "Tower");
    poll(&mut runtime);
    // Tower has more to spare by now, but somebody works there.
    loads(&mut runtime, 0.5, 0.1);
    refs(&mut runtime, "env-desk");
    no_commands(&mut runtime, "env-desk");
    let started = asked(&mut runtime, "env-desk", "orchestration.launchThread");
    assert_eq!(started.len(), 1, "{:?}", said(&runtime));
    assert!(asked(&mut runtime, "env-tower", "orchestration.launchThread").is_empty());
    assert_eq!(shown(&runtime), "Tower");
    assert_eq!(words(&runtime), "");
}

#[test]
fn a_send_that_waits_goes_out_when_another_pane_of_its_server_is_gone_to() {
    let mut runtime = scene("spread");
    poll(&mut runtime);
    loads(&mut runtime, 0.1, 0.9);
    type_words(&mut runtime, "light the lamp");
    send(&mut runtime);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let threads = &main.view.shell.threads;
        let other = threads.first().expect("a thread").id.clone();
        main.open_beside(&other, Direction::Right);
    });
    poll(&mut runtime);
    loads(&mut runtime, 0.1, 0.9);
    refs(&mut runtime, "env-desk");
    no_commands(&mut runtime, "env-desk");
    let started = asked(&mut runtime, "env-desk", "orchestration.launchThread");
    assert_eq!(started.len(), 1, "{:?}", said(&runtime));
}

#[test]
fn a_send_with_no_room_anywhere_says_so_and_keeps_the_words() {
    let mut runtime = scene("spread");
    poll(&mut runtime);
    loads(&mut runtime, 0.1, 0.9);
    type_words(&mut runtime, "ring the bell");
    send(&mut runtime);
    loads(&mut runtime, 0.99, 0.99);
    assert!(
        said(&runtime)
            .iter()
            .any(|one| one.starts_with("Choose a machine to continue")),
        "{:?}",
        said(&runtime)
    );
    assert_eq!(words(&runtime), "ring the bell");
    assert!(asked(&mut runtime, "env-desk", "orchestration.launchThread").is_empty());
}

#[test]
fn words_changed_while_a_send_waits_are_not_sent() {
    let mut runtime = scene("spread");
    poll(&mut runtime);
    loads(&mut runtime, 0.1, 0.9);
    refs(&mut runtime, "env-desk");
    type_words(&mut runtime, "one");
    send(&mut runtime);
    type_words(&mut runtime, "one and two");
    loads(&mut runtime, 0.1, 0.9);
    assert!(
        said(&runtime)
            .iter()
            .any(|one| one.starts_with("Your message changed")),
        "{:?}",
        said(&runtime)
    );
    assert!(asked(&mut runtime, "env-desk", "orchestration.launchThread").is_empty());
}

#[test]
fn the_settings_keep_what_each_machine_is_preferred_by() {
    let mut runtime = scene("spread-settings");
    // Folded until looked at, saying whether it is on.
    assert!(runtime.find("balancing:env-tower").is_none());
    for key in [
        "balancing-head",
        "balancing-preference:env-tower-trigger",
        "balancing-preference:env-tower-option-Manual only",
    ] {
        assert!(runtime.find(key).is_some(), "no {key}");
        runtime.click(key);
        settle(&mut runtime);
    }
    assert_eq!(runtime.state.balancing().preference("env-tower"), 0);
}

#[test]
fn the_machine_of_a_new_thread_is_chosen_and_stepped_through_by_key() {
    let mut runtime = scene("spread");
    poll(&mut runtime);
    loads(&mut runtime, 0.9, 0.1);
    let rule = |command: &str, key: &str| {
        json!({"command": command, "shortcut": {"key": key, "metaKey": false, "ctrlKey": false,
            "shiftKey": false, "altKey": false, "modKey": false}})
    };
    let rules = json!([
        rule("composer.host", "f7"),
        rule("composer.cycleHost", "f8")
    ]);
    runtime.update(|app, _| {
        for machine in ["env-desk", "env-tower"] {
            main_of(app, machine).set_config(&json!({ "keybindings": rules.clone() }));
        }
    });
    settle(&mut runtime);
    let key = |runtime: &mut Runtime<App>, number| {
        runtime.key(KeyEvent::from(Key::Function(number)));
        settle(runtime);
        poll(runtime);
    };
    let before = shown(&runtime).to_owned();
    let open = |runtime: &Runtime<App>| runtime.find("run-on-head").is_some();
    key(&mut runtime, 7);
    assert!(open(&runtime));
    key(&mut runtime, 7);
    assert!(!open(&runtime));
    key(&mut runtime, 8);
    let next = shown(&runtime).to_owned();
    assert_ne!(next, before);
    key(&mut runtime, 8);
    assert_eq!(shown(&runtime), before);

    // Its files have the keyboard: the list gets it all the same.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.open_files();
        let files = |main: &Main| matches!(main.surface(), Some(Surface::Files));
        let mut panes = main.panes().into_iter();
        let pane = panes.find(|pane| main.with_pane(*pane, files) == Some(true));
        main.focus_pane(pane.expect("the files beside it"));
    });
    settle(&mut runtime);
    key(&mut runtime, 7);
    assert!(open(&runtime));
    let elements = runtime.elements();
    let at = elements.iter().find(|one| one.focused);
    let at = at.map(|one| one.path.as_str()).unwrap_or_default();
    assert!(at.contains("run-on:"), "the keyboard is at {at:?}");
}

/// The web app's `thread.pin`, on whatever has the keyboard.
fn pin_keys(runtime: &mut Runtime<App>) {
    let mut keys = KeyEvent::from(Key::Text("p".into()));
    keys.mods = Mods {
        shift: true,
        ..crate::keyboard::primary()
    };
    runtime.key(keys);
    settle(runtime);
}

#[test]
fn a_machine_is_pinned_from_run_on_by_its_pin_and_by_the_keys_of_the_row() {
    let mut runtime = scene("spread");
    poll(&mut runtime);
    loads(&mut runtime, 0.9, 0.1);
    let top = |runtime: &Runtime<App>, key: &str| runtime.find(key).expect("the row").1;
    let pinned = |runtime: &Runtime<App>, id: &str| {
        let main = runtime.state.main().expect("the main screen");
        main.machine_pinned(id)
    };
    runtime.click("run-on");
    settle(&mut runtime);
    assert!(top(&runtime, "run-on:env-desk") < top(&runtime, "run-on:env-tower"));
    let before = shown(&runtime).to_owned();
    runtime.click("run-on-pin:env-tower");
    settle(&mut runtime);
    // Pinned, not chosen, and where it was while the list is open.
    assert!(pinned(&runtime, "env-tower"));
    assert_eq!(shown(&runtime), before);
    assert!(top(&runtime, "run-on:env-desk") < top(&runtime, "run-on:env-tower"));
    assert!(runtime.find("run-on-pinned").is_none());
    runtime.click("run-on");
    runtime.click("run-on");
    settle(&mut runtime);
    assert!(top(&runtime, "run-on:env-tower") < top(&runtime, "run-on:env-desk"));
    assert!(runtime.find("run-on-pinned").is_some());

    runtime.update(|_, tx| tx.focus("run-on:env-tower".to_owned(), true));
    settle(&mut runtime);
    pin_keys(&mut runtime);
    assert!(!pinned(&runtime, "env-tower"));
}

/// The field's two ways of sending, as a person presses them.
fn press_to_send(runtime: &mut Runtime<App>, by_return: bool) {
    runtime.click("message");
    settle(runtime);
    if by_return {
        runtime.key(KeyEvent::from(Key::Enter));
    } else {
        runtime.click("send");
    }
    settle(runtime);
}

#[test]
fn return_and_the_button_say_at_once_that_no_machine_has_room() {
    for by_return in [true, false] {
        let mut runtime = scene("spread");
        poll(&mut runtime);
        loads(&mut runtime, 0.99, 0.99);
        type_words(&mut runtime, "ring the bell");
        press_to_send(&mut runtime, by_return);
        assert!(
            said(&runtime)
                .iter()
                .any(|one| one.starts_with("Choose a machine to continue")),
            "by Return {by_return}: {:?}",
            said(&runtime)
        );
        assert_eq!(words(&runtime), "ring the bell");
    }
}

#[test]
fn return_and_the_button_send_a_new_thread_alike() {
    for by_return in [true, false] {
        let mut runtime = scene("spread");
        poll(&mut runtime);
        loads(&mut runtime, 0.1, 0.9);
        refs(&mut runtime, "env-desk");
        type_words(&mut runtime, "light the lamp");
        let before = asked(&mut runtime, "env-tower", RESOURCES).len();
        press_to_send(&mut runtime, by_return);
        let after = asked(&mut runtime, "env-tower", RESOURCES).len();
        assert_eq!(after, before + 1, "by Return {by_return}");
        loads(&mut runtime, 0.1, 0.9);
        no_commands(&mut runtime, "env-desk");
        let started = asked(&mut runtime, "env-desk", "orchestration.launchThread");
        assert_eq!(
            started.len(),
            1,
            "by Return {by_return}: {:?}",
            said(&runtime)
        );
    }
}

/// A move would cut the person off (`holds_the_draft_here`).
#[test]
fn a_new_thread_is_not_moved_while_something_is_being_said_for_it() {
    let mut runtime = scene("spread");
    let mic = crate::raw_audio::armed(&mut runtime);
    // This machine's server writes down what is said.
    let main = runtime.state.main_mut().expect("the main screen");
    let mut config = main.server_config().value().clone();
    let heard = talia_native::dictation_scenes::config();
    config["environment"]["capabilities"] = heard["environment"]["capabilities"].clone();
    main.set_config(&config);
    let openai = talia_native_client::dictation::Provider::Openai;
    talia_native::dictation_scenes::offered(main, false, vec![openai]);
    // The machines are asked how busy they are, and the person starts to speak.
    poll(&mut runtime);
    let main = runtime.state.main_mut().expect("the main screen");
    main.press_dictation();
    settle(&mut runtime);
    poll(&mut runtime);
    assert_eq!(mic.open.get(), 1);
    loads(&mut runtime, 0.9, 0.1);
    assert_eq!(shown(&runtime), "Desk");
    assert_eq!(mic.open.get(), 1);

    // Send, pressed while speaking, waits for the choice and then goes through.
    send(&mut runtime);
    let main = runtime.state.main_mut().expect("the main screen");
    let words = talia_native_client::dictation::Heard::Transcript("sound it".to_owned());
    talia_native::dictation_scenes::told(main, words);
    settle(&mut runtime);
    poll(&mut runtime);
    loads(&mut runtime, 0.9, 0.1);
    assert_eq!(shown(&runtime), "Tower");
    assert!(
        !said(&runtime).iter().any(|one| one.contains("machine")),
        "{:?}",
        said(&runtime)
    );
}

/// Both servers say that they take one message to several models, and `gone` is a model that
/// the other one does not have.
fn servers_of_several_models(runtime: &mut Runtime<App>, gone: Option<&str>) {
    let gone = gone.map(str::to_owned);
    runtime.update(move |app, _| {
        for machine in ["env-desk", "env-tower"] {
            let main = main_of(app, machine);
            let mut config = main.server_config().value().clone();
            config["environment"]["capabilities"]["requiredWorktreeBootstrap"] = json!(true);
            if machine == "env-tower"
                && let Some(gone) = &gone
            {
                for provider in config["providers"].as_array_mut().expect("providers") {
                    let models = provider["models"].as_array_mut().expect("models");
                    models.retain(|model| model["slug"] != json!(gone));
                }
            }
            main.set_config(&config);
        }
    });
    settle(runtime);
}

fn model(runtime: &Runtime<App>) -> String {
    let main = runtime.state.main().expect("the main screen");
    main.selection().expect("a model").model.clone()
}

fn several(runtime: &Runtime<App>) -> Vec<String> {
    let main = runtime.state.main().expect("the main screen");
    let several = main.several_models().unwrap_or_default();
    several.iter().map(|one| one.model.clone()).collect()
}

fn run_on_tower(runtime: &mut Runtime<App>) {
    runtime.update(|app, tx| app.choose_machine("env-tower", tx));
    settle(runtime);
    poll(runtime);
    assert_eq!(shown(runtime), "Tower");
}

/// As the web app, which keeps a model that was chosen (`seedDraftModelSelection.ts`).
#[test]
fn a_chosen_model_goes_along_to_a_machine_chosen_by_hand() {
    let mut runtime = scene("spread");
    servers_of_several_models(&mut runtime, None);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        main.choose_model("claudeAgent", "claude-sonnet-5-5");
    });
    run_on_tower(&mut runtime);
    assert_eq!(model(&runtime), "claude-sonnet-5-5");
    assert!(!said(&runtime).iter().any(|one| one.contains("model")));
}

/// Each machine starts new threads with a model and an access of its own.
fn defaults_of_their_own(runtime: &mut Runtime<App>) {
    runtime.update(|app, _| {
        for (machine, model, access) in [
            ("env-desk", "claude-sonnet-5-5", "auto-accept-edits"),
            ("env-tower", "claude-opus-5-5", "approval-required"),
        ] {
            let main = main_of(app, machine);
            let mut config = main.server_config().value().clone();
            let model = json!({"instanceId": "claudeAgent", "model": model});
            config["settings"]["defaultModelSelection"] = model;
            config["settings"]["defaultRuntimeMode"] = json!(access);
            main.set_config(&config);
        }
    });
    settle(runtime);
}

fn access(runtime: &Runtime<App>) -> &'static str {
    let main = runtime.state.main().expect("the main screen");
    main.access().expect("an access")
}

/// Nobody chose the machine, so the model that was shown stays. The access is that machine's own,
/// unless one was `picked`.
fn moved_by_load(picked: Option<&'static str>) -> Value {
    let mut runtime = scene("spread");
    servers_of_several_models(&mut runtime, None);
    defaults_of_their_own(&mut runtime);
    poll(&mut runtime);
    loads(&mut runtime, 0.1, 0.9);
    assert_eq!(shown(&runtime), "Desk");
    assert_eq!(model(&runtime), "claude-sonnet-5-5");
    assert_eq!(access(&runtime), "auto-accept-edits");
    if let Some(picked) = picked {
        pick_access(&mut runtime, picked);
    }
    type_words(&mut runtime, "light the lamp");
    send(&mut runtime);
    loads(&mut runtime, 0.9, 0.1);
    assert_eq!(shown(&runtime), "Tower");
    assert_eq!(model(&runtime), "claude-sonnet-5-5");
    refs(&mut runtime, "env-tower");
    no_commands(&mut runtime, "env-tower");
    let started = asked(&mut runtime, "env-tower", LAUNCH);
    assert_eq!(started.len(), 1, "{:?}", said(&runtime));
    let started = started[0].1.clone();
    assert_eq!(started["modelSelection"]["model"], "claude-sonnet-5-5");
    started
}

#[test]
fn a_thread_that_load_moves_keeps_its_model_and_runs_with_that_machines_access() {
    assert_eq!(moved_by_load(None)["runtimeMode"], "approval-required");
}

/// The other machine gives new threads more than was shown when the message was sent: the thread
/// runs with what was shown.
#[test]
fn a_send_that_load_moves_never_gets_more_access_than_was_shown() {
    let mut runtime = scene("spread");
    servers_of_several_models(&mut runtime, None);
    defaults_of_their_own(&mut runtime);
    access_of_new_threads(&mut runtime, "env-desk", "approval-required");
    access_of_new_threads(&mut runtime, "env-tower", "full-access");
    poll(&mut runtime);
    loads(&mut runtime, 0.1, 0.9);
    assert_eq!(shown(&runtime), "Desk");
    assert_eq!(access(&runtime), "approval-required");
    type_words(&mut runtime, "light the lamp");
    send(&mut runtime);
    loads(&mut runtime, 0.9, 0.1);
    assert_eq!(shown(&runtime), "Tower");
    refs(&mut runtime, "env-tower");
    no_commands(&mut runtime, "env-tower");
    let started = asked(&mut runtime, "env-tower", LAUNCH);
    assert_eq!(started.len(), 1, "{:?}", said(&runtime));
    assert_eq!(started[0].1["runtimeMode"], "approval-required");
}

/// Also where the machine stays and is given a wider access while the send waits.
#[test]
fn a_send_that_waits_gets_no_access_that_its_machine_was_given_since() {
    let mut runtime = scene("spread");
    servers_of_several_models(&mut runtime, None);
    defaults_of_their_own(&mut runtime);
    access_of_new_threads(&mut runtime, "env-desk", "approval-required");
    poll(&mut runtime);
    loads(&mut runtime, 0.1, 0.9);
    type_words(&mut runtime, "light the lamp");
    send(&mut runtime);
    access_of_new_threads(&mut runtime, "env-desk", "full-access");
    loads(&mut runtime, 0.1, 0.9);
    assert_eq!(shown(&runtime), "Desk");
    refs(&mut runtime, "env-desk");
    no_commands(&mut runtime, "env-desk");
    let started = asked(&mut runtime, "env-desk", LAUNCH);
    assert_eq!(started.len(), 1, "{:?}", said(&runtime));
    assert_eq!(started[0].1["runtimeMode"], "approval-required");
}

fn access_of_new_threads(runtime: &mut Runtime<App>, machine: &str, access: &'static str) {
    runtime.update(|app, _| {
        let main = main_of(app, machine);
        let mut config = main.server_config().value().clone();
        config["settings"]["defaultRuntimeMode"] = json!(access);
        main.set_config(&config);
    });
    settle(runtime);
}

#[test]
fn a_thread_that_load_moves_keeps_the_access_that_was_picked() {
    assert_eq!(moved_by_load(Some("auto"))["runtimeMode"], "auto");
}

fn pick_access(runtime: &mut Runtime<App>, access: &'static str) {
    runtime.update(move |app, _| {
        app.main_mut()
            .expect("the main screen")
            .choose_access(access);
    });
    settle(runtime);
}

/// As the web app, where that machine then says its own model and its own access.
#[test]
fn a_machine_chosen_by_hand_says_its_own_model_and_access() {
    let mut runtime = scene("spread");
    servers_of_several_models(&mut runtime, None);
    defaults_of_their_own(&mut runtime);
    run_on_tower(&mut runtime);
    assert_eq!(model(&runtime), "claude-opus-5-5");
    assert_eq!(access(&runtime), "approval-required");
}

#[test]
fn a_picked_access_goes_along_to_a_machine_chosen_by_hand() {
    let mut runtime = scene("spread");
    defaults_of_their_own(&mut runtime);
    pick_access(&mut runtime, "full-access");
    run_on_tower(&mut runtime);
    assert_eq!(access(&runtime), "full-access");
}

/// A press on what was shown already picks nothing (`handleRuntimeModeChange`).
#[test]
fn the_shown_access_pressed_again_does_not_go_along() {
    let mut runtime = scene("spread");
    defaults_of_their_own(&mut runtime);
    pick_access(&mut runtime, "auto-accept-edits");
    run_on_tower(&mut runtime);
    assert_eq!(access(&runtime), "approval-required");
}

/// Until then the field says "Full access", which that machine may not allow.
#[test]
fn nothing_starts_on_a_machine_that_has_not_told_its_settings() {
    let mut runtime = scene("spread");
    defaults_of_their_own(&mut runtime);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        main.choose_model("claudeAgent", "claude-sonnet-5-5");
        main_of(app, "env-tower").set_config(&Value::Null);
    });
    run_on_tower(&mut runtime);
    refs(&mut runtime, "env-tower");
    type_words(&mut runtime, "light the lamp");
    send(&mut runtime);
    poll(&mut runtime);
    assert!(asked(&mut runtime, "env-tower", LAUNCH).is_empty());
    assert_eq!(words(&runtime), "light the lamp");
    let why = "Not sent. The server has not told its settings yet. \
               Choose an access to send without them.";
    let main = runtime.state.main().expect("the main screen");
    assert_eq!(main.notice.as_deref(), Some(why));
    // What the person picked needs no settings.
    pick_access(&mut runtime, "auto");
    send(&mut runtime);
    poll(&mut runtime);
    let started = asked(&mut runtime, "env-tower", LAUNCH);
    assert_eq!(started.len(), 1, "{:?}", said(&runtime));
    assert_eq!(started[0].1["runtimeMode"], "auto");
}

/// A new thread goes on with the account of the thread it was begun from, which only the first
/// machine has.
#[test]
fn a_machine_chosen_by_hand_says_its_own_account() {
    let mut runtime = scene("spread");
    let account = |runtime: &Runtime<App>| {
        let main = runtime.state.main().expect("the main screen");
        main.selection().expect("a model").instance_id.clone()
    };
    runtime.update(|app, _| {
        let main = main_of(app, "env-desk");
        let mut config = main.server_config().value().clone();
        let mut work = config["providers"][0].clone();
        work["instanceId"] = json!("claude_work");
        let providers = config["providers"].as_array_mut().expect("providers");
        providers.push(work);
        config["settings"]["providerInstances"]["claude_work"] =
            json!({"driver": "claudeAgent", "enabled": true});
        main.set_config(&config);
        // Left for a thread of that account, and begun again there.
        let shell = Arc::make_mut(&mut main.view.shell);
        let row = Arc::make_mut(&mut shell.threads[0]);
        row.selection.instance_id = "claude_work".into();
        let id = row.id.clone();
        main.open_thread(&id);
    });
    settle(&mut runtime);
    assert_eq!(account(&runtime), "claude_work");
    runtime.update(|app, _| app.main_mut().expect("the main screen").new_thread());
    settle(&mut runtime);
    assert_eq!(account(&runtime), "claude_work");
    run_on_tower(&mut runtime);
    assert_eq!(account(&runtime), "claudeAgent");
}

/// Codex finds its models while it runs, so one that is not listed is not said to be gone. It is
/// no reason to take the thread there.
#[test]
fn load_moves_no_thread_to_a_codex_that_does_not_list_its_model() {
    let mut runtime = scene("spread");
    runtime.update(|app, _| {
        let main = main_of(app, "env-desk");
        let mut config = main.server_config().value().clone();
        let providers = config["providers"].as_array_mut().expect("providers");
        let codex = providers.iter_mut().find(|one| one["driver"] == "codex");
        let models = codex.expect("Codex")["models"].as_array_mut();
        let mut own = models.as_ref().expect("models")[0].clone();
        own["slug"] = json!("gpt-of-desk");
        models.expect("models").push(own);
        let model = json!({"instanceId": "codex", "model": "gpt-of-desk"});
        config["settings"]["defaultModelSelection"] = model;
        main.set_config(&config);
    });
    settle(&mut runtime);
    assert_eq!(model(&runtime), "gpt-of-desk");
    poll(&mut runtime);
    answer(&mut runtime, "env-desk", RESOURCES, load(0.9));
    poll(&mut runtime);
    assert_eq!(shown(&runtime), "Desk");
    assert_eq!(model(&runtime), "gpt-of-desk");
}

#[test]
fn load_moves_no_thread_to_a_machine_without_its_model() {
    let mut runtime = scene("spread");
    servers_of_several_models(&mut runtime, Some("claude-sonnet-5-5"));
    defaults_of_their_own(&mut runtime);
    poll(&mut runtime);
    answer(&mut runtime, "env-desk", RESOURCES, load(0.9));
    poll(&mut runtime);
    assert_eq!(shown(&runtime), "Desk");
    assert_eq!(model(&runtime), "claude-sonnet-5-5");
    assert_eq!(label(&runtime), "Auto balance");
}

#[test]
fn several_chosen_models_go_along_to_the_other_machine() {
    let mut runtime = scene("spread");
    servers_of_several_models(&mut runtime, None);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        main.toggle_model("claudeAgent", "claude-sonnet-5-5");
    });
    let chosen = several(&runtime);
    assert_eq!(chosen.len(), 2);
    run_on_tower(&mut runtime);
    assert_eq!(several(&runtime), chosen);
}

#[test]
fn a_model_that_the_other_machine_does_not_have_is_named() {
    for of_several in [false, true] {
        let mut runtime = scene("spread");
        servers_of_several_models(&mut runtime, Some("claude-sonnet-5-5"));
        runtime.update(move |app, _| {
            let main = app.main_mut().expect("main");
            if of_several {
                main.toggle_model("claudeAgent", "claude-sonnet-5-5");
            } else {
                main.choose_model("claudeAgent", "claude-sonnet-5-5");
            }
        });
        run_on_tower(&mut runtime);
        assert_ne!(model(&runtime), "claude-sonnet-5-5");
        assert!(several(&runtime).is_empty(), "{:?}", several(&runtime));
        let said = said(&runtime);
        let named = |one: &String| one.contains("does not have claude-sonnet-5-5");
        assert!(said.iter().any(named), "of several {of_several}: {said:?}");
    }
}

/// Else the message would go out on another account without a word.
#[test]
fn a_model_whose_account_the_project_has_off_on_the_other_machine_is_named() {
    for of_several in [false, true] {
        let mut runtime = scene("spread");
        servers_of_several_models(&mut runtime, None);
        runtime.update(move |app, _| {
            let tower = main_of(app, "env-tower");
            let mut config = tower.server_config().value().clone();
            for project in &tower.view.shell.projects {
                config["settings"]["projectSettingsOverrides"][&project.id]["providerInstances"]
                    ["claudeAgent"] = json!({"enabled": false});
            }
            tower.set_config(&config);
            let main = app.main_mut().expect("main");
            if of_several {
                main.toggle_model("claudeAgent", "claude-sonnet-5-5");
            } else {
                main.choose_model("claudeAgent", "claude-sonnet-5-5");
            }
        });
        run_on_tower(&mut runtime);
        assert!(several(&runtime).is_empty(), "{:?}", several(&runtime));
        let said = said(&runtime);
        let named = |one: &String| one.contains("is off for this project here");
        assert!(said.iter().any(named), "of several {of_several}: {said:?}");
    }
}

/// As the web app, which takes the chosen model of the other account (`requestedDraft`).
#[test]
fn a_chosen_model_moves_to_the_account_of_its_program_that_the_project_has_on_there() {
    // Off for the project alone, or for the whole machine, whose server then says so too.
    for machine in [false, true] {
        moves_to_the_other_account(machine);
    }
}

fn moves_to_the_other_account(machine: bool) {
    let mut runtime = scene("spread");
    servers_of_several_models(&mut runtime, None);
    runtime.update(move |app, _| {
        let tower = main_of(app, "env-tower");
        let mut config = tower.server_config().value().clone();
        let providers = config["providers"].as_array_mut().expect("providers");
        let mut work = providers[0].clone();
        assert_eq!(work["instanceId"], "claudeAgent");
        work["instanceId"] = json!("claude_work");
        providers.push(work);
        let settings = &mut config["settings"];
        settings["providerInstances"]["claude_work"] =
            json!({"driver": "claudeAgent", "enabled": true});
        settings["defaultModelSelection"] =
            json!({"instanceId": "claudeAgent", "model": "claude-sonnet-5-5"});
        if machine {
            settings["providerInstances"]["claudeAgent"] =
                json!({"driver": "claudeAgent", "enabled": false});
            config["providers"][0]["enabled"] = json!(false);
        } else {
            for project in &tower.view.shell.projects {
                settings["projectSettingsOverrides"][&project.id]["providerInstances"] =
                    json!({"claudeAgent": {"enabled": false}});
            }
        }
        tower.set_config(&config);
        let main = app.main_mut().expect("main");
        main.choose_model("claudeAgent", "claude-opus-5-5");
        main.choose_option("effort", "high".into());
    });
    run_on_tower(&mut runtime);
    let main = runtime.state.main().expect("the main screen");
    let shown = main.selection().expect("a model").into_owned();
    assert_eq!(shown.instance_id, "claude_work");
    assert_eq!(shown.model, "claude-opus-5-5");
    let effort = shown.options.iter().find(|one| one.id == "effort");
    assert_eq!(effort.map(|one| &one.value), Some(&json!("high")));
    let said = said(&runtime);
    let named = |one: &String| one.contains("is off for this project here");
    assert!(said.iter().any(named), "{said:?}");
}

#[test]
fn an_account_that_the_other_machine_does_not_have_is_said_to_be_missing() {
    let mut runtime = scene("spread");
    servers_of_several_models(&mut runtime, None);
    runtime.update(|app, _| {
        let desk = main_of(app, "env-desk");
        let mut config = desk.server_config().value().clone();
        let providers = config["providers"].as_array_mut().expect("providers");
        let mut work = providers[0].clone();
        work["instanceId"] = json!("claude_work");
        providers.push(work);
        config["settings"]["providerInstances"]["claude_work"] =
            json!({"driver": "claudeAgent", "enabled": true});
        desk.set_config(&config);
        let main = app.main_mut().expect("main");
        main.choose_model("claude_work", "claude-opus-5-5");
    });
    run_on_tower(&mut runtime);
    let said = said(&runtime);
    let named = |one: &String| one.contains("does not have the account of");
    assert!(said.iter().any(named), "{said:?}");
}

/// As in the web app, where the draft keeps what its words link to.
#[test]
fn comments_and_linked_things_go_along_to_the_other_machine() {
    let mut runtime = scene("spread");
    refs(&mut runtime, "env-desk");
    let thread = runtime.state.main().expect("main").view.shell.threads[0].clone();
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("main");
        talia_native::diff_scenes::kept_comment(main, "Why 900 metres?");
        let link = talia_native_client::forks::aside::link(&thread.title, &thread.id);
        main.draft.insert(&format!(" and {link}"));
    });
    settle(&mut runtime);
    run_on_tower(&mut runtime);
    refs(&mut runtime, "env-tower");
    send(&mut runtime);
    no_commands(&mut runtime, "env-tower");
    let started = asked(&mut runtime, "env-tower", "orchestration.launchThread");
    let (_, payload) = started
        .first()
        .unwrap_or_else(|| panic!("{:?}", said(&runtime)));
    let payload = payload.to_string();
    assert!(payload.contains("Why 900 metres?"), "{payload}");
    assert!(payload.contains(r#""kind":"thread""#), "{payload}");
    assert!(
        payload.contains(r#""environmentId":"env-desk""#),
        "{payload}"
    );
}

/// A comment that is not added yet has no way to the other machine: the thread stays.
#[test]
fn a_comment_being_written_keeps_the_new_thread_where_it_is() {
    let mut runtime = scene("spread");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        talia_native::diff_scenes::writing_comment(main, "half a thought");
    });
    settle(&mut runtime);
    runtime.update(|app, tx| app.choose_machine("env-tower", tx));
    settle(&mut runtime);
    poll(&mut runtime);
    assert_eq!(shown(&runtime), "Desk");
    let said = said(&runtime);
    assert!(
        said.iter()
            .any(|one| one.starts_with("Finish or cancel your comment")),
        "{said:?}"
    );
}

/// The server that is asked for the words is this one: the thread stays until they are there.
#[test]
fn a_new_thread_is_not_moved_by_hand_before_its_spoken_words_are_written() {
    let mut runtime = scene("spread");
    let mic = crate::raw_audio::armed(&mut runtime);
    let main = runtime.state.main_mut().expect("the main screen");
    let mut config = main.server_config().value().clone();
    let heard = talia_native::dictation_scenes::config();
    config["environment"]["capabilities"] = heard["environment"]["capabilities"].clone();
    main.set_config(&config);
    let openai = talia_native_client::dictation::Provider::Openai;
    talia_native::dictation_scenes::offered(main, false, vec![openai]);
    poll(&mut runtime);
    runtime.state.main_mut().expect("main").press_dictation();
    settle(&mut runtime);
    poll(&mut runtime);
    assert_eq!(mic.open.get(), 1);
    let choose = |runtime: &mut Runtime<App>| {
        runtime.update(|app, tx| app.choose_machine("env-tower", tx));
        settle(runtime);
        poll(runtime);
    };
    // While it records, and while the words are written down.
    choose(&mut runtime);
    assert_eq!(shown(&runtime), "Desk");
    assert_eq!(mic.open.get(), 1);
    let waits = |one: &String| one.starts_with("Wait for the words of your recording.");
    let said_then = said(&runtime);
    assert!(said_then.iter().any(waits), "{said_then:?}");
    runtime.state.main_mut().expect("main").finish_dictation();
    choose(&mut runtime);
    assert_eq!(shown(&runtime), "Desk");
    let main = runtime.state.main_mut().expect("main");
    let words = talia_native_client::dictation::Heard::Transcript("sound it".to_owned());
    talia_native::dictation_scenes::told(main, words);
    settle(&mut runtime);
    poll(&mut runtime);
    // Refused, not moved by hand: the machine is still the app's to choose, and takes the words.
    loads(&mut runtime, 0.9, 0.1);
    assert_eq!(shown(&runtime), "Tower");
    assert_eq!(self::words(&runtime), "sound it");
}

/// A computer that was just set up beside one that has a project: "Desk" with nothing on it and
/// "Tower" with the first of its projects alone, whose id this is.
pub(crate) fn only_tower_has_a_project(runtime: &mut Runtime<App>) -> String {
    // Every tab of "Desk" is closed, so that no thread is open there. After the last one the
    // window goes on to "Tower", and comes back.
    runtime.update(|app, _| app.set_balancing(false));
    for _ in 0..4 {
        if main_of(&mut runtime.state, "env-desk")
            .thread_id()
            .is_none()
        {
            break;
        }
        letter(runtime, 'w');
        runtime.update(|app, tx| app.switch_machine("env-desk", tx));
        settle(runtime);
    }
    runtime.update(|app, _| {
        let desk = main_of(app, "env-desk");
        let shell = Arc::make_mut(&mut desk.view.shell);
        shell.projects.clear();
        shell.threads.clear();
        let shell = Arc::make_mut(&mut main_of(app, "env-tower").view.shell);
        shell.projects.truncate(1);
    });
    settle(runtime);
    assert_eq!(shown(runtime), "Desk");
    assert_eq!(main_of(&mut runtime.state, "env-desk").thread_id(), None);
    let tower = main_of(&mut runtime.state, "env-tower");
    tower.view.shell.projects[0].id.clone()
}

/// The project of the new thread on the window.
fn new_thread_project(runtime: &Runtime<App>) -> Option<&str> {
    let draft = runtime.state.main()?.new_draft()?;
    Some(&draft.row.project_id)
}

fn press_new_thread(runtime: &mut Runtime<App>) {
    runtime.click("new-thread");
    settle(runtime);
}

/// `handleNewThreadClick`: the one project there can be is where it starts, also where another
/// machine has it. By the button, with Shift, and by the keys of `chat.new` and `chat.newLocal`.
#[test]
fn new_thread_starts_in_the_only_project_when_another_machine_has_it() {
    let key = |runtime: &mut Runtime<App>, letter: char, shift: bool| {
        let mods = Mods { shift, ..primary() };
        runtime.key(KeyEvent {
            key: Key::Command(letter),
            mods,
        });
        settle(runtime);
    };
    for way in ["button", "shift", "mod+n", "mod+shift+o", "mod+shift+n"] {
        let mut runtime = scene("spread");
        let project = only_tower_has_a_project(&mut runtime);
        match way {
            "button" => press_new_thread(&mut runtime),
            "shift" => {
                shift(&mut runtime, true);
                press_new_thread(&mut runtime);
                shift(&mut runtime, false);
            }
            "mod+n" => key(&mut runtime, 'n', false),
            "mod+shift+o" => key(&mut runtime, 'o', true),
            _ => key(&mut runtime, 'n', true),
        }
        assert_eq!(shown(&runtime), "Tower", "{way}");
        assert_eq!(new_thread_project(&runtime), Some(&*project), "{way}");
        assert!(runtime.find("palette").is_none(), "{way}");
        assert!(runtime.find("add-dialog").is_none(), "{way}");
    }
}

/// The folder of threads without a project counts as one (`groupScratchProjects`).
#[test]
fn new_thread_starts_without_a_project_where_another_machine_has_only_that() {
    let mut runtime = scene("spread");
    let project = only_tower_has_a_project(&mut runtime);
    runtime.update(|app, _| {
        let tower = main_of(app, "env-tower");
        let mut config = tower.server_config().value().clone();
        config["scratchWorkspaceRoot"] = json!(tower.view.shell.projects[0].workspace_root);
        tower.set_config(&config);
    });
    settle(&mut runtime);
    press_new_thread(&mut runtime);
    assert_eq!(shown(&runtime), "Tower");
    assert_eq!(new_thread_project(&runtime), Some(&*project));
    assert!(runtime.state.main().expect("main").draft_is_scratch());
}

/// With "Desk" filtered out, the one project of the machines the list shows is where it starts.
#[test]
fn new_thread_starts_in_the_only_project_the_filter_on_machines_leaves() {
    let mut runtime = scene("spread");
    runtime.update(|app, _| {
        app.set_balancing(false);
        let shell = Arc::make_mut(&mut main_of(app, "env-tower").view.shell);
        shell.projects.truncate(1);
        show_servers(app, vec!["env-desk".to_owned()]);
    });
    settle(&mut runtime);
    let tower = main_of(&mut runtime.state, "env-tower");
    let project = tower.view.shell.projects[0].id.clone();
    press_new_thread(&mut runtime);
    assert_eq!(shown(&runtime), "Tower");
    assert_eq!(new_thread_project(&runtime), Some(&*project));
}

/// "Tower" with one project that "Desk" has no copy of, and the filter on it.
fn filter_on_a_project_of_tower(runtime: &mut Runtime<App>) -> String {
    runtime.update(|app, _| {
        app.set_balancing(false);
        let tower = main_of(app, "env-tower");
        let shell = Arc::make_mut(&mut tower.view.shell);
        shell.projects.truncate(1);
        let project = Arc::make_mut(&mut shell.projects[0]);
        project.title = "Buoy".to_owned();
        project.repository_identity = None;
        let id = project.id.clone();
        tower.set_scope(vec![id], 0);
    });
    settle(runtime);
    let tower = main_of(&mut runtime.state, "env-tower");
    tower.view.shell.projects[0].id.clone()
}

/// `resolveScopedNewThreadProjectRef`: a filter on one project says where, also when it is on
/// another machine and this one has projects of its own.
#[test]
fn new_thread_starts_in_the_project_of_the_filter_on_another_machine() {
    let mut runtime = scene("spread");
    let project = filter_on_a_project_of_tower(&mut runtime);
    let here = new_thread_project(&runtime)
        .expect("one is open")
        .to_owned();
    // With Shift it is begun where the open one is, whatever the filter says.
    shift(&mut runtime, true);
    press_new_thread(&mut runtime);
    shift(&mut runtime, false);
    assert_eq!(shown(&runtime), "Desk");
    assert_eq!(new_thread_project(&runtime), Some(&*here));

    let mut runtime = scene("spread");
    let again = filter_on_a_project_of_tower(&mut runtime);
    press_new_thread(&mut runtime);
    assert!(runtime.find("palette").is_none());
    assert_eq!(shown(&runtime), "Tower");
    assert_eq!(new_thread_project(&runtime), Some(&*again));
    assert_eq!(again, project);

    // And on a machine that has nothing of its own.
    let mut runtime = scene("spread");
    only_tower_has_a_project(&mut runtime);
    let project = filter_on_a_project_of_tower(&mut runtime);
    press_new_thread(&mut runtime);
    assert_eq!(shown(&runtime), "Tower");
    assert_eq!(new_thread_project(&runtime), Some(&*project));
}

/// A filter on a project here and one there does not say which, so it is asked.
#[test]
fn new_thread_asks_where_the_filter_has_a_project_of_each_machine() {
    let mut runtime = scene("spread");
    filter_on_a_project_of_tower(&mut runtime);
    let here = new_thread_project(&runtime)
        .expect("one is open")
        .to_owned();
    runtime.update(|app, _| {
        main_of(app, "env-desk").set_scope(vec![here], 0);
    });
    settle(&mut runtime);
    press_new_thread(&mut runtime);
    assert!(runtime.find("palette").is_some());
    assert_eq!(shown(&runtime), "Desk");
}

/// With Shift it is begun where the open one is, also with a filter on another project here.
#[test]
fn new_thread_with_shift_skips_a_filter_on_this_machine() {
    let mut runtime = scene("spread");
    runtime.update(|app, _| app.set_balancing(false));
    let here = new_thread_project(&runtime)
        .expect("one is open")
        .to_owned();
    let desk = main_of(&mut runtime.state, "env-desk");
    let mut projects = desk.view.shell.projects.iter();
    let other = projects.find(|one| one.id != here).expect("a second");
    let other = other.id.clone();
    runtime.update(|app, _| {
        main_of(app, "env-desk").set_scope(vec![other], 0);
    });
    settle(&mut runtime);
    shift(&mut runtime, true);
    press_new_thread(&mut runtime);
    shift(&mut runtime, false);
    assert_eq!(new_thread_project(&runtime), Some(&*here));
}

/// `defaultProjectFallbackReadyAtom`: a list that has not arrived is not one with nothing in it,
/// so no other machine is gone to.
#[test]
fn new_thread_stays_while_the_list_of_this_machine_has_not_arrived() {
    for way in ["button", "mod+shift+n"] {
        let mut runtime = scene("spread");
        only_tower_has_a_project(&mut runtime);
        runtime.update(|app, _| {
            let desk = main_of(app, "env-desk");
            Arc::make_mut(&mut desk.view.shell).loaded = false;
        });
        settle(&mut runtime);
        match way {
            "button" => press_new_thread(&mut runtime),
            _ => {
                let mods = Mods {
                    shift: true,
                    ..primary()
                };
                runtime.key(KeyEvent {
                    key: Key::Command('n'),
                    mods,
                });
                settle(&mut runtime);
            }
        }
        assert_eq!(shown(&runtime), "Desk", "{way}");
        let tower = main_of(&mut runtime.state, "env-tower");
        assert!(tower.new_draft().is_none(), "{way}");
    }
}

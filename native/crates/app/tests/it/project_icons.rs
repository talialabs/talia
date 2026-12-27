//! One icon for all copies of a project, with two machines: "Desk" is shown, "Tower" beside it.

use std::path::Path;
use std::sync::Arc;

use rune::{Pixels, Runtime};
use serde_json::{Value, json};
use talia_native::app::{App, Main, Server};
use talia_native::{SIZE, scenes};
use talia_native_client::attached::File;
use talia_native_client::connection::State as Connection;
use talia_native_client::wire::Project;
use talia_native_client::{Action, Event, NOT_REACHED, Refusal};

use crate::{FRAME, scene_with, settle};

const DESK: &str = "env-desk";
const TOWER: &str = "env-tower";

fn tick(runtime: &mut Runtime<App>) {
    runtime.update(|app, tx| {
        talia_native::app::poll(app, 0.0, tx);
    });
    runtime.frame(FRAME);
    settle(runtime);
}

fn open(folder: &Path) -> Runtime<App> {
    let clock = || scenes::NOW;
    let mut runtime = scene_with(folder.to_owned(), "icons-two-machines", SIZE, clock);
    tick(&mut runtime);
    runtime
}

fn on<T>(runtime: &mut Runtime<App>, server: &str, act: impl FnOnce(&mut Main) -> T) -> T {
    let main = match server {
        DESK => runtime.state.main_mut(),
        _ => runtime.state.scripted_aside(server),
    };
    act(main.expect("the screen"))
}

fn actions(main: &Main) -> &[Action] {
    match &main.server {
        Server::Scripted(actions) => actions,
        Server::Live(_) => panic!("a scene has no server"),
    }
}

const PICTURE: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8">
<rect width="8" height="8" fill="#c02"/></svg>"##;

/// The number of the call that last asked for the icon of the lighthouse.
fn asked(main: &Main) -> u64 {
    let number = actions(main).iter().rev().find_map(|action| match action {
        Action::Call { number, call } if call.method == "assets.createUrl" => {
            let cwd = call.payload["resource"]["cwd"].as_str()?;
            cwd.ends_with("/light").then_some(*number)
        }
        _ => None,
    });
    number.expect("the icon was asked for")
}

/// The server found this icon for its lighthouse, at `source`, and says when it changed or not.
fn found(
    runtime: &mut Runtime<App>,
    server: &str,
    version: &str,
    source: &str,
    changed: Option<i64>,
) {
    on(runtime, server, |main| {
        let number = asked(main);
        let mut answer = json!({
            "relativeUrl": format!("/api/assets/a/v1-{version}.svg"), "sourcePath": source,
        });
        if let Some(changed) = changed {
            answer["sourceChangedAt"] = json!(changed);
        }
        let before = actions(main).len();
        main.heard(Event::Answered {
            number,
            answer: Ok(answer),
        });
        let fetch = actions(main)[before..]
            .iter()
            .find_map(|action| match action {
                Action::Fetch { number, decode, .. } => Some((*number, *decode)),
                _ => None,
            });
        if let Some((number, decode)) = fetch {
            let file = Ok(File {
                decoded: decode(PICTURE),
                bytes: Arc::from(PICTURE),
            });
            main.heard(Event::Fetched { number, file });
        }
    });
    tick(runtime);
}

fn change(runtime: &mut Runtime<App>, server: &str, act: impl FnOnce(&mut Project)) {
    on(runtime, server, |main| {
        let shell = Arc::make_mut(&mut main.view.shell);
        let mut projects = shell.projects.iter_mut();
        let project = projects.find(|one| one.workspace_root.ends_with("/light"));
        act(Arc::make_mut(project.expect("the lighthouse")));
    });
    tick(runtime);
}

/// What the lighthouse is drawn with on Desk and on Tower: whose picture, the emoji that was chosen,
/// or `letters`.
fn drawn(runtime: &mut Runtime<App>) -> [String; 2] {
    let of = [DESK, TOWER].map(|server| {
        on(runtime, server, |main| {
            let mut projects = main.view.shell.projects.iter();
            let project = projects.find(|one| one.workspace_root.ends_with("/light"));
            let project = project.expect("the lighthouse");
            let own = main.project_picture(project).map(Pixels::signature);
            (main.drawn_icon(project), own)
        })
    });
    let whose = |icon: &Option<Result<Pixels, Value>>| match icon {
        None => "letters".to_owned(),
        Some(Err(chosen)) => chosen["emoji"].as_str().expect("an emoji").to_owned(),
        Some(Ok(pixels)) => {
            let found = of
                .iter()
                .position(|(_, own)| *own == Some(pixels.signature()));
            [OLD, NEW][found.expect("a picture of one of them")].to_owned()
        }
    };
    [whose(&of[0].0), whose(&of[1].0)]
}

/// This field of every change of a project that was sent to the server.
fn given(runtime: &mut Runtime<App>, server: &str, field: &str) -> Vec<Value> {
    on(runtime, server, |main| {
        let sent = actions(main).iter().filter_map(|action| match action {
            Action::Call { call, .. } if call.method == "projects.mutate" => {
                Some(call.payload[field].clone())
            }
            _ => None,
        });
        sent.collect()
    })
}

fn both(icon: &str) -> [String; 2] {
    [icon.to_owned(), icon.to_owned()]
}

/// The picture that Desk's server found, whose checkout is mostly the older one.
const OLD: &str = "desk";
/// Tower's.
const NEW: &str = "tower";

#[test]
fn every_copy_has_the_icon_of_the_newest_file() {
    let folder = tempfile::tempdir().expect("a folder");
    let mut runtime = open(folder.path());
    assert_eq!(drawn(&mut runtime), both("letters"));
    found(&mut runtime, DESK, OLD, "favicon.svg", Some(100));
    // Also the one whose server has not answered yet, or has no icon.
    assert_eq!(drawn(&mut runtime), both(OLD));
    found(&mut runtime, TOWER, NEW, "public/icon.svg", Some(200));
    assert_eq!(drawn(&mut runtime), both(NEW));
}

#[test]
fn nothing_changes_while_machines_go_and_come_or_at_the_next_start() {
    let folder = tempfile::tempdir().expect("a folder");
    let mut runtime = open(folder.path());
    found(&mut runtime, DESK, OLD, "favicon.svg", Some(100));
    found(&mut runtime, TOWER, NEW, "favicon.svg", Some(200));
    let connect = |runtime: &mut Runtime<App>, to: Connection| {
        on(runtime, TOWER, |main| main.view.connection = to);
        tick(runtime);
    };
    connect(&mut runtime, Connection::Connecting { failures: 3 });
    assert_eq!(drawn(&mut runtime), both(NEW));
    connect(&mut runtime, Connection::Connected { failures: 0 });
    assert_eq!(drawn(&mut runtime), both(NEW));

    // Drawn before any server has answered, and the same after each.
    let mut runtime = open(folder.path());
    assert_eq!(drawn(&mut runtime), both(NEW));
    found(&mut runtime, DESK, OLD, "favicon.svg", Some(100));
    assert_eq!(drawn(&mut runtime), both(NEW));
    // Git was too slow this time: the time that is known of the same file stands.
    found(&mut runtime, TOWER, NEW, "favicon.svg", None);
    assert_eq!(drawn(&mut runtime), both(NEW));
}

#[test]
fn without_times_each_keeps_its_own_and_one_without_counts_as_the_oldest() {
    let folder = tempfile::tempdir().expect("a folder");
    let mut runtime = open(folder.path());
    found(&mut runtime, DESK, OLD, "favicon.svg", None);
    assert_eq!(drawn(&mut runtime), [OLD, "letters"].map(str::to_owned));
    found(&mut runtime, TOWER, NEW, "favicon.svg", None);
    assert_eq!(drawn(&mut runtime), [OLD, NEW].map(str::to_owned));
    // Tower is updated and says it now, of the same file.
    on(&mut runtime, TOWER, |main| {
        main.view.connection = Connection::Connecting { failures: 1 };
    });
    tick(&mut runtime);
    on(&mut runtime, TOWER, |main| {
        main.view.connection = Connection::Connected { failures: 0 };
    });
    tick(&mut runtime);
    found(&mut runtime, TOWER, NEW, "favicon.svg", Some(1));
    assert_eq!(drawn(&mut runtime), both(NEW));
}

#[test]
fn a_chosen_icon_goes_before_newer_files_and_two_stay_as_they_are() {
    let folder = tempfile::tempdir().expect("a folder");
    let mut runtime = open(folder.path());
    found(&mut runtime, DESK, OLD, "favicon.svg", Some(100));
    found(&mut runtime, TOWER, NEW, "favicon.svg", Some(200));
    let emoji = |emoji: &str| Some(json!({"kind": "emoji", "emoji": emoji}));
    change(&mut runtime, DESK, |one| one.project_icon = emoji("🚀"));
    assert_eq!(drawn(&mut runtime), both("🚀"));
    change(&mut runtime, TOWER, |one| one.project_icon = emoji("🐟"));
    assert_eq!(drawn(&mut runtime), ["🚀", "🐟"].map(str::to_owned));
    // One that was put away gives its icon to none.
    change(&mut runtime, DESK, |one| one.project_icon = None);
    assert_eq!(drawn(&mut runtime), both("🐟"));
    change(&mut runtime, TOWER, |one| one.archived = true);
    assert_eq!(drawn(&mut runtime), [OLD, "🐟"].map(str::to_owned));
}

/// Chosen for both, but the old checkout does not have the file and shows what it finds.
#[test]
fn a_chosen_file_that_one_checkout_lacks_is_shown_for_both() {
    let folder = tempfile::tempdir().expect("a folder");
    let mut runtime = open(folder.path());
    for server in [DESK, TOWER] {
        let file = Some("art/mark.svg".to_owned());
        change(&mut runtime, server, |one| one.favicon_path = file);
    }
    found(&mut runtime, DESK, OLD, "favicon.svg", Some(900));
    found(&mut runtime, TOWER, NEW, "art/mark.svg", Some(200));
    assert_eq!(drawn(&mut runtime), both(NEW));
}

#[test]
fn another_folder_of_the_repository_and_checkouts_kept_apart_have_their_own() {
    let folder = tempfile::tempdir().expect("a folder");
    let mut runtime = open(folder.path());
    found(&mut runtime, DESK, OLD, "favicon.svg", Some(100));
    found(&mut runtime, TOWER, NEW, "favicon.svg", Some(200));
    let own = [OLD, NEW].map(str::to_owned);
    on(&mut runtime, DESK, |main| {
        main.keep_preference("sidebarProjectGroupingMode", json!("separate"));
    });
    tick(&mut runtime);
    assert_eq!(drawn(&mut runtime), own);
    on(&mut runtime, DESK, |main| {
        main.keep_preference("sidebarProjectGroupingMode", json!("repository"));
    });
    tick(&mut runtime);
    assert_eq!(drawn(&mut runtime), both(NEW));
    change(&mut runtime, TOWER, |one| {
        let identity = one.repository_identity.as_mut().expect("a repository");
        identity.root_path = Some("/srv".to_owned());
    });
    assert_eq!(drawn(&mut runtime), own);
}

/// The page shows Tower's icon, so that is the one the button gives to both.
#[test]
fn the_button_gives_the_icon_that_is_shown() {
    let folder = tempfile::tempdir().expect("a folder");
    let mut runtime = open(folder.path());
    let fish = json!({"kind": "emoji", "emoji": "🐟"});
    let icon = Some(fish.clone());
    change(&mut runtime, TOWER, |one| one.project_icon = icon);
    on(&mut runtime, DESK, |main| {
        main.set_up_project("desk-light");
        main.use_icon_everywhere();
    });
    tick(&mut runtime);
    for server in [DESK, TOWER] {
        let sent = given(&mut runtime, server, "projectIcon");
        assert_eq!(sent, std::slice::from_ref(&fish), "{server}");
    }
}

/// The file was moved in the repository: the newest found icon is shown, and the choice is kept.
#[test]
fn the_button_keeps_a_chosen_file_that_no_checkout_has() {
    let folder = tempfile::tempdir().expect("a folder");
    let mut runtime = open(folder.path());
    for server in [DESK, TOWER] {
        let file = Some("art/mark.svg".to_owned());
        change(&mut runtime, server, |one| one.favicon_path = file);
    }
    found(&mut runtime, DESK, OLD, "favicon.svg", Some(100));
    found(&mut runtime, TOWER, NEW, "favicon.svg", Some(200));
    assert_eq!(drawn(&mut runtime), both(NEW));
    on(&mut runtime, DESK, |main| {
        main.set_up_project("desk-light");
        main.use_icon_everywhere();
    });
    tick(&mut runtime);
    for server in [DESK, TOWER] {
        let sent = given(&mut runtime, server, "faviconPath");
        assert_eq!(sent, [json!("art/mark.svg")], "{server}");
    }
}

/// Desk's connection comes back, so its icons are asked for again, and it answers with this.
fn answered(runtime: &mut Runtime<App>, answer: Result<Value, &str>) {
    let before = on(runtime, DESK, |main| asked(main));
    for to in [
        Connection::Connecting { failures: 1 },
        Connection::Connected { failures: 0 },
    ] {
        on(runtime, DESK, |main| main.view.connection = to);
        tick(runtime);
    }
    on(runtime, DESK, |main| {
        let number = asked(main);
        assert_ne!(number, before, "asked for again");
        let answer = answer.map_err(|tag| Refusal {
            tag: tag.to_owned(),
            text: "MADE-UP".to_owned(),
        });
        main.heard(Event::Answered { number, answer });
    });
    tick(runtime);
}

#[test]
fn an_icon_stays_until_the_server_says_that_there_is_none() {
    // The address both servers give for a project without an icon file, and the refusal for a file that
    // was found and cannot be served.
    let missing = json!({"relativeUrl": "/api/assets/a/project-favicon-missing"});
    for none in [Ok(missing), Err("AssetProjectFaviconNotFoundError")] {
        let folder = tempfile::tempdir().expect("a folder");
        let mut runtime = open(folder.path());
        found(&mut runtime, DESK, OLD, "favicon.svg", Some(100));
        for tag in [
            "AssetProjectFaviconInspectionError",
            "AssetProjectFaviconResolutionError",
            NOT_REACHED,
        ] {
            answered(&mut runtime, Err(tag));
            assert_eq!(drawn(&mut runtime), both(OLD), "after {tag}");
            // Nor is the copy on this device gone.
            let mut next = open(folder.path());
            assert_eq!(drawn(&mut next), both(OLD), "after {tag}");
        }
        answered(&mut runtime, none.clone());
        assert_eq!(drawn(&mut runtime), both("letters"), "after {none:?}");
        let mut next = open(folder.path());
        assert_eq!(drawn(&mut next), both("letters"), "after {none:?}");
    }
}

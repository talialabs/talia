//! One icon for all copies of a project, with two machines: "Desk" is shown, "Tower" beside it. With
//! three there is "Quay" too. And that every place that shows a project shows that icon.

use std::collections::{BTreeSet, HashMap};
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
const QUAY: &str = "env-quay";

fn tick(runtime: &mut Runtime<App>) {
    runtime.update(|app, tx| {
        talia_native::app::poll(app, 0.0, tx);
    });
    runtime.frame(FRAME);
    settle(runtime);
    // As if the app were closed after each: these tests start another one on the same folder.
    runtime.state.keep_icons();
}

fn open(folder: &Path) -> Runtime<App> {
    open_scene(folder, "icons-two-machines")
}

fn open_scene(folder: &Path, name: &str) -> Runtime<App> {
    let clock = || scenes::NOW;
    let mut runtime = scene_with(folder.to_owned(), name, SIZE, clock);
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
    found_as(runtime, server, &format!("v1-{version}"), source, changed);
}

/// As [`found`], with this name for the version of the file.
fn found_as(
    runtime: &mut Runtime<App>,
    server: &str,
    revision: &str,
    source: &str,
    changed: Option<i64>,
) {
    on(runtime, server, |main| {
        let number = asked(main);
        let mut answer = json!({
            "relativeUrl": format!("/api/assets/a/{revision}.svg"), "sourcePath": source,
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
fn a_removed_machine_takes_its_icons_with_it() {
    let folder = tempfile::tempdir().expect("a folder");
    let mut runtime = open(folder.path());
    let places = [DESK, TOWER].map(|server| {
        let place = format!("https://{server}.example.test");
        on(&mut runtime, server, |main| main.origin.clone_from(&place));
        found(&mut runtime, server, server, "/a/favicon.svg", None);
        place
    });
    let kept = || {
        let file = talia_native_client::Store::new(folder.path().to_owned()).icons_file();
        let text = std::fs::read_to_string(file).expect("the icons");
        places.each_ref().map(|place| text.contains(place))
    };
    assert_eq!(kept(), [true, true]);
    runtime.update(|app, tx| app.remove_machine(TOWER, tx));
    settle(&mut runtime);
    tick(&mut runtime);
    assert_eq!(kept(), [true, false]);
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

/// The digests of two pictures' files.
const LAMP: char = '5';
const BUOY: char = 'b';

/// Somebody chose this picture of the machine's disk, and its server answers with it.
fn picks(runtime: &mut Runtime<App>, server: &str, path: &str, digest: char) {
    change(runtime, server, |one| {
        one.favicon_path = Some(path.to_owned());
    });
    let (_, name) = path.rsplit_once('/').expect("a path");
    let name = name.strip_suffix(".svg").expect("an svg");
    let revision = format!("v{}-{name}", digest.to_string().repeat(64));
    found_as(runtime, server, &revision, path, None);
}

/// Whose own picture the lighthouse of each of the three is drawn with.
fn three(runtime: &mut Runtime<App>) -> [&'static str; 3] {
    let all = [DESK, TOWER, QUAY];
    let of = all.map(|server| {
        on(runtime, server, |main| {
            let mut projects = main.view.shell.projects.iter();
            let project = projects.find(|one| one.workspace_root.ends_with("/light"));
            let project = project.expect("the lighthouse");
            let drawn = main.drawn_icon(project).map(|one| one.expect("a picture"));
            let own = main.project_picture(project).map(Pixels::signature);
            (drawn.map(|one| one.signature()), own)
        })
    });
    of.map(|(drawn, _)| {
        let Some(drawn) = drawn else { return "letters" };
        let whose = of.iter().position(|(_, own)| *own == Some(drawn));
        all[whose.expect("a picture of one of them")]
    })
}

fn leaves(runtime: &mut Runtime<App>, server: &str) {
    on(runtime, server, |main| {
        main.view.connection = Connection::Connecting { failures: 3 };
    });
    tick(runtime);
}

/// Everything that is written on the screen.
fn written(runtime: &Runtime<App>) -> String {
    let all = runtime.elements().into_iter().filter_map(|one| one.text);
    all.collect::<Vec<_>>().join("\n")
}

/// The project's page on Desk; all three servers can keep a picture.
fn open_page(runtime: &mut Runtime<App>) {
    for (server, name) in [(DESK, "Desk"), (TOWER, "Tower"), (QUAY, "Quay")] {
        on(runtime, server, |main| {
            let mut config = main.server_config().value().clone();
            config["environment"]["capabilities"]["projectIconUploads"] = json!(true);
            config["environment"]["label"] = json!(name);
            main.set_config(&config);
        });
    }
    on(runtime, DESK, |main| main.set_up_project("desk-light"));
    tick(runtime);
}

/// One picture that lies elsewhere on each disk is one choice, and the third machine has it too.
#[test]
fn the_same_picture_at_two_paths_is_drawn_for_a_machine_without_one() {
    let folder = tempfile::tempdir().expect("a folder");
    let scene = "icons-three-machines";
    let mut runtime = open_scene(folder.path(), scene);
    picks(&mut runtime, TOWER, "/Users/keeper/icons/lamp.svg", LAMP);
    picks(&mut runtime, QUAY, "/home/keeper/icons/lamp.svg", LAMP);
    let [desk, tower, quay] = three(&mut runtime);
    assert_eq!([tower, quay], [TOWER, QUAY], "each has its own file");
    assert!([TOWER, QUAY].contains(&desk), "{desk}");
    for away in [TOWER, QUAY] {
        leaves(&mut runtime, away);
        assert_eq!(three(&mut runtime), [desk, tower, quay]);
    }

    // From what this device kept: nobody has answered at this start.
    for away in [TOWER, QUAY] {
        let mut runtime = open_scene(folder.path(), scene);
        for (server, path) in [
            (TOWER, "/Users/keeper/icons/lamp.svg"),
            (QUAY, "/home/keeper/icons/lamp.svg"),
        ] {
            change(&mut runtime, server, |one| {
                one.favicon_path = Some(path.to_owned());
            });
        }
        leaves(&mut runtime, away);
        assert_eq!(three(&mut runtime), [desk, tower, quay]);
    }
}

/// The settings say it is one icon, and name a machine only when its picture is a different one.
#[test]
fn the_settings_know_the_same_picture_at_two_paths() {
    let folder = tempfile::tempdir().expect("a folder");
    let mut runtime = open_scene(folder.path(), "icons-three-machines");
    picks(&mut runtime, TOWER, "/Users/keeper/icons/lamp.svg", LAMP);
    picks(&mut runtime, QUAY, "/home/keeper/icons/lamp.svg", LAMP);
    open_page(&mut runtime);
    let page = written(&runtime);
    assert!(page.contains("icons/lamp.svg."), "{page}");
    assert!(!page.contains("Another icon on"), "{page}");
    assert!(page.contains("Chosen on Tower and Quay only."), "{page}");
    // A machine with a different one is named.
    picks(&mut runtime, DESK, "/work/icons/buoy.svg", BUOY);
    let page = written(&runtime);
    assert!(page.contains("Another icon on Tower and Quay."), "{page}");
    picks(&mut runtime, DESK, "/work/icons/lamp.svg", LAMP);
    let page = written(&runtime);
    assert!(!page.contains("Another icon on"), "{page}");
    assert!(runtime.find("icon-everywhere").is_none());
}

/// Two really different ones: each keeps its own, and the third has one of them, always the same.
#[test]
fn a_machine_without_an_icon_has_the_same_one_of_two_chosen_ones_at_every_start() {
    // The two servers answer in either order.
    for servers in [[TOWER, QUAY], [QUAY, TOWER]] {
        let folder = tempfile::tempdir().expect("a folder");
        let scene = "icons-three-machines";
        let mut runtime = open_scene(folder.path(), scene);
        let digest = |server: &str| if server == TOWER { BUOY } else { LAMP };
        // The path is the same: it is the file that counts.
        let path = "/home/keeper/icons/mark.svg";
        for server in servers {
            picks(&mut runtime, server, path, digest(server));
        }
        let shown = [TOWER, TOWER, QUAY];
        assert_eq!(three(&mut runtime), shown);
        for away in servers {
            leaves(&mut runtime, away);
            assert_eq!(three(&mut runtime), shown);
        }

        let mut runtime = open_scene(folder.path(), scene);
        for server in servers {
            change(&mut runtime, server, |one| {
                one.favicon_path = Some(path.to_owned());
            });
        }
        assert_eq!(three(&mut runtime), shown);
        // The button gives the one that is shown and not the other at the same path.
        open_page(&mut runtime);
        on(&mut runtime, DESK, Main::use_icon_everywhere);
        let asked = |runtime: &mut Runtime<App>, server: &str| {
            on(runtime, server, |main| {
                let all = actions(main).iter();
                all.filter(|one| matches!(one, Action::Call { call, .. } if call.method == "assets.createUrl"))
                    .count()
            })
        };
        let before = [TOWER, QUAY].map(|server| asked(&mut runtime, server));
        tick(&mut runtime);
        let after = [TOWER, QUAY].map(|server| asked(&mut runtime, server));
        assert_eq!(after, [before[0] + 1, before[1]]);

        // An icon that was found for it is its own.
        let mut runtime = open_scene(folder.path(), scene);
        for server in servers {
            picks(&mut runtime, server, path, digest(server));
        }
        found(&mut runtime, DESK, OLD, "favicon.svg", None);
        assert_eq!(three(&mut runtime), [DESK, TOWER, QUAY]);
    }
}

/// This server's connection comes back, so its icons are asked for again, and it answers with this.
fn answered(runtime: &mut Runtime<App>, server: &str, answer: Result<Value, &str>) {
    let before = on(runtime, server, |main| asked(main));
    for to in [
        Connection::Connecting { failures: 1 },
        Connection::Connected { failures: 0 },
    ] {
        on(runtime, server, |main| main.view.connection = to);
        tick(runtime);
    }
    on(runtime, server, |main| {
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
            answered(&mut runtime, DESK, Err(tag));
            assert_eq!(drawn(&mut runtime), both(OLD), "after {tag}");
            // Nor is the copy on this device gone.
            let mut next = open(folder.path());
            assert_eq!(drawn(&mut next), both(OLD), "after {tag}");
        }
        answered(&mut runtime, DESK, none.clone());
        assert_eq!(drawn(&mut runtime), both("letters"), "after {none:?}");
        let mut next = open(folder.path());
        assert_eq!(drawn(&mut next), both("letters"), "after {none:?}");
    }
}

/// The other machines have a chosen picture for as long as the one it was chosen on.
#[test]
fn a_chosen_picture_is_lent_until_its_server_says_that_there_is_none() {
    let folder = tempfile::tempdir().expect("a folder");
    let mut runtime = open_scene(folder.path(), "icons-three-machines");
    picks(&mut runtime, TOWER, "/Users/keeper/icons/lamp.svg", LAMP);
    assert_eq!(three(&mut runtime), [TOWER; 3]);
    answered(
        &mut runtime,
        TOWER,
        Err("AssetProjectFaviconInspectionError"),
    );
    assert_eq!(three(&mut runtime), [TOWER; 3]);
    let missing = json!({"relativeUrl": "/api/assets/a/project-favicon-missing"});
    answered(&mut runtime, TOWER, Ok(missing));
    assert_eq!(three(&mut runtime), ["letters"; 3]);
}

/// The words in the element whose path ends with this key: of an icon the emoji or the letters.
pub(crate) fn words_in(runtime: &Runtime<App>, key: &str) -> Vec<String> {
    let all = runtime.elements();
    let end = format!("/{key}");
    let of = all
        .iter()
        .find(|one| one.path == key || one.path.ends_with(&end))
        .unwrap_or_else(|| panic!("no {key}"));
    let [left, top, wide, high] = of.rect;
    let within = |[x, y, w, h]: [f32; 4]| {
        let (x, y) = (x + w / 2.0, y + h / 2.0);
        x >= left && x <= left + wide && y >= top && y <= top + high
    };
    { all.iter() }
        .filter(|one| !one.exiting && within(one.rect))
        .filter_map(|one| one.text.clone())
        .collect()
}

const FISH: &str = "🐟";

fn has_fish(runtime: &Runtime<App>, key: &str) -> bool {
    words_in(runtime, key).iter().any(|one| one == FISH)
}

/// What an icon is painted with, in the element whose path ends with this key: of a picture the
/// colour most of it has, of anything else its colour. An empty box has nothing.
fn painted(runtime: &mut Runtime<App>, key: &str) -> BTreeSet<String> {
    let end = format!("/{key}");
    let all = runtime.elements();
    let mut of = all.iter();
    let of = of.find(|one| one.path == key || one.path.ends_with(&end));
    painted_in(runtime, of.unwrap_or_else(|| panic!("no {key}")).rect)
}

fn painted_in(runtime: &mut Runtime<App>, rect: [f32; 4]) -> BTreeSet<String> {
    let [left, top, wide, high] = rect;
    let nodes: Vec<[f32; 2]> = { runtime.spatial_nodes().iter() }
        .map(|node| node.offset)
        .collect();
    let paint = runtime.paint_buffers_mut();
    let within = paint.instances.iter().filter(|one| {
        let moved = match usize::from(one.spatial_id()) {
            0 => [0.0; 2],
            node => nodes.get(node).copied().unwrap_or_default(),
        };
        let [x, y, w, h] = one.rect;
        let (x, y) = (x + moved[0] + w / 2.0, y + moved[1] + h / 2.0);
        x >= left && x <= left + wide && y >= top && y <= top + high
    });
    within
        .filter_map(|one| {
            if format!("{:?}", one.kind()) != "Some(Image)" {
                let shown = one.fill[3] > 0.0;
                return shown.then(|| format!("colour {:.2?}", one.fill));
            }
            let page = &paint.images.pages[one.params[0] as usize];
            let [x, y, w, h] = one.uv.map(|at| at as usize);
            let mut colours: HashMap<[u8; 4], usize> = HashMap::new();
            for line in y..y + h {
                let from = (line * page.width as usize + x) * 4;
                for texel in page.data()[from..from + w * 4].as_chunks::<4>().0 {
                    if texel[3] > 0 {
                        *colours.entry(*texel).or_default() += 1;
                    }
                }
            }
            let most = { colours.into_iter() }.max_by_key(|(colour, count)| (*count, *colour))?;
            Some(format!("picture {:?}", most.0))
        })
        .collect()
}

/// Only the pictures of [`painted`].
fn pictures(painted: BTreeSet<String>) -> BTreeSet<String> {
    let pictures = painted.into_iter();
    pictures.filter(|one| one.starts_with("picture")).collect()
}

/// The button has the icon of each of these cards, and nothing else.
fn button_is_as(runtime: &mut Runtime<App>, cards: &[&str]) -> BTreeSet<String> {
    let button = painted(runtime, BUTTON);
    assert!(!button.is_empty(), "the button is empty");
    let cards: Vec<BTreeSet<String>> = { cards.iter() }
        .map(|card| painted(runtime, card))
        .collect();
    for one in &button {
        assert!(
            cards.iter().any(|card| card.contains(one)),
            "{one}: {cards:?}"
        );
    }
    for card in cards {
        assert!(!card.is_disjoint(&button), "{card:?}: {button:?}");
    }
    button
}

/// The button beside the search that narrows the list.
const BUTTON: &str = "project-list";

/// What the projects on the button are drawn with, by the server and the project it goes by.
fn on_the_button(runtime: &mut Runtime<App>) -> Vec<(String, String)> {
    let main = runtime.state.main().expect("the screen");
    let scoped = runtime.state.scoped(main);
    let stands: Vec<(String, String)> = { scoped.iter() }
        .map(|one| (one.stands.0.to_string(), one.stands.1.clone()))
        .collect();
    let icons = stands.iter().map(|(server, id)| {
        let icon = on(runtime, server, |main| {
            let mut projects = main.view.shell.projects.iter();
            let project = projects.find(|one| one.id == *id).expect("the project");
            match main.drawn_icon(project) {
                Some(Ok(pixels)) => format!("picture {:?}", pixels.signature()),
                Some(Err(chosen)) => chosen.to_string(),
                None => "letters".to_owned(),
            }
        });
        (id.clone(), icon)
    });
    icons.collect()
}

#[test]
fn the_button_that_narrows_the_list_has_the_icon_of_the_threads_card() {
    let folder = tempfile::tempdir().expect("a folder");
    let mut runtime = open_scene(folder.path(), "icons-one-chosen");
    // The list calls it by its repository, which is the title of no project.
    let main = runtime.state.main().expect("the screen");
    assert_eq!(runtime.state.scoped(main)[0].name, "keeper/Lighthouse");
    let shown = on_the_button(&mut runtime);
    assert_eq!(shown.len(), 1);
    assert!(shown[0].1.starts_with("picture"), "{shown:?}");
    assert_eq!(words_in(&runtime, BUTTON), Vec::<String>::new());
    let cards = ["desk-t1/card", "tower-t1/card"];
    let picture = button_is_as(&mut runtime, &cards);
    assert_eq!(pictures(picture.clone()).len(), 1, "{picture:?}");
    for (icon, words) in [
        (json!({"kind": "emoji", "emoji": FISH}), FISH),
        (
            json!({"kind": "monogram", "text": "QX", "color": "teal"}),
            "QX",
        ),
    ] {
        for server in [DESK, TOWER] {
            let icon = Some(icon.clone());
            change(&mut runtime, server, |one| one.project_icon = icon);
        }
        assert_eq!(words_in(&runtime, BUTTON), [words]);
        for card in cards {
            let on_card = words_in(&runtime, card);
            assert!(on_card.iter().any(|one| one == words), "{on_card:?}");
        }
    }
    let anchor = json!({"kind": "lucide", "name": "anchor", "color": "teal"});
    change(&mut runtime, DESK, |one| one.project_icon = Some(anchor));
    assert_eq!(words_in(&runtime, BUTTON), Vec::<String>::new());
    assert!(on_the_button(&mut runtime)[0].1.contains("anchor"));
    let anchor = button_is_as(&mut runtime, &["desk-t1/card"]);
    assert!(anchor.is_disjoint(&picture), "{anchor:?}");
}

#[test]
fn the_button_has_the_icons_of_two_projects() {
    let folder = tempfile::tempdir().expect("a folder");
    let mut runtime = open_scene(folder.path(), "icons-two-chosen-dark");
    let shown = on_the_button(&mut runtime);
    assert_eq!(shown.len(), 2);
    assert!({ shown.iter() }.all(|one| one.1.starts_with("picture")));
    assert_ne!(shown[0].1, shown[1].1);
    assert_eq!(words_in(&runtime, BUTTON), Vec::<String>::new());
    let button = button_is_as(&mut runtime, &["desk-t1/card", "desk-t2/card"]);
    assert_eq!(pictures(button).len(), 2);
}

/// Also while that machine is away: this device keeps its list and its icons.
#[test]
fn the_button_has_the_icon_of_a_project_that_only_another_machine_has() {
    let folder = tempfile::tempdir().expect("a folder");
    let mut runtime = open_scene(folder.path(), "icons-elsewhere-chosen");
    let shown = on_the_button(&mut runtime);
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0].0, "tower-tide");
    assert!(shown[0].1.starts_with("picture"), "{shown:?}");
    assert_eq!(words_in(&runtime, BUTTON), Vec::<String>::new());
    let button = button_is_as(&mut runtime, &["tower-t3/card"]);
    assert_eq!(pictures(button.clone()).len(), 1);
    on(&mut runtime, TOWER, |main| {
        main.view.connection = Connection::Connecting { failures: 3 };
    });
    tick(&mut runtime);
    assert_eq!(on_the_button(&mut runtime), shown);
    assert_eq!(words_in(&runtime, BUTTON), Vec::<String>::new());
    assert_eq!(painted(&mut runtime, BUTTON), button);
}

/// All projects of the shown server have the fish.
pub(crate) fn give_fish(runtime: &mut Runtime<App>) {
    let main = runtime.state.main_mut().expect("the screen");
    for one in &mut Arc::make_mut(&mut main.view.shell).projects {
        Arc::make_mut(one).project_icon = Some(json!({"kind": "emoji", "emoji": FISH}));
    }
    settle(runtime);
}

#[test]
fn every_list_that_names_a_project_has_its_icon() {
    for (name, press, places) in [
        ("archive", None, vec!["archived-project-p1"]),
        ("move-thread", None, vec!["move-list"]),
        (
            "issues-filter-labels",
            Some("filter-projects"),
            vec!["project:p1", "project:p2"],
        ),
        (
            "pulls-filter-labels",
            Some("pulls-project"),
            vec!["pull-project:p1", "pull-project:p2"],
        ),
        (
            "project-filter",
            None,
            vec!["scope-option-project:p1", BUTTON],
        ),
    ] {
        let mut runtime = crate::scene(name);
        give_fish(&mut runtime);
        if let Some(press) = press {
            runtime.click(press);
            settle(&mut runtime);
        }
        for place in places {
            assert!(has_fish(&runtime, place), "{name}: {place}");
        }
    }
}

/// Two messages and a thread are found: each has the icon of its project.
#[test]
fn every_row_of_a_search_in_the_palette_has_the_icon_of_its_project() {
    let mut runtime = crate::scene("palette-search");
    give_fish(&mut runtime);
    let words = words_in(&runtime, "palette-list");
    let fish = words.iter().filter(|one| *one == FISH).count();
    assert_eq!(fish, 3, "{words:?}");
}

/// The words on the screen that begin so: where they are, and what the row they are in was kept by.
fn row_of(runtime: &Runtime<App>, begins: &str) -> ([f32; 4], Option<(String, u64)>) {
    let mut all = runtime.elements().into_iter();
    let one = all.find(|one| {
        one.text
            .as_ref()
            .is_some_and(|text| text.starts_with(begins))
    });
    let one = one.unwrap_or_else(|| panic!("no words {begins:?}"));
    (one.rect, one.memo)
}

/// The rows of a conversation are kept. Those that name a thread are drawn again when its
/// project's icon comes or changes, and no others.
#[test]
fn a_thread_that_messages_name_has_the_icon_its_project_has_now() {
    const NAMED: [&str; 2] = ["Go on from", "It is told in"];
    const PLAIN: [&str; 2] = ["Then paint", "The door is red"];
    let folder = tempfile::tempdir().expect("a folder");
    let mut runtime = open_scene(folder.path(), "icons-in-words");
    let kept = |runtime: &Runtime<App>| PLAIN.map(|begins| row_of(runtime, begins).1);
    let shown = |runtime: &mut Runtime<App>| {
        let [sent, answer] = NAMED.map(|begins| {
            let (rect, _) = row_of(runtime, begins);
            pictures(painted_in(runtime, rect))
        });
        assert_eq!(sent, answer, "the message and the answer");
        assert_eq!(sent.len(), 1, "{sent:?}");
        sent
    };
    let plain = kept(&runtime);
    assert!(plain.iter().all(Option::is_some), "{plain:?}");
    let letters = shown(&mut runtime);

    found(&mut runtime, DESK, OLD, "favicon.svg", Some(100));
    let picture = shown(&mut runtime);
    assert_ne!(picture, letters);
    let card = painted(&mut runtime, "desk-t1/card");
    assert!(picture.is_subset(&card), "{picture:?}: {card:?}");
    assert_eq!(kept(&runtime), plain);

    let anchor = json!({"kind": "lucide", "name": "anchor", "color": "teal"});
    change(&mut runtime, DESK, |one| one.project_icon = Some(anchor));
    let chosen = shown(&mut runtime);
    assert_ne!(chosen, picture);
    assert_ne!(chosen, letters);
    assert_eq!(kept(&runtime), plain);
}

/// The archive's answer may name a project that the list no longer has: its letters say which.
#[test]
fn an_archived_project_that_is_gone_from_the_list_has_its_letters() {
    let mut runtime = crate::scene("archive");
    let main = runtime.state.main_mut().expect("the screen");
    let shell = Arc::make_mut(&mut main.view.shell);
    shell.projects.retain(|one| one.id != "p2");
    settle(&mut runtime);
    let words = words_in(&runtime, "archived-project-p2");
    assert!(words.iter().any(|one| one == "HM"), "{words:?}");
}

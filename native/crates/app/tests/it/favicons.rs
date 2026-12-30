//! The projects' icon files kept on this device, and the icons of other sites, with a list in
//! place of a server.

use std::cell::Cell;
use std::path::PathBuf;
use std::sync::Arc;

use rune::Runtime;
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::{SIZE, scenes};
use talia_native_client::attached::{File, Source};
use talia_native_client::client::Event;
use talia_native_client::connection::State as Connection;
use talia_native_client::favicons::RENEW_AFTER_MS;
use talia_native_client::{Action, NOT_REACHED, Refusal};

use crate::window::actions;
use crate::{FRAME, scene_with, settle};

const PICTURE: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8">
<rect width="8" height="8" fill="#c02"/></svg>"##;

thread_local! {
    static CLOCK: Cell<i64> = const { Cell::new(scenes::NOW) };
}

fn open(folder: PathBuf, scene: &str) -> Runtime<App> {
    let mut runtime = scene_with(folder, scene, SIZE, || CLOCK.with(Cell::get));
    tick(&mut runtime);
    runtime
}

fn tick(runtime: &mut Runtime<App>) {
    runtime.update(|app, tx| {
        talia_native::app::poll(app, 0.0, tx);
    });
    runtime.frame(FRAME);
    settle(runtime);
}

fn hear(runtime: &mut Runtime<App>, event: Event) {
    runtime.update(|app, _| app.main_mut().expect("main").heard(event));
    tick(runtime);
}

fn calls(runtime: &Runtime<App>, method: &str, tag: &str) -> Vec<(u64, Value)> {
    let found = actions(runtime).iter().filter_map(|action| match action {
        Action::Call { number, call } if call.method == method => {
            let resource = &call.payload["resource"]["_tag"];
            (tag.is_empty() || resource == tag).then(|| (*number, call.payload.clone()))
        }
        _ => None,
    });
    found.collect()
}

fn answer(runtime: &mut Runtime<App>, number: u64, url: &str) {
    let answer = Ok(json!({ "relativeUrl": url }));
    hear(runtime, Event::Answered { number, answer });
}

/// The files that were asked for and where from.
fn fetches(runtime: &Runtime<App>) -> Vec<(u64, Source)> {
    let found = actions(runtime).iter().filter_map(|action| match action {
        Action::Fetch { number, source, .. } => Some((*number, source.clone())),
        _ => None,
    });
    found.collect()
}

fn deliver(runtime: &mut Runtime<App>, bytes: &[u8]) {
    let Some(&Action::Fetch { number, decode, .. }) = actions(runtime)
        .iter()
        .rfind(|action| matches!(action, Action::Fetch { .. }))
    else {
        panic!("a file was asked for");
    };
    let file = Ok(File {
        bytes: Arc::from(bytes),
        decoded: decode(bytes),
    });
    hear(runtime, Event::Fetched { number, file });
}

fn due(runtime: &Runtime<App>) -> Option<i64> {
    runtime.state.main().expect("main").icons_due()
}

/// The question for the project in this folder.
fn asked_for(runtime: &Runtime<App>, root: &str) -> u64 {
    let all = calls(runtime, "assets.createUrl", "project-favicon");
    let found = all
        .iter()
        .rfind(|(_, payload)| payload["resource"]["cwd"] == root);
    found
        .unwrap_or_else(|| panic!("{root} was not asked for: {all:?}"))
        .0
}

/// Whether the project in this folder is drawn with a picture.
fn pictured(runtime: &Runtime<App>, root: &str) -> bool {
    let main = runtime.state.main().expect("main");
    let mut projects = main.view.shell.projects.iter();
    let project = projects.find(|one| one.workspace_root == root);
    main.project_picture(project.expect("the project"))
        .is_some()
}

#[test]
fn a_projects_icon_is_asked_for_drawn_kept_and_renewed() {
    let folder = tempfile::tempdir().expect("a folder");
    let mut runtime = open(folder.path().to_owned(), "light");
    assert!(
        !pictured(&runtime, "/work/lighthouse"),
        "letters until the icon is here"
    );
    let lighthouse = asked_for(&runtime, "/work/lighthouse");
    let harbour = asked_for(&runtime, "/work/harbour-map");
    // Asked once, however often the app looks.
    tick(&mut runtime);
    assert_eq!(
        calls(&runtime, "assets.createUrl", "project-favicon").len(),
        2
    );

    // The scene's conversation has pictures of its own.
    let before = fetches(&runtime).len();
    answer(
        &mut runtime,
        harbour,
        "/api/assets/a/project-favicon-missing",
    );
    assert_eq!(fetches(&runtime).len(), before, "there is no file to get");
    answer(&mut runtime, lighthouse, "/api/assets/b/v1-favicon.svg");
    let last = fetches(&runtime).pop();
    assert!(matches!(
        last,
        Some((_, Source::Path(path))) if path == "/api/assets/b/v1-favicon.svg"
    ));
    deliver(&mut runtime, PICTURE);
    assert!(pictured(&runtime, "/work/lighthouse"));

    // After half an hour it asks again; the same version is not got again.
    CLOCK.with(|clock| clock.set(clock.get() + RENEW_AFTER_MS));
    tick(&mut runtime);
    let again = asked_for(&runtime, "/work/lighthouse");
    assert_ne!(again, lighthouse);
    assert!(
        pictured(&runtime, "/work/lighthouse"),
        "drawn while it asks"
    );
    let got = fetches(&runtime).len();
    answer(&mut runtime, again, "/api/assets/c/v1-favicon.svg");
    assert_eq!(fetches(&runtime).len(), got);

    runtime.state.keep_icons();
    // The next start draws it before the server has said anything.
    let runtime = open(folder.path().to_owned(), "light");
    assert!(pictured(&runtime, "/work/lighthouse"));
    assert!(!pictured(&runtime, "/work/harbour-map"));
}

/// What a start asks before there is a connection is sent when it opens. Asked anew then, each icon
/// was asked for twice, of every machine.
#[test]
fn an_icon_that_waits_for_the_connection_is_not_asked_for_twice() {
    let folder = tempfile::tempdir().expect("a folder");
    let mut runtime = open(folder.path().to_owned(), "light");
    let count =
        |runtime: &Runtime<App>| calls(runtime, "assets.createUrl", "project-favicon").len();
    let becomes = |runtime: &mut Runtime<App>, to: Connection| {
        runtime.state.main_mut().expect("main").view.connection = to;
        tick(runtime);
    };
    becomes(&mut runtime, Connection::Connecting { failures: 0 });
    becomes(&mut runtime, Connection::Connected { failures: 0 });
    assert_eq!(count(&runtime), 2);

    // One that was answered is asked for again over a new connection, as before.
    let lighthouse = asked_for(&runtime, "/work/lighthouse");
    answer(
        &mut runtime,
        lighthouse,
        "/api/assets/a/project-favicon-missing",
    );
    becomes(&mut runtime, Connection::Connecting { failures: 0 });
    becomes(&mut runtime, Connection::Connected { failures: 0 });
    assert_eq!(count(&runtime), 3);
}

/// A new connection asks again, but not while an answer is under way. If that one never comes, it was
/// not asked, and what is drawn may be old.
#[test]
fn an_icon_that_did_not_come_is_asked_for_again_after_a_reconnection() {
    let folder = tempfile::tempdir().expect("a folder");
    let mut runtime = open(folder.path().to_owned(), "light");
    let count =
        |runtime: &Runtime<App>| calls(runtime, "assets.createUrl", "project-favicon").len();
    let lighthouse = asked_for(&runtime, "/work/lighthouse");
    answer(&mut runtime, lighthouse, "/api/assets/b/v1-favicon.svg");
    let (number, _) = fetches(&runtime).pop().expect("the file is asked for");
    let failures = 0;
    for connection in [
        Connection::Connecting { failures },
        Connection::Connected { failures },
    ] {
        runtime.state.main_mut().expect("main").view.connection = connection;
        tick(&mut runtime);
    }
    assert_eq!(count(&runtime), 2, "one is under way");
    let refusal = Refusal {
        tag: NOT_REACHED.to_owned(),
        text: "The server was not reached.".to_owned(),
    };
    let file = Err(refusal);
    hear(&mut runtime, Event::Fetched { number, file });
    tick(&mut runtime);
    tick(&mut runtime);
    assert_eq!(count(&runtime), 3);
    assert_ne!(asked_for(&runtime, "/work/lighthouse"), lighthouse);
}

/// Each write is of the icons of all projects, so a start with many must not write for each of them.
#[test]
fn icons_that_come_together_are_written_once() {
    let folder = tempfile::tempdir().expect("a folder");
    let mut runtime = open(folder.path().to_owned(), "light");
    let roots = ["/work/lighthouse", "/work/harbour-map"];
    for root in roots {
        let number = asked_for(&runtime, root);
        answer(&mut runtime, number, "/api/assets/b/v1-favicon.svg");
        deliver(&mut runtime, PICTURE);
        assert!(pictured(&runtime, root));
    }
    assert_eq!(runtime.state.icon_writes(), 0, "more may come");
    CLOCK.with(|clock| clock.set(clock.get() + 1_000));
    tick(&mut runtime);
    tick(&mut runtime);
    assert_eq!(runtime.state.icon_writes(), 1);
    CLOCK.with(|clock| clock.set(clock.get() + 60_000));
    tick(&mut runtime);
    assert_eq!(runtime.state.icon_writes(), 1, "nothing is new");
    runtime.state.keep_icons();
    let next = open(folder.path().to_owned(), "light");
    assert!(roots.iter().all(|root| pictured(&next, root)));
}

#[test]
fn a_project_that_is_gone_wakes_nobody() {
    let folder = tempfile::tempdir().expect("a folder");
    let mut runtime = open(folder.path().to_owned(), "light");
    assert!(due(&runtime).is_some());
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        Arc::make_mut(&mut main.view.shell).projects.clear();
    });
    tick(&mut runtime);
    assert_eq!(due(&runtime), None);
}

#[test]
fn a_public_sites_icon_is_asked_of_the_service_and_a_private_host_is_not() {
    let folder = tempfile::tempdir().expect("a folder");
    let mut runtime = open(folder.path().to_owned(), "light");
    // The scene's conversation has pictures of its own.
    let before = fetches(&runtime).len();
    let look = |runtime: &mut Runtime<App>, address: &str| {
        let shown = runtime.state.site_icon(address).is_some();
        tick(runtime);
        shown
    };
    // Without a service nothing is asked: scenes and tests stay off the internet.
    assert!(!look(&mut runtime, "https://docs.rs/serde"));
    assert_eq!(fetches(&runtime).len(), before);

    runtime.state.ask_site_icons_of("http://127.0.0.1:9/icons");
    for private in [
        "http://localhost:3000/",
        "https://nas.lan/x",
        "http://10.0.0.1/",
    ] {
        assert!(!look(&mut runtime, private));
    }
    assert_eq!(fetches(&runtime).len(), before);
    assert!(!look(&mut runtime, "https://example.com:8443/a?b"));
    let asked = fetches(&runtime).split_off(before);
    let [(_, Source::Web(address))] = asked.as_slice() else {
        panic!("one picture: {asked:?}");
    };
    assert!(
        address.starts_with("http://127.0.0.1:9/icons?"),
        "{address}"
    );
    assert!(
        address.contains("url=http%3A%2F%2Fexample.com&"),
        "{address}"
    );
    deliver(&mut runtime, PICTURE);
    assert!(look(&mut runtime, "https://example.com/other"));
    assert_eq!(fetches(&runtime).len(), before + 1);
}

/// The questions for agents' icons: each one's number and address.
fn agents_asked(runtime: &Runtime<App>) -> Vec<(u64, String)> {
    let found = fetches(runtime).into_iter();
    found
        .filter_map(|(number, source)| match source {
            Source::AgentIcon(address) => Some((number, address)),
            _ => None,
        })
        .collect()
}

#[test]
fn an_agents_icon_is_asked_for_when_it_is_drawn_and_kept_on_the_device() {
    let folder = tempfile::tempdir().expect("a folder");
    let registry = "https://cdn.agentclientprotocol.com/registry/v1/latest/";
    let address = |id: &str| format!("{registry}{id}.svg");

    // A screen without an agent of the registry asks for none.
    let mut runtime = open(folder.path().to_owned(), "providers-second");
    tick(&mut runtime);
    assert_eq!(agents_asked(&runtime), []);

    let mut runtime = open(folder.path().to_owned(), "providers-add-registry");
    tick(&mut runtime);
    let asked = agents_asked(&runtime);
    let addresses: Vec<&str> = asked.iter().map(|(_, one)| one.as_str()).collect();
    assert_eq!(
        addresses,
        [address("goose"), address("auggie"), address("kimi")]
    );

    let decode = actions(&runtime).iter().find_map(|action| match action {
        Action::Fetch { number, decode, .. } if *number == asked[0].0 => Some(*decode),
        _ => None,
    });
    let decoded = decode.expect("the first question")(PICTURE);
    assert!(decoded.is_some(), "the file is a picture");
    let file = Ok(File {
        bytes: Arc::from(PICTURE),
        decoded,
    });
    hear(
        &mut runtime,
        Event::Fetched {
            number: asked[0].0,
            file,
        },
    );
    // Asked once, however often the app draws.
    tick(&mut runtime);
    assert_eq!(agents_asked(&runtime).len(), 3);

    // The next start has the one that came and asks for the others only.
    runtime.state.keep_icons();
    drop(runtime);
    let mut runtime = open(folder.path().to_owned(), "providers-add-registry");
    tick(&mut runtime);
    let addresses: Vec<String> = agents_asked(&runtime)
        .into_iter()
        .map(|(_, one)| one)
        .collect();
    assert_eq!(addresses, [address("auggie"), address("kimi")]);
}

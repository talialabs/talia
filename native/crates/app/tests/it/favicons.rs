//! Projects' own icons and the icons of other sites, with a list in place of a server.

use std::cell::Cell;
use std::path::PathBuf;
use std::sync::Arc;

use rune::Runtime;
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::{SIZE, scenes};
use talia_native_client::attached::{File, Source};
use talia_native_client::client::Event;
use talia_native_client::favicons::RENEW_AFTER_MS;
use talia_native_client::{Action, Refusal};

use crate::window::{actions, toasted};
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

fn has(runtime: &Runtime<App>, key: &str) -> bool {
    runtime.find(key).is_some()
}

fn click(runtime: &mut Runtime<App>, key: &str) {
    assert!(runtime.find(key).is_some(), "no {key}");
    runtime.click(key);
    tick(runtime);
}

#[test]
fn a_projects_icon_is_asked_for_drawn_kept_and_renewed() {
    let folder = tempfile::tempdir().expect("a folder");
    let mut runtime = open(folder.path().to_owned(), "light");
    assert!(
        !has(&runtime, "project-icon"),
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
    assert!(has(&runtime, "project-icon"));

    // After half an hour it asks again; the same version is not got again.
    CLOCK.with(|clock| clock.set(clock.get() + RENEW_AFTER_MS));
    tick(&mut runtime);
    let again = asked_for(&runtime, "/work/lighthouse");
    assert_ne!(again, lighthouse);
    let got = fetches(&runtime).len();
    answer(&mut runtime, again, "/api/assets/c/v1-favicon.svg");
    assert_eq!(fetches(&runtime).len(), got);

    // The next start draws it before the server has said anything.
    let runtime = open(folder.path().to_owned(), "light");
    assert!(has(&runtime, "project-icon"));
}

#[test]
fn a_file_is_chosen_from_the_projects_images_and_a_refusal_is_said() {
    let folder = tempfile::tempdir().expect("a folder");
    let mut runtime = open(folder.path().to_owned(), "light");
    runtime.update(|app, _| app.main_mut().expect("main").edit_project("p1"));
    tick(&mut runtime);
    click(&mut runtime, "choose-icon");
    let search = calls(&runtime, "projects.searchEntries", "");
    let (number, payload) = search.last().expect("a search").clone();
    assert_eq!(payload["cwd"], "/work/lighthouse");
    assert_eq!(payload["imageOnly"], true);
    assert_eq!(payload["kind"], "file");
    let entries =
        json!({"entries": [{"path": "art/lamp.svg", "kind": "file"}], "truncated": false});
    hear(
        &mut runtime,
        Event::Answered {
            number,
            answer: Ok(entries),
        },
    );
    let thumbnail = calls(&runtime, "assets.createUrl", "draft-workspace-file");
    let (number, payload) = thumbnail.last().expect("a thumbnail").clone();
    assert_eq!(payload["resource"]["path"], "art/lamp.svg");
    answer(&mut runtime, number, "/api/assets/d/lamp.svg");
    deliver(&mut runtime, PICTURE);
    assert!(has(&runtime, "thumbnail:art/lamp.svg"));

    click(&mut runtime, "icon-file:art/lamp.svg");
    assert!(!has(&runtime, "icon-picker"));
    let sent = calls(&runtime, "projects.mutate", "");
    let (number, payload) = sent.last().expect("a change").clone();
    assert_eq!(payload["type"], "project.update");
    assert_eq!(payload["projectId"], "p1");
    assert_eq!(payload["faviconPath"], "art/lamp.svg");
    assert_eq!(payload["projectIcon"], Value::Null);
    let answer = Err(Refusal {
        tag: String::new(),
        text: "The file is gone.".to_owned(),
    });
    hear(&mut runtime, Event::Answered { number, answer });
    let (title, text) = toasted(&runtime).expect("a notice");
    assert_eq!(title, "Failed to update project icon");
    assert_eq!(text, "The file is gone.");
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

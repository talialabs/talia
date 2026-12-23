//! The pictures of a pull request's page: a changed one in the diff and those of a comment.

use rune::Runtime;
use serde_json::{Value, json};
use talia_native::app::{App, Server};
use talia_native::pull_media_scenes::{ATTACHED, HEAD, OPEN};
use talia_native::viewer_scenes::serve;
use talia_native_client::attached::Source;
use talia_native_client::{Action, Event, Refusal};

use crate::pulls::{asked, press, says};
use crate::window::{actions, main_of};
use crate::{scene, settle};

/// Waits for a picture to be named: it is decoded on a thread of its own.
fn until(runtime: &mut Runtime<App>, words: &str) {
    let start = std::time::Instant::now();
    while !says(runtime, words) {
        assert!(start.elapsed().as_secs() < 30, "no {words}");
        std::thread::yield_now();
        runtime.update(|app, tx| {
            talia_native::app::poll(app, 0.0, tx);
        });
        settle(runtime);
    }
}

fn answer(runtime: &mut Runtime<App>) {
    serve(runtime.state.main_mut().expect("the main screen"));
    settle(runtime);
}

/// What was got of the web.
fn from_web(runtime: &Runtime<App>) -> Vec<String> {
    let fetches = actions(runtime).iter().filter_map(|action| match action {
        Action::Fetch {
            source: Source::Web(address),
            ..
        } => Some(address.clone()),
        _ => None,
    });
    fetches.collect()
}

fn resources(runtime: &Runtime<App>) -> Vec<Value> {
    let calls = asked(runtime, "assets.createUrl").into_iter();
    calls
        .map(|call| call["resource"].clone())
        .filter(|one| one["_tag"] == "github-media")
        .collect()
}

fn resource(url: &str) -> Value {
    json!({"_tag": "github-media", "cwd": "/work/lighthouse", "url": url,
        "repository": "Harbour/Lighthouse"})
}

#[test]
fn a_changed_picture_is_asked_of_the_server_at_the_head_and_shown() {
    let mut runtime = scene("pull-media-coming");
    settle(&mut runtime);
    let raw = format!("https://raw.githubusercontent.com/Harbour/Lighthouse/{HEAD}/art/lamp.png");
    assert!(resources(&runtime).contains(&resource(&raw)));
    assert!(says(&runtime, "Loading image\u{2026}"));
    assert!(!says(&runtime, "Binary file"));
    answer(&mut runtime);
    until(&mut runtime, "Preview art/lamp.png");
    assert!(!says(&runtime, "Loading image\u{2026}"));
    // Not asked again while it is here.
    let changed = resources(&runtime);
    let changed = changed.iter().filter(|one| **one == resource(&raw));
    assert_eq!(changed.count(), 1);
    press(&mut runtime, "image");
    let viewer = main_of(&runtime).viewer().expect("a viewer");
    assert_eq!(viewer.entry().name, "art/lamp.png");
    // It stands over the page of pull requests as over a thread.
    until(&mut runtime, "Copy image");
}

#[test]
fn the_pictures_of_a_comment_come_through_the_server_or_from_the_web() {
    let mut runtime = scene("pull-media-coming");
    settle(&mut runtime);
    // The comment stands under its line, further down.
    for _ in 0..3 {
        answer(&mut runtime);
    }
    until(&mut runtime, "Preview The lamp");
    until(&mut runtime, "Preview The shore");
    assert!(resources(&runtime).contains(&resource(ATTACHED)));
    // What loads by itself is not asked of the server.
    assert_eq!(from_web(&runtime), [OPEN]);
}

#[test]
fn a_picture_the_server_cannot_get_is_got_where_it_is() {
    let mut runtime = scene("pull-media-coming");
    settle(&mut runtime);
    let main = runtime.state.main_mut().expect("the main screen");
    let Server::Scripted(asked_of) = &main.server else {
        panic!("scripted");
    };
    let numbers: Vec<u64> = (asked_of.iter())
        .filter_map(|action| match action {
            Action::Call { number, call } if call.method == "assets.createUrl" => Some(*number),
            _ => None,
        })
        .collect();
    for number in numbers {
        let refusal = Refusal {
            // The class kept the tag of its old name.
            tag: "AssetGitHubMediaUrlValidationError".to_owned(),
            text: "No.".to_owned(),
        };
        main.heard(Event::Answered {
            number,
            answer: Err(refusal),
        });
    }
    settle(&mut runtime);
    let raw = format!("https://raw.githubusercontent.com/Harbour/Lighthouse/{HEAD}/art/lamp.png");
    assert!(
        from_web(&runtime).contains(&raw),
        "{:?}",
        from_web(&runtime)
    );
}

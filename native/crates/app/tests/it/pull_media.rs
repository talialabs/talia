//! The pictures of a pull request's page: a changed one in the diff and those of a comment.

use rune::Runtime;
use serde_json::{Value, json};
use talia_native::app::pull_code::Tab;
use talia_native::app::{App, Server};
use talia_native::pull_media_scenes::{ATTACHED, HEAD, OPEN, key};
use talia_native::viewer_scenes::serve;
use talia_native_client::attached::{File, MOVED, Source};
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
            source:
                Source::Media {
                    address,
                    served: false,
                    kind: false,
                },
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
            tag: "AssetSourceControlMediaUrlValidationError".to_owned(),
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

fn tell(runtime: &mut Runtime<App>, event: Event) {
    let main = runtime.state.main_mut().expect("the main screen");
    main.heard(event);
    settle(runtime);
}

/// Each asking for a picture's bytes, as its number, where it is asked and whether by the type.
fn got(runtime: &Runtime<App>) -> Vec<(u64, String, bool, bool)> {
    let fetches = actions(runtime).iter().filter_map(|action| match action {
        Action::Fetch {
            number,
            source:
                Source::Media {
                    address,
                    served,
                    kind,
                },
            ..
        } => Some((*number, address.clone(), *served, *kind)),
        _ => None,
    });
    fetches.collect()
}

/// Says where the server gives out every picture that was asked of it.
fn given(runtime: &mut Runtime<App>) {
    let numbers: Vec<u64> = actions(runtime)
        .iter()
        .filter_map(|action| match action {
            Action::Call { number, call } if call.method == "assets.createUrl" => Some(*number),
            _ => None,
        })
        .collect();
    for number in numbers {
        let answer = Ok(json!({"relativeUrl": "/api/assets/t/lamp.png"}));
        tell(runtime, Event::Answered { number, answer });
    }
}

fn refuse(runtime: &mut Runtime<App>, number: u64, tag: &str) {
    let file = Err(Refusal {
        tag: tag.to_owned(),
        text: "No.".to_owned(),
    });
    tell(runtime, Event::Fetched { number, file });
}

fn raw() -> String {
    format!("https://raw.githubusercontent.com/Harbour/Lighthouse/{HEAD}/art/lamp.png")
}

#[test]
fn a_picture_of_a_host_the_server_has_no_login_for_is_got_from_the_web() {
    let mut runtime = scene("pull-media-coming");
    settle(&mut runtime);
    given(&mut runtime);
    let served = got(&runtime);
    let (number, ..) = *served.iter().find(|one| one.2).expect("from the server");
    refuse(&mut runtime, number, MOVED);
    let web = got(&runtime);
    assert!(
        web.iter()
            .any(|(_, address, served, _)| !served && *address == raw()),
        "{web:?}"
    );
}

#[test]
fn a_picture_that_failed_is_not_asked_again_until_it_is_pressed() {
    let mut runtime = scene("pull-media-coming");
    settle(&mut runtime);
    given(&mut runtime);
    let first = got(&runtime);
    let served = first.iter().filter(|one| one.2);
    let numbers: Vec<u64> = served.map(|one| one.0).collect();
    assert!(!numbers.is_empty());
    for number in &numbers {
        refuse(&mut runtime, *number, "");
    }
    assert!(says(&runtime, "This image could not be loaded. Try again"));
    for _ in 0..3 {
        runtime.update(|app, tx| {
            talia_native::app::poll(app, 0.0, tx);
        });
        settle(&mut runtime);
    }
    assert_eq!(got(&runtime).len(), first.len());
    press(&mut runtime, "failed");
    given(&mut runtime);
    assert!(got(&runtime).len() > first.len());
    assert!(says(&runtime, "Loading image\u{2026}"));
}

#[test]
fn an_attachment_that_may_be_a_video_is_asked_by_its_type_first() {
    let mut runtime = scene("pull-media-coming");
    settle(&mut runtime);
    let clip = "https://pictures.invalid/clip";
    for (name, kind, whole) in [("a", "video/mp4", false), ("b", "image/png", true)] {
        let source = format!("{clip}-{name}");
        let main = runtime.state.main_mut().expect("the main screen");
        let wanted = key(main, &source);
        main.see_pull_pictures(name, &[wanted], std::slice::from_ref(&source));
        settle(&mut runtime);
        let asked: Vec<_> = got(&runtime)
            .into_iter()
            .filter(|one| one.1 == source)
            .collect();
        assert_eq!(asked.len(), 1);
        assert!(asked[0].3, "by its type");
        let file = Ok(File {
            bytes: kind.as_bytes().into(),
            decoded: None,
        });
        let number = asked[0].0;
        tell(&mut runtime, Event::Fetched { number, file });
        let after = got(&runtime);
        let fetched = after.iter().any(|one| one.1 == source && !one.3);
        assert_eq!(fetched, whole, "{kind}");
    }
}

#[test]
fn only_the_pictures_on_the_screen_are_got() {
    let mut runtime = scene("pull-media-coming");
    let comments: Vec<Value> = (0..40)
        .map(|number| {
            let body =
                format!("Look at this.\n\n![shot {number}](https://pictures.invalid/{number}.png)");
            json!({"id": format!("c{number}"), "kind": "comment", "author": {"login": "bea"},
                "body": body, "createdAt": format!("2026-12-20T15:{number:02}:00.000Z")})
        })
        .collect();
    runtime.update(|app, _| {
        talia_native::pull_timeline_scenes::open(app, false);
        let Some(main) = app.main_mut() else { return };
        let mut activity = talia_native::pull_timeline_scenes::activity();
        activity["comments"] = json!(comments);
        let detail = talia_native::pull_timeline_scenes::detail();
        talia_native::scenes::answer_pull(main, &detail, &activity);
        main.choose_pull_tab(Tab::Summary);
    });
    settle(&mut runtime);
    let asked: Vec<String> = got(&runtime)
        .into_iter()
        .map(|one| one.1)
        .filter(|address| address.starts_with("https://pictures.invalid/"))
        .collect();
    assert!(!asked.is_empty(), "none");
    assert!(asked.len() < 20, "{asked:?}");
}

/// Comments that all begin with one badge: a block is told apart by where it is, not by what it
/// shows, so those further down do not take the pictures of the ones on the screen.
#[test]
fn comments_that_begin_alike_each_get_their_pictures() {
    let mut runtime = scene("pull-media-coming");
    let comments: Vec<Value> = (0..30)
        .map(|number| {
            let shots: Vec<String> = (0..8)
                .map(|shot| format!("![](https://pictures.invalid/{number}-{shot}.png)"))
                .collect();
            let body = format!(
                "![](https://pictures.invalid/badge.png)\n\n{}",
                shots.join(" ")
            );
            json!({"id": format!("c{number}"), "kind": "comment", "author": {"login": "bea"},
                "body": body, "createdAt": format!("2026-12-20T15:{number:02}:00.000Z")})
        })
        .collect();
    runtime.update(|app, _| {
        talia_native::pull_timeline_scenes::open(app, false);
        let Some(main) = app.main_mut() else { return };
        let mut activity = talia_native::pull_timeline_scenes::activity();
        activity["comments"] = json!(comments);
        let detail = talia_native::pull_timeline_scenes::detail();
        talia_native::scenes::answer_pull(main, &detail, &activity);
        main.choose_pull_tab(Tab::Summary);
    });
    settle(&mut runtime);
    let mut answered = std::collections::HashSet::new();
    loop {
        let waiting: Vec<u64> = got(&runtime)
            .into_iter()
            .map(|one| one.0)
            .filter(|number| answered.insert(*number))
            .collect();
        if waiting.is_empty() {
            break;
        }
        for number in waiting {
            refuse(&mut runtime, number, "");
        }
    }
    let asked: Vec<String> = got(&runtime)
        .into_iter()
        .filter_map(|one| {
            let name = one.1.strip_prefix("https://pictures.invalid/")?;
            name.split_once('-').map(|(number, _)| number.to_owned())
        })
        .collect();
    assert!(!asked.is_empty(), "none");
    for number in &asked {
        let of_it = asked.iter().filter(|one| *one == number).count();
        assert_eq!(of_it, 8, "of comment {number}: {asked:?}");
    }
}

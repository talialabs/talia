//! The pictures of a pull request's page: a changed one in the diff and those of a comment.

use std::collections::HashSet;

use rune::Runtime;
use serde_json::{Value, json};
use talia_native::app::viewer::AREA;
use talia_native::app::{App, Main, Server};
use talia_native::pull_media_scenes::{ATTACHED, BELOW, HEAD, OPEN, key};
use talia_native::scenes::NOW;
use talia_native::viewer_scenes::serve;
use talia_native_client::attached::{File, MOVED, Source};
use talia_native_client::{Action, Event, Refusal};

use crate::pulls::{asked, press, says};
use crate::small_menus::{entries, right};
use crate::window::{actions, main_of};
use crate::{scene, scene_in, settle};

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

/// The pictures that are named `words`: where each is and how large. A cell has the name of the
/// picture in it, and is none.
fn drawn(runtime: &Runtime<App>, words: &str) -> Vec<[f32; 4]> {
    let all = runtime.elements().into_iter();
    let pictures = all.filter(|one| matches!(one.role, "button" | "link"));
    let named = pictures.filter(|one| one.accessible_name.as_deref() == Some(words));
    named.map(|one| one.rect).collect()
}

/// The one picture of that name.
fn shot(runtime: &Runtime<App>, name: &str) -> [f32; 4] {
    let found = drawn(runtime, &format!("Preview {name}"));
    assert_eq!(found.len(), 1, "{name}: {found:?}");
    found[0]
}

/// The screens of a description stand in tables, in links: each is drawn there, in its column and
/// at the size its tag gives it, as far as the page has room.
#[test]
fn the_pictures_in_an_html_table_are_drawn_in_their_columns() {
    let mut runtime = scene_in("pull-media-screens", (1400.0, 2400.0), || NOW);
    for name in ["Day After", "App Before", "App After", "Phone After"] {
        until(&mut runtime, &format!("Preview {name}"));
    }
    settle(&mut runtime);
    let shot = |name: &str| shot(&runtime, name);
    for side in ["Before", "After"] {
        let [app, phone] = ["App", "Phone"].map(|one| shot(&format!("{one} {side}")));
        assert!(app[0] + app[2] <= phone[0], "{app:?} {phone:?}");
        assert!((app[1] - phone[1]).abs() < 1.0, "{app:?} {phone:?}");
        assert!((app[2] - 180.0).abs() < 1.0, "{app:?}");
        assert!((app[2] / app[3] - 4.0 / 3.0).abs() < 0.05, "{app:?}");
        // The wide ones take the room of the page and no more.
        let day = shot(&format!("Day {side}"));
        assert!(day[2] > 300.0 && day[0] + day[2] < 1400.0, "{day:?}");
    }
    let [before, after] = ["App Before", "App After"].map(shot);
    assert!((before[0] - after[0]).abs() < 1.0, "one column");
    assert!(before[1] + before[3] <= after[1], "{before:?} {after:?}");
    // Its link leads to the picture itself, so a press shows it large.
    runtime.click_by_role("button", "Preview App Before");
    settle(&mut runtime);
    let viewer = main_of(&runtime).viewer().expect("a viewer");
    assert_eq!(viewer.entry().name, "App Before");
}

#[test]
fn the_pictures_in_a_line_are_drawn_beside_each_other() {
    let mut runtime = scene_in("pull-media-lines", (1400.0, 2400.0), || NOW);
    for name in [
        "Preview Old one",
        "Preview New one",
        "The run",
        "Preview Right",
    ] {
        until(&mut runtime, name);
    }
    settle(&mut runtime);
    for (one, other) in [("Old one", "New one"), ("Left", "Right")] {
        let (one, other) = (shot(&runtime, one), shot(&runtime, other));
        assert!((one[1] - other[1]).abs() < 1.0, "{one:?} {other:?}");
        assert!(one[0] + one[2] <= other[0], "{one:?} {other:?}");
    }
    assert!((shot(&runtime, "Left")[2] - 120.0).abs() < 1.0);
    // Those under the words stay in the page too.
    for name in ["Image 1", "Image 5"] {
        assert!(says(&runtime, name), "{name}");
    }
    for picture in drawn(&runtime, "Preview image") {
        assert!(picture[0] + picture[2] <= 1400.0, "{picture:?}");
    }
    // A link that leads elsewhere is followed.
    let run = drawn(&runtime, "The run, opens https://example.invalid/run");
    assert_eq!(run.len(), 1, "{run:?}");
}

/// Words under the pictures of a table widen no column at the cost of another's picture.
#[test]
fn pictures_with_words_under_them_share_the_room_of_a_table() {
    let mut runtime = scene_in("pull-media-said", (1400.0, 2400.0), || NOW);
    for side in ["Before", "After"] {
        until(&mut runtime, &format!("Preview Computer {side}"));
    }
    settle(&mut runtime);
    for side in ["Before", "After"] {
        let [app, phone, computer] =
            ["App", "Phone", "Computer"].map(|one| shot(&runtime, &format!("{one} {side}")));
        assert!(app[2] > 80.0, "{app:?}");
        for (one, other) in [(app, phone), (phone, computer)] {
            assert!((one[2] - other[2]).abs() < 1.0, "{one:?} {other:?}");
            assert!((one[1] - other[1]).abs() < 1.0, "{one:?} {other:?}");
            // The padding of both cells stays between them.
            assert!(one[0] + one[2] + 20.0 <= other[0], "{one:?} {other:?}");
        }
        assert!(computer[0] + computer[2] < 1380.0, "{computer:?}");
    }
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
    press(&mut runtime, "pull-picture:art/lamp.png:place");
    let viewer = main_of(&runtime).viewer().expect("a viewer");
    assert_eq!(viewer.entry().name, "art/lamp.png");
    // It stands over the page of pull requests as over a thread.
    // The viewer has it decoded anew, in its whole size, and only then it is there to press.
    answer(&mut runtime);
    until(&mut runtime, "art/lamp.png, zoomable image");
    right(&mut runtime, AREA);
    let offered = entries(&runtime);
    assert!(offered.iter().any(|one| one == "Copy image"), "{offered:?}");
    // No thread is shown, so there is no message to add it to.
    assert!(runtime.find("add-to-chat").is_none());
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
    assert!(says(
        &runtime,
        "Couldn't load the image \u{201c}lamp.png\u{201d}: No."
    ));
    for _ in 0..3 {
        runtime.update(|app, tx| {
            talia_native::app::poll(app, 0.0, tx);
        });
        settle(&mut runtime);
    }
    assert_eq!(got(&runtime).len(), first.len());
    press(&mut runtime, "late-retry");
    given(&mut runtime);
    assert!(got(&runtime).len() > first.len());
    // It says why until it is here.
    assert!(says(&runtime, "Retrying\u{2026}"));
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

/// The Summary tab of a pull request with these comments, in a window that shows its
/// conversation and not all of it; every picture that is asked for fails, so the next one is.
/// What was asked of `pictures.invalid`.
fn talked(comments: &[String]) -> Vec<String> {
    let mut runtime = scene_in("pull-media-coming", (1400.0, 2400.0), || NOW);
    let comments: Vec<Value> = (comments.iter().enumerate())
        .map(|(number, body)| {
            json!({"id": format!("c{number}"), "kind": "issue-comment", "author": {"login": "bea"},
                "body": body, "createdAt": "2026-12-20T15:00:00.000Z"})
        })
        .collect();
    runtime.update(|app, _| {
        let mut activity = talia_native::pull_media_scenes::activity();
        activity["comments"] = json!(comments);
        activity["reviewThreads"] = json!([]);
        let mut detail = talia_native::pull_media_scenes::detail();
        detail["body"] = "Short.".into();
        talia_native::pull_media_scenes::said(app, false, &detail, &activity);
    });
    settle(&mut runtime);
    let mut answered = HashSet::new();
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
    got(&runtime)
        .into_iter()
        .filter_map(|one| {
            let name = one.1.strip_prefix("https://pictures.invalid/")?;
            Some(name.to_owned())
        })
        .collect()
}

#[test]
fn only_the_pictures_on_the_screen_are_got() {
    let comments: Vec<String> = (0..200)
        .map(|number| format!("Look.\n\n![](https://pictures.invalid/{number}.png)"))
        .collect();
    let asked = talked(&comments);
    assert!(!asked.is_empty(), "none");
    assert!(asked.len() < 150, "{}", asked.len());
}

/// Comments that all begin with one badge: a block is told apart by where it is, not by what it
/// shows, so those further down do not take the pictures of the ones on the screen. All on one
/// line, so that none of them is past where a long comment is cut.
#[test]
fn comments_that_begin_alike_each_get_their_pictures() {
    let comments: Vec<String> = (0..100)
        .map(|number| {
            let shots: Vec<String> = (0..4)
                .map(|shot| format!("![](https://pictures.invalid/{number}-{shot}.png)"))
                .collect();
            format!(
                "![](https://pictures.invalid/badge.png) {}",
                shots.join(" ")
            )
        })
        .collect();
    let asked = talked(&comments);
    let of: Vec<&str> = (asked.iter())
        .filter_map(|name| name.split_once('-').map(|(number, _)| number))
        .collect();
    assert!(!of.is_empty(), "none of {asked:?}");
    for number in &of {
        let shots = of.iter().filter(|one| *one == number).count();
        assert_eq!(shots, 4, "of comment {number}: {asked:?}");
    }
}

/// Each turn of the window's work is done for every server on it, and lets go only of what no
/// window shows: not of the other server's pictures.
#[test]
fn two_servers_beside_each_other_keep_their_pictures() {
    let mut runtime = scene("pull-media-two-servers");
    let here = |runtime: &Runtime<App>| {
        let desk = main_of(runtime);
        let tower = runtime.state.machines.parked("env-tower").expect("Tower");
        [desk, tower].map(|main| main.pull_media.ready(&key(main, OPEN)).is_some())
    };
    let start = std::time::Instant::now();
    while here(&runtime) != [true, true] {
        assert!(start.elapsed().as_secs() < 30, "{:?}", here(&runtime));
        std::thread::yield_now();
        runtime.update(|app, tx| {
            talia_native::app::poll(app, 0.0, tx);
        });
        settle(&mut runtime);
    }
    for _ in 0..3 {
        runtime.update(|app, tx| {
            talia_native::app::poll(app, 0.0, tx);
        });
        settle(&mut runtime);
    }
    assert_eq!(here(&runtime), [true, true]);
    assert!(main_of(&runtime).pull_media.held() > 0);
}

/// A picture of one dot.
const DOT: &[u8] = &[
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 13, 0x49, 0x48, 0x44, 0x52, 0, 0, 0,
    1, 0, 0, 0, 1, 8, 6, 0, 0, 0, 0x1f, 0x15, 0xc4, 0x89, 0, 0, 0, 10, 0x49, 0x44, 0x41, 0x54,
    0x78, 0x9c, 0x63, 0, 1, 0, 0, 5, 0, 1, 0x0d, 0x0a, 0x2d, 0xb4, 0, 0, 0, 0, 0x49, 0x45, 0x4e,
    0x44, 0xae, 0x42, 0x60, 0x82,
];

/// What a server was asked to get of [`BELOW`].
fn below_of(main: &Main) -> Vec<u64> {
    let Server::Scripted(actions) = &main.server else {
        panic!("a scene has no server");
    };
    (actions.iter())
        .filter_map(|action| match action {
            Action::Fetch {
                number,
                source: Source::Media { address, .. },
                ..
            } if address == BELOW => Some(*number),
            _ => None,
        })
        .collect()
}

/// What comes into sight is said to no pane: a picture scrolled into view in the server beside
/// is that server's, though the keyboard is on the other.
#[test]
fn a_picture_scrolled_into_view_beside_is_got_by_its_own_server() {
    let mut runtime = scene_in("pull-media-two-servers-below", (1600.0, 800.0), || NOW);
    settle(&mut runtime);
    let tower = |runtime: &Runtime<App>| {
        let tower = runtime.state.machines.parked("env-tower").expect("Tower");
        (below_of(tower), tower.pull_media.watched())
    };
    let desk = |runtime: &Runtime<App>| {
        let desk = main_of(runtime);
        assert_eq!(desk.environment, "Desk", "the keyboard stays");
        (below_of(desk), desk.pull_media.watched())
    };
    assert_eq!(tower(&runtime), (Vec::new(), 0));
    // The wheel over the last column of the window, which is Tower's pull request, to the end.
    runtime.wheel(1450.0, 500.0, -100_000.0);
    settle(&mut runtime);
    let (asked, watched) = tower(&runtime);
    assert_eq!((asked.len(), watched), (1, 1));
    assert_eq!(desk(&runtime), (Vec::new(), 0));
    let file = Ok(File {
        bytes: DOT.into(),
        decoded: None,
    });
    let event = Event::Fetched {
        number: asked[0],
        file,
    };
    runtime.update(|app, _| app.parked_hears("env-tower", event));
    until(&mut runtime, "Preview The cut");
    assert_eq!(desk(&runtime), (Vec::new(), 0));
    assert_eq!(main_of(&runtime).pull_media.held(), 0);
    runtime.wheel(1450.0, 500.0, 100_000.0);
    settle(&mut runtime);
    assert_eq!(tower(&runtime).1, 0, "let go where it was seen");
    assert_eq!(desk(&runtime), (Vec::new(), 0));
}

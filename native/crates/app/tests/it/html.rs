//! A page an agent showed: it is asked for by name, stands in the answer, can be enlarged, and
//! says why when it does not come.

use rune::Runtime;
use talia_native::app::html::{Place, Size, Spot};
use talia_native::app::{App, Server};
use talia_native::html_scenes;
use talia_native_client::attached::{Decoded, File, Source};
use talia_native_client::html::{self, Page};
use talia_native_client::{Action, Event, Refusal};

use crate::{scene, settle};

fn says(runtime: &Runtime<App>, words: &str) -> bool {
    let mut names = runtime.elements().into_iter();
    names.any(|one| {
        [one.accessible_name, one.text, one.label]
            .into_iter()
            .flatten()
            .any(|name| name == words)
    })
}

fn press(runtime: &mut Runtime<App>, key: &str) {
    assert!(runtime.find(key).is_some(), "no {key}");
    runtime.click(key);
    settle(runtime);
}

/// The addresses asked for, with the number that answers each.
fn asked(runtime: &mut Runtime<App>) -> Vec<(u64, String)> {
    let main = runtime.state.main_mut().expect("the main screen");
    let Server::Scripted(actions) = &mut main.server else {
        panic!("a scene has no server");
    };
    std::mem::take(actions)
        .into_iter()
        .filter_map(|action| match action {
            Action::Fetch {
                number,
                source: Source::Own(path),
                ..
            } if path.starts_with("/api/talia/") => Some((number, path)),
            _ => None,
        })
        .collect()
}

fn refuse(runtime: &mut Runtime<App>, number: u64, words: &str) {
    let refusal = Refusal {
        tag: String::new(),
        text: words.to_owned(),
    };
    let main = runtime.state.main_mut().expect("the main screen");
    main.heard(Event::Fetched {
        number,
        file: Err(refusal),
    });
    settle(runtime);
}

/// The server's picture of a strip of a page that is `whole` CSS pixels tall.
fn picture(width: u32, tall: u32, whole: u32) -> File {
    let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
    bytes.resize(37, 0);
    bytes.extend_from_slice(b"taHt");
    bytes.extend_from_slice(&whole.to_be_bytes());
    File {
        bytes: bytes.into(),
        decoded: Some(Decoded {
            natural: (width, tall),
            size: (width, tall),
            rgba: vec![90; width as usize * tall as usize * 4],
        }),
    }
}

fn arrive(runtime: &mut Runtime<App>, number: u64, file: File) {
    let main = runtime.state.main_mut().expect("the main screen");
    main.heard(Event::Fetched {
        number,
        file: Ok(file),
    });
    settle(runtime);
}

/// Answers all that is asked for, and what that brings, with a page `whole` pixels tall.
fn answer_all(runtime: &mut Runtime<App>, whole: u32) -> Vec<String> {
    let mut paths = Vec::new();
    loop {
        let waiting = asked(runtime);
        if waiting.is_empty() {
            return paths;
        }
        for (number, path) in waiting {
            let from: u32 = path
                .split("&from=")
                .nth(1)
                .and_then(|from| from.parse().ok())
                .expect("a strip");
            let tall = whole.saturating_sub(from).min(html::STRIP);
            arrive(runtime, number, picture(72, tall / 10, whole));
            paths.push(path);
        }
    }
}

#[test]
fn a_page_is_asked_for_by_name_shown_and_enlarged() {
    for name in ["html-page", "html-page-dark"] {
        let dark = name.ends_with("dark");
        let mut runtime = scene(name);
        assert!(says(&runtime, "Loading Lamp hours\u{2026}"), "{name}");
        let first = asked(&mut runtime);
        assert_eq!(first.len(), 1, "once, however often it is drawn: {first:?}");
        let appearance = if dark {
            "appearance=dark"
        } else {
            "appearance=light"
        };
        assert!(first[0].1.contains("page=scene-0f8fad5b"), "{first:?}");
        assert!(first[0].1.contains(appearance), "{first:?}");
        assert!(first[0].1.ends_with("&from=0"), "{first:?}");

        arrive(&mut runtime, first[0].0, picture(672, 243, 260));
        assert!(!says(&runtime, "Loading Lamp hours\u{2026}"));
        press(&mut runtime, "enlarge");
        assert!(
            says(&runtime, "Loading Lamp hours\u{2026}"),
            "the large one"
        );
        assert_eq!(answer_all(&mut runtime, 260).len(), 1);
        press(&mut runtime, "close-page");
        assert!(!says(&runtime, "Close full screen"));
        assert!(asked(&mut runtime).is_empty(), "the small one is kept");
    }
}

#[test]
fn a_long_page_is_asked_for_strip_by_strip_as_it_is_scrolled() {
    let mut runtime = scene("html-page");
    let paths = answer_all(&mut runtime, 30_000);
    let from = |paths: &[String]| {
        let cut = |path: &String| path.split("&from=").nth(1).map(str::to_owned);
        paths.iter().filter_map(cut).collect::<Vec<_>>()
    };
    // The first one and the one below it; then the conversation follows to its end, where the
    // last two up to the limit are. Nothing in between.
    assert_eq!(from(&paths), ["0", "1600", "17600", "19200"]);
    let cut = "The page goes on below this. The rest is not shown here.";
    assert!(says(&runtime, cut), "a page past the limit says so");

    let (spot, page) = shown(&runtime);
    let main = runtime.state.main_mut().expect("the main screen");
    main.page_seen(spot, &page, 6, true);
    let mut middle = from(&answer_all(&mut runtime, 30_000));
    middle.sort();
    assert_eq!(middle, ["11200", "8000", "9600"], "as it is scrolled to");
}

/// The scene's page where it stands.
fn shown(runtime: &Runtime<App>) -> (Spot, Page) {
    let main = runtime.state.main().expect("the main screen");
    let spot = Spot {
        pane: main.pane(),
        place: Place::Conversation,
    };
    let output = serde_json::json!({"htmlRender": {"attachmentId": html_scenes::ATTACHMENT,
        "title": "Lamp hours", "height": 260}});
    let page = html::of("html_render", &output, "completed", "scene").expect("a page");
    (spot, page)
}

#[test]
fn two_places_of_two_widths_ask_once_each() {
    let mut runtime = scene("html-page");
    assert_eq!(answer_all(&mut runtime, 260).len(), 1);
    let (spot, page) = shown(&runtime);
    let side = Spot {
        place: Place::Side,
        ..spot
    };
    let narrow = Size {
        width: 360,
        scale: 1,
        dark: false,
        background: 0,
    };
    let mut paths = Vec::new();
    for _ in 0..4 {
        let main = runtime.state.main_mut().expect("the main screen");
        main.page_sized(side, &page, narrow);
        main.page_seen(side, &page, 0, true);
        main.page_seen(spot, &page, 0, true);
        paths.extend(answer_all(&mut runtime, 260));
    }
    assert_eq!(paths.len(), 1, "{paths:?}");
    assert!(paths[0].contains("width=360"), "{paths:?}");
    let main = runtime.state.main().expect("the main screen");
    for one in [spot, side] {
        let stack = main
            .html
            .stack(one, html_scenes::ATTACHMENT)
            .expect("shown");
        assert!(stack.strips[0].drawn.is_some(), "neither drops the other's");
    }

    // Resized: the old width goes, the other place's stays.
    let wider = Size {
        width: 500,
        ..narrow
    };
    let main = runtime.state.main_mut().expect("the main screen");
    main.page_sized(side, &page, wider);
    assert_eq!(answer_all(&mut runtime, 260).len(), 1);
    let main = runtime.state.main_mut().expect("the main screen");
    main.page_sized(side, &page, narrow);
    assert_eq!(answer_all(&mut runtime, 260).len(), 1, "it was dropped");
}

#[test]
fn pictures_off_the_screen_are_dropped_beyond_the_budget_and_asked_again() {
    let mut runtime = scene("html-page");
    assert_eq!(answer_all(&mut runtime, 260).len(), 1);
    runtime
        .state
        .main_mut()
        .expect("the main screen")
        .html
        .budget = 1;
    // A place with no element, so that only the test says what is on the screen.
    let (spot, page) = shown(&runtime);
    let spot = Spot {
        place: Place::Side,
        ..spot
    };
    let size = Size {
        width: 360,
        scale: 1,
        dark: false,
        background: 0,
    };
    let main = runtime.state.main_mut().expect("the main screen");
    main.page_sized(spot, &page, size);
    main.page_seen(spot, &page, 0, true);
    assert_eq!(answer_all(&mut runtime, 8000).len(), 2);
    let main = runtime.state.main_mut().expect("the main screen");
    main.page_seen(spot, &page, 0, false);
    main.page_seen(spot, &page, 3, true);
    assert_eq!(answer_all(&mut runtime, 8000).len(), 3);
    let main = runtime.state.main_mut().expect("the main screen");
    let stack = main
        .html
        .stack(spot, html_scenes::ATTACHMENT)
        .expect("shown");
    let here: Vec<bool> = stack.strips.iter().map(|one| one.drawn.is_some()).collect();
    assert_eq!(here, [false, false, true, true, true]);

    // Scrolled back: they are asked for again, and nothing is asked for round and round.
    main.page_seen(spot, &page, 3, false);
    main.page_seen(spot, &page, 0, true);
    assert_eq!(answer_all(&mut runtime, 8000).len(), 2);
}

#[test]
fn an_answer_that_is_no_picture_can_be_asked_again() {
    let mut runtime = scene("html-page");
    let first = asked(&mut runtime);
    let half = File {
        bytes: Vec::new().into(),
        decoded: None,
    };
    arrive(&mut runtime, first[0].0, half);
    assert!(says(&runtime, "Unable to load Lamp hours"));
    press(&mut runtime, "retry");
    assert_eq!(asked(&mut runtime).len(), 1);
}

#[test]
fn a_page_that_does_not_come_says_why() {
    for (words, said, again) in [
        (
            "The server answered with 404 Not Found.",
            "This server cannot draw pages, so Lamp hours is not shown. Update it.",
            false,
        ),
        (
            "The server answered with 410 Gone.",
            "Lamp hours is not on the server any more.",
            false,
        ),
        (
            "The server answered with 503 Service Unavailable: This server has no browser yet.",
            "This server has no browser yet.",
            true,
        ),
        (
            "The server did not answer in time.",
            "Unable to load Lamp hours",
            true,
        ),
    ] {
        let mut runtime = scene("html-page");
        let first = asked(&mut runtime);
        refuse(&mut runtime, first[0].0, words);
        assert!(says(&runtime, said), "{said}");
        assert_eq!(runtime.find("retry").is_some(), again, "{words}");
        if again {
            press(&mut runtime, "retry");
            assert_eq!(asked(&mut runtime).len(), 1);
        }
    }
}

#[test]
fn a_page_that_came_back_shorter_ends_there_and_its_strips_stop_counting() {
    let mut runtime = scene("html-page");
    let first = asked(&mut runtime);
    arrive(&mut runtime, first[0].0, picture(72, 160, 30_000));
    let waiting = asked(&mut runtime);
    assert!(!waiting.is_empty());
    for (number, _) in waiting {
        refuse(
            &mut runtime,
            number,
            "The server answered with 416 Range Not Satisfiable.",
        );
    }
    while let Some((number, _)) = asked(&mut runtime).pop() {
        refuse(
            &mut runtime,
            number,
            "The server answered with 416 Range Not Satisfiable.",
        );
    }
    assert!(!says(&runtime, "Unable to load Lamp hours"));
    let (spot, _) = shown(&runtime);
    let main = runtime.state.main().expect("the main screen");
    let stack = main
        .html
        .stack(spot, html_scenes::ATTACHMENT)
        .expect("shown");
    assert_eq!(stack.strips.len(), 1);
    // The elements of the strips that went were told to Rune as visible and are removed: they
    // do not keep their pictures from the budget.
    assert!(main.html.seen_strips(spot, html_scenes::ATTACHMENT) <= 1);
}

#[test]
fn a_strip_whose_element_is_removed_no_longer_counts_as_seen() {
    let mut runtime = scene("html-page");
    assert_eq!(answer_all(&mut runtime, 260).len(), 1);
    let (spot, _) = shown(&runtime);
    let seen = |runtime: &Runtime<App>| {
        let main = runtime.state.main().expect("the main screen");
        main.html.seen_strips(spot, html_scenes::ATTACHMENT)
    };
    assert_eq!(seen(&runtime), 1);
    html_scenes::without_page(&mut runtime.state);
    settle(&mut runtime);
    assert_eq!(seen(&runtime), 0);
}

#[test]
fn a_saved_home_screen_widget_has_its_line() {
    let runtime = scene("home-widget");
    let words = (runtime.elements().into_iter())
        .filter_map(|element| element.text)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(words.contains("Home Screen widget"), "{words}");
    assert!(
        words.contains("The next version of the phone app can add this widget."),
        "{words}"
    );
}

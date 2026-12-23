//! A page an agent showed: it is asked for by name, stands in the answer, can be enlarged, and
//! says why when it does not come.

use rune::Runtime;
use talia_native::app::App;
use talia_native::app::Server;
use talia_native::html_scenes;
use talia_native_client::attached::Source;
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
        assert!(first[0].1.ends_with(appearance), "{first:?}");

        html_scenes::arrive(&mut runtime.state, false, dark, 672);
        settle(&mut runtime);
        assert!(!says(&runtime, "Loading Lamp hours\u{2026}"));
        press(&mut runtime, "enlarge");
        assert!(
            says(&runtime, "Loading Lamp hours\u{2026}"),
            "the large one"
        );
        let large = asked(&mut runtime);
        assert_eq!(large.len(), 1, "{large:?}");
        html_scenes::arrive(&mut runtime.state, true, dark, 1144);
        settle(&mut runtime);
        press(&mut runtime, "close-page");
        assert!(!says(&runtime, "Close full screen"));
        assert!(asked(&mut runtime).is_empty(), "the small one is kept");
    }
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

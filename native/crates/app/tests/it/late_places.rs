//! What does not come outside of the words of a thread says why, and is tried again in one way: by
//! its "Retry" with pointer and keys, and once by itself when the connection is back.

use rune::{ElementInfo, Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::app::right::Surface;
use talia_native::late_others_scenes::refuse;
use talia_native::{issues_scenes, scenes, viewer_scenes};
use talia_native_client::{Action, Event, NOT_REACHED, Refusal, pull_code, pull_talk};

use crate::late_others::{breaks, comes_back, files, labelled, presses, rings, with_words};
use crate::window::actions;
use crate::{scene_in, settle};

const WHY: &str = "The disk of the server does not answer.";
const LIMITED: &str = "GitHub takes no more requests for now.";

struct Place {
    scene: &'static str,
    /// What is missing, as the sentences have it.
    what: &'static str,
    /// The same as its button has it.
    of: &'static str,
    why: &'static str,
    asked: fn(&Runtime<App>) -> usize,
    /// It goes on saying why while it is asked for again.
    stays: bool,
}

fn calls(runtime: &Runtime<App>, method: &str, of: impl Fn(&Value) -> bool) -> usize {
    let asked = actions(runtime).iter().filter(|action| {
        matches!(action, Action::Call { call, .. } if call.method == method && of(&call.payload))
    });
    asked.count()
}

const PLACES: [Place; 8] = [
    Place {
        scene: "late-annotation",
        what: "the screenshot",
        of: "the screenshot",
        why: WHY,
        asked: |runtime| files(runtime, "shot-1"),
        stays: true,
    },
    Place {
        scene: "late-rest",
        what: "the rest of this file",
        of: "the rest of this file",
        why: WHY,
        asked: |runtime| files(runtime, "foghorn.log"),
        stays: true,
    },
    Place {
        scene: "late-database",
        what: "this database",
        of: "this database",
        why: WHY,
        asked: |runtime| files(runtime, "tides.db"),
        stays: false,
    },
    Place {
        scene: "late-pull-comments",
        what: "more comments",
        of: "more comments",
        why: LIMITED,
        asked: |runtime| calls(runtime, pull_talk::MORE, |_| true),
        stays: true,
    },
    Place {
        scene: "late-pull-diff",
        what: "this diff",
        of: "the diff of pnpm-lock.yaml",
        why: LIMITED,
        asked: |runtime| {
            calls(runtime, pull_code::DIFF, |of| {
                of["path"] == "pnpm-lock.yaml"
            })
        },
        stays: true,
    },
    Place {
        scene: "late-pull-diff",
        what: "the rest of this diff",
        of: "the rest of this diff",
        why: LIMITED,
        asked: |runtime| calls(runtime, pull_code::DIFF, |of| of["cursor"] == "2"),
        stays: true,
    },
    Place {
        scene: "late-issue-older",
        what: "older comments",
        of: "older comments",
        why: LIMITED,
        asked: |runtime| calls(runtime, "issues.comments", |_| true),
        stays: true,
    },
    Place {
        scene: "late-issue-comments",
        what: "the comments",
        of: "the comments",
        why: "GitHub did not give them",
        asked: |runtime| calls(runtime, "issues.detail", |_| true),
        stays: true,
    },
];

impl Place {
    fn open(&self) -> Runtime<App> {
        let mut runtime = scene_in(self.scene, (1360.0, 2000.0), || scenes::NOW);
        settle(&mut runtime);
        runtime
    }

    fn name(&self) -> String {
        format!("{}: {}", self.scene, self.what)
    }

    /// What it says, as far as it does.
    fn said(&self, runtime: &Runtime<App>) -> Option<String> {
        let words = format!("Couldn't load {}: ", self.what);
        with_words(runtime, &words)?.text
    }

    fn retry(&self, runtime: &Runtime<App>) -> Option<ElementInfo> {
        labelled(runtime, &format!("Retry loading {}", self.of))
    }

    fn retrying(&self, runtime: &Runtime<App>) -> Option<ElementInfo> {
        labelled(runtime, &format!("Loading {} again", self.of))
    }
}

#[test]
fn each_place_says_why_and_is_asked_for_once_by_a_press() {
    for place in PLACES {
        crate::still::forget();
        let name = place.name();
        let mut runtime = place.open();
        let said = place
            .said(&runtime)
            .unwrap_or_else(|| panic!("{name} says nothing"));
        assert!(said.contains(place.why), "{name}: {said}");
        let before = (place.asked)(&runtime);
        let button = place.retry(&runtime).expect(&name);
        runtime.click(&button.path);
        settle(&mut runtime);
        assert_eq!((place.asked)(&runtime), before + 1, "{name}");
        assert_eq!(place.said(&runtime).is_some(), place.stays, "{name}");
        if let Some(button) = place.retrying(&runtime) {
            runtime.click(&button.path);
            settle(&mut runtime);
        }
        assert_eq!(place.retrying(&runtime).is_some(), place.stays, "{name}");
        assert_eq!((place.asked)(&runtime), before + 1, "{name}: twice");
    }
}

#[test]
fn each_place_is_tried_again_with_the_keys() {
    for place in PLACES {
        crate::still::forget();
        let name = place.name();
        let mut runtime = place.open();
        let before = (place.asked)(&runtime);
        runtime.focus_by_role("button", &format!("Retry loading {}", place.of));
        runtime.key(KeyEvent::from(Key::Enter));
        settle(&mut runtime);
        assert_eq!((place.asked)(&runtime), before + 1, "{name}");
        let mut all = runtime.elements().into_iter();
        let held = all.find(|one| one.focused).expect(&name);
        match place.retrying(&runtime) {
            Some(button) => assert_eq!(held.path, button.path, "{name}"),
            // The button went with its page: what holds the viewer has the keyboard.
            None => assert_eq!(held.key.as_deref(), Some("file-viewer"), "{name}"),
        }
    }
}

#[test]
fn each_place_waits_for_the_connection_and_is_asked_for_once_when_it_is_back() {
    for place in PLACES {
        crate::still::forget();
        let name = place.name();
        let mut runtime = place.open();
        let before = (place.asked)(&runtime);
        breaks(&mut runtime);
        let said = place.said(&runtime).expect(&name);
        assert!(said.contains(place.why), "{name}: {said}");
        let waits = "It is tried again when the connection is back.";
        assert!(said.ends_with(waits), "{name}: {said}");
        assert!(place.retry(&runtime).is_none(), "{name}");
        comes_back(&mut runtime);
        assert_eq!((place.asked)(&runtime), before + 1, "{name}");
        // The next one asks for nothing that is under way.
        breaks(&mut runtime);
        comes_back(&mut runtime);
        assert_eq!((place.asked)(&runtime), before + 1, "{name}: twice");
    }
}

/// The answers to all that was asked for over a line that was cut.
fn cut(runtime: &mut Runtime<App>) {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        refuse(main, NOT_REACHED, "The connection broke.");
    });
    settle(runtime);
}

#[test]
fn what_was_lost_with_the_connection_is_no_failure() {
    for (scene, words) in [
        ("late-annotation-away", "The screenshot loads"),
        ("late-database-away", "This database loads"),
    ] {
        crate::still::forget();
        let mut runtime = scene_in(scene, (1360.0, 2000.0), || scenes::NOW);
        settle(&mut runtime);
        cut(&mut runtime);
        let words = format!("Not connected. {words} when the connection is back.");
        assert!(with_words(&runtime, &words).is_some(), "{scene}");
        assert!(with_words(&runtime, "Couldn't load").is_none(), "{scene}");
        comes_back(&mut runtime);
        assert!(with_words(&runtime, &words).is_none(), "{scene}");
    }
}

#[test]
fn a_screenshot_that_is_gone_has_no_retry_and_its_place_keeps_its_size() {
    let place = |runtime: &Runtime<App>| {
        let mut all = runtime.elements().into_iter();
        let found = all.find(|one| {
            let key = one.key.as_deref().unwrap_or_default();
            key.starts_with("annotation-picture:")
        });
        found.expect("the place of the screenshot").rect
    };
    let screenshot = &PLACES[0];
    let mut runtime = screenshot.open();
    let first = place(&runtime);
    assert!(first[3] > 200.0, "{first:?}");
    let button = screenshot.retry(&runtime).expect("Retry");
    runtime.click(&button.path);
    settle(&mut runtime);
    assert_eq!(place(&runtime), first);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let why = "Attachment was not found.";
        refuse(main, "AssetAttachmentNotFoundError", why);
    });
    settle(&mut runtime);
    let said = screenshot.said(&runtime).expect("why");
    assert!(said.contains("not found"), "{said}");
    assert!(screenshot.retry(&runtime).is_none());
    assert_eq!(place(&runtime), first);
}

#[test]
fn an_answer_that_comes_takes_the_reason_away() {
    let more = &PLACES[3];
    let mut runtime = more.open();
    let button = more.retry(&runtime).expect("Retry");
    runtime.click(&button.path);
    settle(&mut runtime);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let answer = json!({"comments": [{"id": "t1-2", "author": {"login": "cal"},
            "body": "It does, on a full disk.", "createdAt": "2026-12-21T13:00:00.000Z"}],
            "nextCursor": null});
        issues_scenes::answer(main, pull_talk::MORE, Ok(answer));
    });
    settle(&mut runtime);
    assert!(more.said(&runtime).is_none());
    assert!(with_words(&runtime, "on a full disk").is_some());
}

#[test]
fn images_of_a_pull_request_say_why_and_one_press_gets_those_of_a_text() {
    let mut runtime = scene_in("late-pull-images", (1360.0, 2000.0), || scenes::NOW);
    settle(&mut runtime);
    // The two of the comment in one line, and the changed file in its own place.
    let both = with_words(&runtime, "Couldn't load 2 images: ").and_then(|line| line.text);
    let both = both.expect("one line for both");
    // Two causes are two sentences.
    for why in [
        "HTTP 503 from pictures.invalid",
        "Its host gives it only to who is signed in",
    ] {
        assert!(both.contains(why), "{both}");
    }
    assert!(!both.contains("invalid Its"), "{both}");
    assert!(with_words(&runtime, "Couldn't load the image “lamp.png”: ").is_some());
    let before = actions(&runtime).len();
    let button = labelled(&runtime, "Retry loading 2 images").expect("Retry");
    runtime.click(&button.path);
    settle(&mut runtime);
    let asked = actions(&runtime).len() - before;
    assert_eq!(asked, 2, "{:?}", &actions(&runtime)[before..]);
    assert!(labelled(&runtime, "Loading 2 images again").is_some());
}

/// The ring is for who uses the keys. A comment has the keyboard without one after a press with the
/// pointer.
#[test]
fn what_has_the_keyboard_after_retry_has_a_ring_only_after_a_key() {
    for by_key in [true, false] {
        // The images of a comment, which are decoded on a thread of their own.
        crate::still::forget();
        let mut runtime = scene_in("late-pull-images", (1360.0, 2000.0), || scenes::NOW);
        settle(&mut runtime);
        presses(&mut runtime, "Retry loading 2 images", by_key);
        runtime.update(|app, _| {
            viewer_scenes::serve(app.main_mut().expect("the main screen"));
        });
        settle(&mut runtime);
        let on_the_text = |runtime: &Runtime<App>| {
            let mut all = runtime.elements().into_iter();
            let held = all.find(|one| one.focused).and_then(|one| one.key);
            held.is_some_and(|key| key.ends_with("-pictures"))
        };
        let start = std::time::Instant::now();
        while !on_the_text(&runtime) {
            assert!(start.elapsed().as_secs() < 30, "the images do not come");
            std::thread::yield_now();
            runtime.update(|app, tx| {
                talia_native::app::poll(app, 0.0, tx);
            });
            settle(&mut runtime);
        }
        assert!(with_words(&runtime, "Couldn't load 2 images").is_none());
        assert_eq!(rings(&runtime), by_key, "the images");

        // The comments of a conversation.
        crate::still::forget();
        let more = &PLACES[3];
        let mut runtime = more.open();
        presses(&mut runtime, &format!("Retry loading {}", more.of), by_key);
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            let answer = json!({"comments": [], "nextCursor": null});
            issues_scenes::answer(main, pull_talk::MORE, Ok(answer));
        });
        settle(&mut runtime);
        assert!(more.retrying(&runtime).is_none());
        assert_eq!(rings(&runtime), by_key, "the comments");
    }
}

/// The line of a changed image stands in the panel: its words wrap, and its button is in reach.
#[test]
fn the_line_of_a_changed_image_is_not_cut_off() {
    for wide in [400.0, 1360.0] {
        crate::still::forget();
        let mut runtime = scene_in("late-pull-images", (wide, 2000.0), || scenes::NOW);
        settle(&mut runtime);
        let fits = |runtime: &Runtime<App>, button: &str| {
            let words = with_words(runtime, "Couldn't load the image “lamp.png”: ");
            let words = words.expect("why").rect;
            let button = labelled(runtime, button).expect(button).rect;
            for [x, _, width, _] in [words, button] {
                // The panel ends eight points before the window.
                assert!(x >= 0.0 && x + width <= wide - 8.0, "{wide}: {x} {width}");
            }
            assert!(words[0] + words[2] <= button[0], "{words:?} {button:?}");
            words[3]
        };
        let (retry, retrying) = (
            "Retry loading the image “lamp.png”",
            "Loading the image “lamp.png” again",
        );
        fits(&runtime, retry);
        presses(&mut runtime, retry, false);
        fits(&runtime, retrying);
        // It fails again, and there is more to say.
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            refuse(main, "AssetWorkspaceAssetNotFoundError", "No.");
        });
        let number = { actions(&runtime).iter().rev() }.find_map(|action| match action {
            Action::Fetch { number, .. } => Some(*number),
            _ => None,
        });
        let number = number.expect("the image is asked for");
        runtime.update(move |app, _| {
            let file = Err(Refusal {
                tag: String::new(),
                text: "HTTP 503 from pictures.invalid, which has too much to do at this hour and \
                       asks everybody to come back later"
                    .to_owned(),
            });
            let main = app.main_mut().expect("the main screen");
            main.heard(Event::Fetched { number, file });
        });
        settle(&mut runtime);
        assert!(with_words(&runtime, "to come back later").is_some());
        let high = fits(&runtime, retry);
        assert!(high > 20.0, "{wide}: on one line, {high}");
        presses(&mut runtime, retry, false);
        fits(&runtime, retrying);
    }
}

#[test]
fn a_forge_that_says_no_for_good_has_no_retry() {
    let older = &PLACES[6];
    let mut runtime = older.open();
    let button = older.retry(&runtime).expect("Retry");
    runtime.click(&button.path);
    settle(&mut runtime);
    let refusal = Refusal {
        tag: "IssueOperationError".to_owned(),
        text: json!({"_tag": "IssueOperationError", "operation": "comments", "reason": "not-found",
            "detail": "The issue is not there any more."})
        .to_string(),
    };
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("the main screen");
        issues_scenes::answer(main, "issues.comments", Err(refusal));
    });
    settle(&mut runtime);
    assert!(older.said(&runtime).is_some());
    assert!(older.retry(&runtime).is_none());
    assert!(older.retrying(&runtime).is_none());
}

#[test]
fn all_of_it_is_in_a_window_400_wide() {
    for place in PLACES {
        crate::still::forget();
        let name = place.name();
        let mut runtime = scene_in(place.scene, (400.0, 2000.0), || scenes::NOW);
        settle(&mut runtime);
        let words = with_words(&runtime, &format!("Couldn't load {}: ", place.what));
        let words = words.unwrap_or_else(|| panic!("{name} is not there"));
        let button = place
            .retry(&runtime)
            .unwrap_or_else(|| panic!("{name} has no button"));
        for one in [&words, &button] {
            let [x, _, wide, high] = one.rect;
            assert!(x >= 0.0 && x + wide <= 400.0, "{name}: {one:?}");
            assert!(wide > 0.0 && high > 0.0, "{name}: {one:?}");
        }
        let (words, button) = (words.rect, button.rect);
        let beside = words[0] + words[2] <= button[0] || words[1] + words[3] <= button[1];
        assert!(beside, "{name}: {words:?} {button:?}");
    }
}

#[test]
fn the_keyboard_goes_past_a_button_that_loads_more() {
    let mut runtime = scene_in("pull-code-long", (1360.0, 2000.0), || scenes::NOW);
    settle(&mut runtime);
    runtime.focus_by_role("button", "Load more comments");
    settle(&mut runtime);
    let held = |runtime: &Runtime<App>| {
        let mut all = runtime.elements().into_iter();
        all.find(|one| one.focused).expect("the keyboard").path
    };
    let button = held(&runtime);
    runtime.key(KeyEvent::from(Key::Tab));
    settle(&mut runtime);
    let next = held(&runtime);
    assert_ne!(next, button);
    assert!(
        !button.starts_with(&format!("{next}/")),
        "back on what holds the button: {next}"
    );
}

/// The client refuses what was on its way only after it told of the next connection.
/// How often the address of the file `name` was asked for.
fn asked_for(runtime: &Runtime<App>, name: &str) -> usize {
    calls(runtime, "assets.createUrl", |of| {
        let path = of["resource"]["path"].as_str().unwrap_or_default();
        path.ends_with(name)
    })
}

/// Opens a file; the line breaks while it is on its way, and comes back.
fn opens_over_a_broken_line(path: &str, name: &str) -> Runtime<App> {
    crate::still::forget();
    let mut runtime = scene_in("light", (1360.0, 900.0), || scenes::NOW);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.open_surface(Surface::File(path.to_owned()));
    });
    settle(&mut runtime);
    assert_eq!(asked_for(&runtime, name), 1, "{name}");
    breaks(&mut runtime);
    comes_back(&mut runtime);
    runtime
}

/// The client gives up what was asked for over the line that broke.
fn gives_up(runtime: &mut Runtime<App>, name: &str) {
    let number = { actions(runtime).iter() }.find_map(|action| match action {
        Action::Call { number, call } if call.method == "assets.createUrl" => {
            let path = call.payload["resource"]["path"].as_str();
            path.is_some_and(|path| path.ends_with(name))
                .then_some(*number)
        }
        _ => None,
    });
    let number = number.expect("a request");
    runtime.update(move |app, _| {
        let answer = Err(Refusal {
            tag: NOT_REACHED.to_owned(),
            text: "The connection broke.".to_owned(),
        });
        let main = app.main_mut().expect("the main screen");
        main.heard(Event::Answered { number, answer });
    });
    settle(runtime);
}

#[test]
fn a_file_on_its_way_as_the_line_broke_is_asked_for_over_the_next_one() {
    for (path, name) in [
        ("data/tides.db", "tides.db"),
        ("art/lamp.png", "lamp.png"),
        ("docs/manual.pdf", "manual.pdf"),
    ] {
        let mut runtime = opens_over_a_broken_line(path, name);
        gives_up(&mut runtime, name);
        assert_eq!(asked_for(&runtime, name), 2, "{name}");
        assert!(with_words(&runtime, "Couldn't load").is_none(), "{name}");
    }
}

#[test]
fn a_file_whose_tab_was_closed_meanwhile_is_not_asked_for_again() {
    for (path, name) in [
        ("data/tides.db", "tides.db"),
        ("data/harbour.zip", "harbour.zip"),
        ("docs/harbour.docx", "harbour.docx"),
    ] {
        let mut runtime = opens_over_a_broken_line(path, name);
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            main.close_surface(&Surface::File(path.to_owned()).id());
        });
        settle(&mut runtime);
        gives_up(&mut runtime, name);
        assert_eq!(asked_for(&runtime, name), 1, "{name}");
    }
}

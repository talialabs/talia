//! Images, earlier messages and the diff of an approval that do not come: why, and a way to try
//! again, as an opened step has it (`late.rs`).

use rune::{ElementInfo, Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::late_others_scenes::refuse;
use talia_native::scenes;
use talia_native::viewer_scenes::serve;
use talia_native_client::connection::State as Connection;
use talia_native_client::thread::{Kind, Older};
use talia_native_client::{Action, Event, NOT_REACHED, Refusal};

use crate::forks::side_faults::{ASIDE, hear, hear_of, item, request, side_scene};
use crate::window::{actions, main_of};
use crate::{scene, scene_in, settle};

const WHY: &str = "The disk of the server does not answer.";
const DIFF: &str = "Couldn't load this diff: The database is locked";
const RETRY_DIFF: &str = "Retry loading the diff of src/signal.rs";
/// The change of another thread ([`change`]).
const RETRY_LAMP: &str = "Retry loading the diff of src/lamp.rs";

pub(crate) fn with_words(runtime: &Runtime<App>, words: &str) -> Option<ElementInfo> {
    let mut all = runtime.elements().into_iter();
    all.find(|one| one.text.as_deref().is_some_and(|text| text.contains(words)))
}

pub(crate) fn labelled(runtime: &Runtime<App>, label: &str) -> Option<ElementInfo> {
    let mut all = runtime.elements().into_iter();
    all.find(|one| one.label.as_deref() == Some(label))
}

fn lost(image: &str) -> String {
    format!("Couldn't load the image “{image}”: {WHY}")
}

fn retry(image: &str) -> String {
    format!("Retry loading the image “{image}”")
}

/// How often the files with this end of their name, or the attachment of this id, were asked for.
pub(crate) fn files(runtime: &Runtime<App>, name: &str) -> usize {
    let asked = actions(runtime).iter().filter(|action| {
        let Action::Call { call, .. } = action else {
            return false;
        };
        let of = &call.payload["resource"];
        let path = of["path"].as_str().unwrap_or_default();
        call.method == "assets.createUrl" && (path.ends_with(name) || of["attachmentId"] == name)
    });
    asked.count()
}

pub(crate) fn refused(runtime: &mut Runtime<App>, tag: &str, why: &str) {
    runtime.update(|app, _| refuse(app.main_mut().expect("the main screen"), tag, why));
    settle(runtime);
}

fn connection(runtime: &mut Runtime<App>, connection: Connection) {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut view = main.view.clone();
        view.connection = connection;
        main.show_at_once(view);
    });
    settle(runtime);
}

pub(crate) fn breaks(runtime: &mut Runtime<App>) {
    let reason = "The server cannot be reached".into();
    let waiting = Connection::Waiting {
        failures: 2,
        reason,
    };
    connection(runtime, waiting);
}

pub(crate) fn comes_back(runtime: &mut Runtime<App>) {
    connection(runtime, Connection::Connected { failures: 0 });
}

#[test]
fn an_image_that_does_not_come_says_why_and_is_tried_again_by_pointer_and_keys() {
    let mut runtime = scene_in("late-images", (1360.0, 2000.0), || scenes::NOW);
    for (name, file) in [
        ("The two curves", "curves.png"),
        ("Before", "before.png"),
        ("a lamp", "lamp.png"),
        ("The harbour", "harbour.png"),
    ] {
        assert!(labelled(&runtime, &lost(name)).is_some(), "{name}");
        let before = files(&runtime, file);
        let button = labelled(&runtime, &retry(name)).expect(name);
        runtime.click(&button.path);
        settle(&mut runtime);
        assert_eq!(files(&runtime, file), before + 1, "{name}");
        // It still says why, and a second press asks for nothing.
        assert!(labelled(&runtime, &lost(name)).is_some(), "{name}");
        let again = format!("Loading the image “{name}” again");
        let button = labelled(&runtime, &again).expect(name);
        runtime.click(&button.path);
        settle(&mut runtime);
        assert_eq!(files(&runtime, file), before + 1, "{name}");
    }
    refused(&mut runtime, "", WHY);
    let before = files(&runtime, "curves.png");
    runtime.focus_by_role("button", &retry("The two curves"));
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    assert_eq!(files(&runtime, "curves.png"), before + 1);
}

#[test]
fn images_of_messages_and_steps_do_the_same() {
    let mut runtime = scene_in("late-tiles", (1360.0, 2000.0), || scenes::NOW);
    for (name, file) in [
        ("chart.png", "chart"),
        ("north.png", "north"),
        ("before.png", "before.png"),
    ] {
        assert!(labelled(&runtime, &lost(name)).is_some(), "{name}");
        let before = files(&runtime, file);
        let button = labelled(&runtime, &retry(name)).expect(name);
        runtime.click(&button.path);
        settle(&mut runtime);
        assert_eq!(files(&runtime, file), before + 1, "{name}");
    }
}

/// A low or a narrow one has only the sign, and "Retry" in its menu.
#[test]
fn an_image_without_room_for_retry_has_it_in_its_menu() {
    for (name, file) in [("before.png", "before.png"), ("after.png", "after.png")] {
        let mut runtime = scene_in("late-tiles-small", (1360.0, 2000.0), || scenes::NOW);
        let place = labelled(&runtime, &lost(name)).expect(name);
        let inside = |one: &ElementInfo| one.path.starts_with(&format!("{}/", place.path));
        let [x, y, wide, high] = place.rect;
        for one in runtime.elements().iter().filter(|one| inside(one)) {
            let [left, top, width, height] = one.rect;
            assert!(left >= x && left + width <= x + wide, "{name}: {one:?}");
            assert!(top >= y && top + height <= y + high, "{name}: {one:?}");
        }
        assert!(labelled(&runtime, &retry(name)).is_none(), "{name}");
        let before = files(&runtime, file);
        let middle = (x + wide / 2.0, y + high / 2.0);
        let press = |runtime: &mut Runtime<App>| {
            runtime.secondary_down(middle.0, middle.1);
            runtime.secondary_up(middle.0, middle.1);
            settle(runtime);
            main_of(runtime).small_menu_entries()
        };
        let entries = press(&mut runtime);
        assert!(entries.contains(&"Retry".to_owned()), "{entries:?}");
        runtime.click_by_role("menuitem", "Retry");
        settle(&mut runtime);
        assert_eq!(files(&runtime, file), before + 1, "{name}");
        // Not a second time while it is under way.
        let entries = press(&mut runtime);
        assert!(!entries.contains(&"Retry".to_owned()), "{entries:?}");
    }
}

/// The server said that it is not there: asking again would say the same.
#[test]
fn an_image_that_is_gone_has_no_retry() {
    let runtime = scene("late-images-gone");
    let why = "Couldn't load the image “The harbour”: Workspace asset was not found.";
    assert!(labelled(&runtime, why).is_some());
    for name in ["The two curves", "Before", "a lamp", "The harbour"] {
        assert!(labelled(&runtime, &retry(name)).is_none(), "{name}");
    }
}

#[test]
fn without_a_connection_an_image_says_that_it_comes_and_is_asked_for_once_when_it_is_back() {
    let mut runtime = scene("late-images-away");
    let away =
        "Not connected. The image “The harbour” loads when the connection is back.".to_owned();
    assert!(labelled(&runtime, &away).is_some());
    let refusal = "The connection broke.";
    refused(&mut runtime, NOT_REACHED, refusal);
    assert!(labelled(&runtime, &away).is_some(), "no failure of its own");
    let before = files(&runtime, "harbour.png");
    comes_back(&mut runtime);
    assert_eq!(files(&runtime, "harbour.png"), before + 1);
    assert!(labelled(&runtime, &away).is_none());
}

#[test]
fn an_image_that_failed_is_asked_for_by_the_next_connection() {
    let mut runtime = scene("late-images");
    let before = files(&runtime, "harbour.png");
    breaks(&mut runtime);
    let away = format!(
        "{} It is tried again when the connection is back.",
        lost("The harbour")
    );
    assert!(labelled(&runtime, &away).is_some());
    assert!(labelled(&runtime, &retry("The harbour")).is_none());
    assert_eq!(files(&runtime, "harbour.png"), before);
    comes_back(&mut runtime);
    assert_eq!(files(&runtime, "harbour.png"), before + 1);
}

/// Its address came, and with it how the file stands, but the file did not.
#[test]
fn an_image_whose_file_failed_is_asked_for_by_the_next_connection_too() {
    let mut runtime = scene("late-images-away");
    comes_back(&mut runtime);
    let harbour = |action: &Action| match action {
        Action::Call { number, call }
            if (call.payload["resource"]["path"].as_str())
                .is_some_and(|path| path.ends_with("harbour.png")) =>
        {
            Some(*number)
        }
        _ => None,
    };
    let number = { actions(&runtime).iter().rev() }.find_map(harbour);
    let address = json!({"relativeUrl": "/api/assets/t/harbour.png", "fileRevision": "first"});
    answer(&mut runtime, number.expect("asked"), Ok(address));
    let number = { actions(&runtime).iter().rev() }.find_map(|action| match action {
        Action::Fetch { number, .. } => Some(*number),
        _ => None,
    });
    let (number, file) = (
        number.expect("fetched"),
        Err(Refusal {
            tag: String::new(),
            text: WHY.to_owned(),
        }),
    );
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.heard(Event::Fetched { number, file });
    });
    settle(&mut runtime);
    assert!(labelled(&runtime, &retry("The harbour")).is_some());
    let before = files(&runtime, "harbour.png");
    breaks(&mut runtime);
    comes_back(&mut runtime);
    assert_eq!(files(&runtime, "harbour.png"), before + 1);
}

/// What stands under an image stays where it is while that is tried again.
#[test]
fn nothing_moves_while_an_image_is_tried_again() {
    for (name, image) in [
        ("late-images", "The two curves"),
        ("late-tiles", "chart.png"),
    ] {
        let mut runtime = scene_in(name, (1360.0, 2000.0), || scenes::NOW);
        let before = labelled(&runtime, &lost(image)).expect(image).rect;
        let button = labelled(&runtime, &retry(image)).expect(image);
        runtime.click(&button.path);
        settle(&mut runtime);
        let while_asked = labelled(&runtime, &lost(image)).expect(image).rect;
        assert_eq!(before, while_asked, "{image}");
        refused(&mut runtime, "", WHY);
        let after = labelled(&runtime, &lost(image)).expect(image).rect;
        assert_eq!(before, after, "{image}");
    }
}

/// Where the keyboard is: its path.
fn held(runtime: &Runtime<App>) -> String {
    let mut all = runtime.elements().into_iter();
    all.find(|one| one.focused)
        .map_or_else(String::new, |one| one.path)
}

/// What the keyboard is on is called so.
fn is_on(runtime: &Runtime<App>, called: &str) -> bool {
    let mut all = runtime.elements().into_iter();
    all.find(|one| one.focused)
        .and_then(|one| one.accessible_name)
        .is_some_and(|name| name.starts_with(called))
}

/// On what says why `image` is not here.
fn is_on_what_is_left(runtime: &Runtime<App>, image: &str) -> bool {
    is_on(runtime, &format!("Couldn't load the image “{image}”"))
}

/// Whether what has the keyboard shows the ring.
pub(crate) fn rings(runtime: &Runtime<App>) -> bool {
    let mut all = runtime.elements().into_iter();
    all.find(|one| one.focused)
        .expect("the keyboard")
        .focus_visible
}

/// Presses the button of this name, which has the keyboard: with a key, or with the pointer.
pub(crate) fn presses(runtime: &mut Runtime<App>, label: &str, by_key: bool) {
    runtime.focus_by_role("button", label);
    if by_key {
        runtime.key(KeyEvent::from(Key::Enter));
    } else {
        runtime.click_by_role("button", label);
    }
    settle(runtime);
}

/// With the keyboard on the "Retry" of `image`, pressed.
fn tried(scene: &str, image: &str) -> Runtime<App> {
    tried_by(scene, image, true)
}

fn tried_by(scene: &str, image: &str, by_key: bool) -> Runtime<App> {
    let mut runtime = scene_in(scene, (1360.0, 2000.0), || scenes::NOW);
    presses(&mut runtime, &retry(image), by_key);
    assert!(held(&runtime).ends_with("/late-retry"), "{image}");
    runtime
}

/// What was asked for is there. A picture is decoded on a thread of its own.
fn comes(runtime: &mut Runtime<App>, there: impl Fn(&Runtime<App>) -> bool) {
    runtime.update(|app, _| serve(app.main_mut().expect("the main screen")));
    settle(runtime);
    let start = std::time::Instant::now();
    while !there(runtime) {
        assert!(start.elapsed().as_secs() < 20, "it does not come");
        std::thread::yield_now();
        runtime.update(|_, _| ());
        settle(runtime);
    }
}

const IMAGES: [(&str, &str); 7] = [
    ("late-images", "The two curves"),
    ("late-images", "After"),
    ("late-images", "a lamp"),
    ("late-images", "The harbour"),
    ("late-tiles", "chart.png"),
    ("late-tiles", "south.png"),
    ("late-tiles", "before.png"),
];

/// "Retry" goes when the image is there, and the keyboard is on the image then.
#[test]
fn an_image_that_comes_has_the_keyboard_of_its_retry() {
    for (scene, image) in IMAGES
        .into_iter()
        .filter(|(scene, _)| *scene == "late-images")
    {
        let mut runtime = tried(scene, image);
        comes(&mut runtime, |runtime| {
            labelled(runtime, &retry(image)).is_none()
                && is_on(runtime, &format!("Preview {image}"))
        });
        runtime.key(KeyEvent::from(Key::Enter));
        settle(&mut runtime);
        assert!(runtime.find("preview").is_some(), "{image} is not opened");
    }
}

/// And on what says why, when it is gone for good or the connection is.
#[test]
fn what_is_left_of_an_image_has_the_keyboard_of_its_retry() {
    for (scene, image) in IMAGES {
        let mut runtime = tried(scene, image);
        refused(&mut runtime, "AssetWorkspaceAssetNotFoundError", "It went.");
        assert!(labelled(&runtime, &retry(image)).is_none(), "{image}");
        assert!(is_on_what_is_left(&runtime, image), "{image}");

        let mut runtime = tried(scene, image);
        refused(&mut runtime, "", WHY);
        runtime.focus_by_role("button", &retry(image));
        settle(&mut runtime);
        breaks(&mut runtime);
        assert!(is_on_what_is_left(&runtime, image), "{image}");
        // It is asked for again by itself, and the keyboard stays where it is.
        let place = held(&runtime);
        comes_back(&mut runtime);
        assert_eq!(held(&runtime), place, "{image}");
        assert!(is_on_what_is_left(&runtime, image), "{image}");
        refused(&mut runtime, "", WHY);
        assert_eq!(held(&runtime), place, "{image}");
    }
}

/// The ring is for who uses the keys, and it is how "Retry" was pressed that counts.
#[test]
fn what_has_the_keyboard_after_retry_has_a_ring_only_after_a_key() {
    for by_key in [true, false] {
        crate::still::forget();
        let image = "The two curves";
        let mut runtime = tried_by("late-images", image, by_key);
        comes(&mut runtime, |runtime| {
            labelled(runtime, &retry(image)).is_none()
                && is_on(runtime, &format!("Preview {image}"))
        });
        assert_eq!(rings(&runtime), by_key, "the image");

        crate::still::forget();
        let mut runtime = tried_by("late-images", image, by_key);
        refused(&mut runtime, "AssetWorkspaceAssetNotFoundError", "It went.");
        assert!(is_on_what_is_left(&runtime, image));
        assert_eq!(rings(&runtime), by_key, "what is left of it");
    }
}

#[test]
fn the_large_view_says_why_and_tries_again() {
    let mut runtime = scene("late-viewer");
    let button = |runtime: &Runtime<App>| {
        let mut all = runtime.elements().into_iter();
        let label = retry("The two curves");
        let found = all.find(|one| {
            one.label.as_deref() == Some(label.as_str()) && one.path.contains("preview")
        });
        found.map(|one| one.path)
    };
    let before = files(&runtime, "curves.png");
    runtime.click(&button(&runtime).expect("Retry"));
    settle(&mut runtime);
    assert_eq!(files(&runtime, "curves.png"), before + 1);
    runtime.update(|_, tx| tx.focus_when_shown_in("preview", "late-retry", true));
    settle(&mut runtime);
    refused(&mut runtime, "AssetWorkspaceAssetNotFoundError", "It went.");
    assert!(button(&runtime).is_none());
    assert!(held(&runtime).contains("/preview/"), "not behind it");
}

#[test]
fn earlier_messages_say_why_and_what_waits_for_the_connection() {
    let runtime = scene("late-earlier");
    let why = "Couldn't load earlier messages: The server did not answer in time.";
    assert!(with_words(&runtime, why).is_some());
    assert!(labelled(&runtime, "Retry loading earlier messages").is_some());
    let runtime = scene("late-earlier-away");
    let away = "Not connected. Earlier messages load when the connection is back.";
    assert!(with_words(&runtime, away).is_some());
    assert!(with_words(&runtime, "Load earlier messages").is_none());
}

#[test]
fn all_of_it_is_in_a_window_400_wide() {
    for (name, label) in [
        ("late-images", retry("The harbour")),
        ("late-images", retry("a lamp")),
        ("late-earlier", "Retry loading earlier messages".to_owned()),
        ("late-diff", RETRY_DIFF.to_owned()),
    ] {
        let runtime = scene_in(name, (400.0, 1600.0), || scenes::NOW);
        let [x, _, wide, _] = labelled(&runtime, &label).expect(&label).rect;
        assert!(x >= 0.0 && x + wide <= 400.0, "{label}: {x} {wide}");
    }
}

#[test]
fn the_diff_of_an_approval_says_why_and_is_tried_again() {
    let opened = |runtime: &Runtime<App>| {
        let opened = actions(runtime).iter().filter(
            |action| matches!(action, Action::Details { item, open: true } if item == "change"),
        );
        opened.count()
    };
    let mut runtime = scene("late-diff");
    assert!(with_words(&runtime, DIFF).is_some());
    let before = opened(&runtime);
    let button = labelled(&runtime, RETRY_DIFF).expect("Retry");
    runtime.click(&button.path);
    settle(&mut runtime);
    assert_eq!(opened(&runtime), before + 1);
    runtime.focus_by_role("button", RETRY_DIFF);
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    assert_eq!(opened(&runtime), before + 2);
    // The other file's diff has one of its own, which says so.
    let other = labelled(&runtime, "Retry loading the diff of tests/flicker.rs").expect("Retry");
    runtime.click(&other.path);
    settle(&mut runtime);
    assert_eq!(opened(&runtime), before + 2);

    let runtime = scene("late-diff-away");
    let away = "Not connected. The diff loads when the connection is back.";
    assert!(with_words(&runtime, away).is_some());
    assert!(labelled(&runtime, RETRY_DIFF).is_none());
}

/// What was asked of a change in another thread.
fn steps(runtime: &Runtime<App>, thread: &str) -> Vec<u64> {
    let asked = actions(runtime).iter().filter_map(|action| match action {
        Action::Call { number, call }
            if call.method == "orchestration.getTurnItem"
                && call.payload["threadId"] == thread
                && call.payload["itemId"] == "aside-change" =>
        {
            Some(*number)
        }
        _ => None,
    });
    asked.collect()
}

fn answer(runtime: &mut Runtime<App>, number: u64, answer: Result<Value, Refusal>) {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.heard(Event::Answered { number, answer });
    });
    settle(runtime);
}

fn locked() -> Result<Value, Refusal> {
    Err(Refusal {
        tag: "OrchestrationV2GetThreadProjectionError".to_owned(),
        text: "The database is locked".to_owned(),
    })
}

/// A change that waits for an approval, with its diff open.
fn change() -> ([Value; 2], Value) {
    let of_call = |id: &str, kind: &str, more: Value| {
        let mut item = item(id, kind, more);
        item["providerTurnId"] = "turn".into();
        item["nativeItemRef"] = json!({"driver": "claudeAgent", "nativeId": "n"});
        item
    };
    let items = [
        of_call(
            "aside-change",
            "file_change",
            json!({"fileName": "src/lamp.rs", "operation": "edit", "additions": 2,
                "deletions": 1}),
        ),
        of_call(
            "aside-asks",
            "approval_request",
            json!({"requestId": "let-me", "requestKind": "file-change", "ordinal": 2,
                "prompt": "Edit the lamp"}),
        ),
    ];
    (items, json!([request("let-me", "file-change", "pending")]))
}

fn review(runtime: &mut Runtime<App>) {
    runtime.update(|app, _| {
        app.main_mut().expect("the main screen").review("let-me");
    });
    settle(runtime);
}

/// Goes through it where the change is `thread`'s.
fn of_another_thread(mut runtime: Runtime<App>, thread: &str) {
    review(&mut runtime);
    let asked = steps(&runtime, thread);
    assert_eq!(asked.len(), 1);
    assert!(with_words(&runtime, "Loading diff…").is_some());
    answer(&mut runtime, asked[0], locked());
    assert!(with_words(&runtime, DIFF).is_some());

    let button = labelled(&runtime, RETRY_LAMP).expect("Retry");
    runtime.click(&button.path);
    settle(&mut runtime);
    let asked = steps(&runtime, thread);
    assert_eq!(asked.len(), 2);
    assert!(with_words(&runtime, DIFF).is_some(), "until the answer");
    let button = labelled(&runtime, "Loading the diff of src/lamp.rs again").expect("Retrying");
    runtime.click(&button.path);
    settle(&mut runtime);
    assert_eq!(steps(&runtime, thread).len(), 2);
    answer(&mut runtime, asked[1], locked());

    breaks(&mut runtime);
    let away = "locked. It is tried again when the connection is back.";
    assert!(with_words(&runtime, away).is_some());
    comes_back(&mut runtime);
    let asked = steps(&runtime, thread);
    assert_eq!(asked.len(), 3);
    let lost = Err(Refusal {
        tag: NOT_REACHED.to_owned(),
        text: "The server did not confirm it in time.".to_owned(),
    });
    answer(&mut runtime, asked[2], lost);
    assert_eq!(steps(&runtime, thread).len(), 4, "lost before this one");
}

#[test]
fn the_diff_of_a_side_chats_approval_is_tried_again() {
    let mut runtime = side_scene("tools");
    let (items, requests) = change();
    hear(&mut runtime, &items, &requests);
    of_another_thread(runtime, ASIDE);
}

#[test]
fn the_diff_of_a_subagents_approval_is_tried_again() {
    let mut runtime = scene("subagent-approvals");
    let (items, requests) = change();
    hear_of(&mut runtime, "oil-thread", &items, &requests);
    of_another_thread(runtime, "oil-thread");
}

/// An image in a table, a sign between words and one with a line of its own, each of a size that is
/// known: the connection goes and comes, and no line moves.
#[test]
fn an_image_of_known_size_keeps_its_place_without_a_connection() {
    for width in [1360.0, 400.0] {
        let mut runtime = scene_in("late-images-sized-away", (width, 2000.0), || scenes::NOW);
        comes_back(&mut runtime);
        let images = |runtime: &Runtime<App>| -> Vec<[f32; 4]> {
            { runtime.elements().into_iter() }
                .filter(|one| {
                    one.key
                        .as_deref()
                        .is_some_and(|key| key.starts_with("image-"))
                })
                .map(|one| one.rect)
                .collect()
        };
        let before = images(&runtime);
        assert_eq!(before.len(), 5);
        breaks(&mut runtime);
        for image in ["The two curves", "Before", "a lamp", "The harbour"] {
            let away =
                format!("Not connected. The image “{image}” loads when the connection is back.");
            assert!(labelled(&runtime, &away).is_some(), "{image}");
        }
        assert_eq!(images(&runtime), before, "{width}");
        comes_back(&mut runtime);
        assert_eq!(images(&runtime), before, "{width}");
    }
}

/// One that failed is as large as the image, where its words have room.
#[test]
fn an_image_of_known_size_that_failed_is_as_large_as_it() {
    let runtime = scene_in("late-images-sized", (1360.0, 2000.0), || scenes::NOW);
    let of = |image: &str| labelled(&runtime, &lost(image)).expect(image).rect;
    let [_, _, wide, high] = of("The harbour");
    assert_eq!((wide, high), (300.0, 190.0));
    // Both stand in one line, the one beside the other.
    let (before, after) = (of("Before"), of("After"));
    assert!(after[0] >= before[0] + before[2], "{before:?} {after:?}");
    assert!((after[1] - before[1]).abs() < 1.0, "{before:?} {after:?}");
    // In a narrow thread what it says and its button are in sight.
    let runtime = scene_in("late-images-sized", (400.0, 2000.0), || scenes::NOW);
    let [x, _, wide, _] = labelled(&runtime, &retry("The harbour"))
        .expect("Retry")
        .rect;
    assert!(x + wide <= 400.0, "{x} {wide}");
}

#[test]
fn images_that_failed_one_under_the_other_do_not_touch() {
    let runtime = scene_in("late-images", (1360.0, 2000.0), || scenes::NOW);
    let of = |image: &str| labelled(&runtime, &lost(image)).expect(image).rect;
    let (before, after) = (of("Before"), of("After"));
    assert!(
        after[1] >= before[1] + before[3] + 7.0,
        "{before:?} {after:?}"
    );
}

/// The same image twice in one answer: each place has a key of its own, which stays, and the
/// keyboard is where the button was that was pressed.
#[test]
fn of_an_image_that_stands_twice_the_one_that_was_tried_has_the_keyboard() {
    let twice = "First ![The lamp](signs/lamp.png) and again:\n\n![The lamp](signs/lamp.png)\n\n\
        | Page |\n|---|\n| ![The lamp](signs/lamp.png) |\n";
    for at in 0..3 {
        let mut runtime = scene_in("late-images", (1360.0, 2000.0), || scenes::NOW);
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            let mut view = main.view.clone();
            let thread = view.thread.as_mut().expect("a thread");
            let thread = std::sync::Arc::make_mut(thread);
            let mut items = thread.items.to_vec();
            let item = std::sync::Arc::make_mut(&mut items[1]);
            if let Kind::Assistant { text, .. } = &mut item.kind {
                *text = twice.into();
            }
            thread.items = items.into();
            main.show_at_once(view);
            main.want_answer_media("said");
        });
        settle(&mut runtime);
        refused(&mut runtime, "", WHY);
        let places = |runtime: &Runtime<App>| -> Vec<ElementInfo> {
            { runtime.elements().into_iter() }
                .filter(|one| one.label.as_deref() == Some(&lost("The lamp")))
                .collect()
        };
        let before = places(&runtime);
        assert_eq!(before.len(), 3);
        let keys: std::collections::HashSet<_> = before.iter().map(|one| &one.key).collect();
        assert_eq!(keys.len(), 3, "{keys:?}");
        let button = { runtime.elements().into_iter() }
            .find(|one| {
                one.key.as_deref() == Some("late-retry") && one.path.starts_with(&before[at].path)
            })
            .expect("Retry");
        runtime.click(&button.path);
        settle(&mut runtime);
        let paths = |all: Vec<ElementInfo>| -> Vec<String> {
            all.into_iter().map(|one| one.path).collect()
        };
        assert_eq!(
            paths(places(&runtime)),
            paths(before.clone()),
            "nothing moves"
        );
        let key = before[at].key.clone().expect("a key");
        let scope = key.clone();
        runtime.update(move |_, tx| tx.focus_when_shown_in(scope, "late-retry", true));
        settle(&mut runtime);
        refused(&mut runtime, "AssetWorkspaceAssetNotFoundError", "It went.");
        assert!(held(&runtime).ends_with(&key), "{at}: {}", held(&runtime));
    }
}

fn viewer_asks(runtime: &Runtime<App>) -> usize {
    files(runtime, "curves.png")
}

/// "Retry" of the large view, pressed by the keyboard.
fn viewer_tried() -> Runtime<App> {
    let mut runtime = scene("late-viewer");
    runtime.update(|_, tx| tx.focus_when_shown_in("preview", "late-retry", true));
    settle(&mut runtime);
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    assert!(held(&runtime).ends_with("/late-retry"));
    runtime
}

#[test]
fn a_file_over_the_limit_says_so_in_the_large_view_and_is_got_once() {
    let mut runtime = viewer_tried();
    let before = viewer_asks(&runtime);
    let long = "The server's answer cannot be read: length limit exceeded";
    refused(&mut runtime, NOT_REACHED, long);
    assert_eq!(viewer_asks(&runtime), before);
    let tile = main_of(&runtime).viewer().expect("the large view").tile();
    assert!(tile.failed() && !tile.unreached());
    assert!(
        held(&runtime).ends_with("/close-preview"),
        "{}",
        held(&runtime)
    );
}

#[test]
fn a_servers_error_is_said_in_the_large_view_at_once() {
    let mut runtime = viewer_tried();
    let before = viewer_asks(&runtime);
    let why = "The server answered with 500 Internal Server Error.";
    refused(&mut runtime, NOT_REACHED, why);
    assert_eq!(viewer_asks(&runtime), before);
    let tile = main_of(&runtime).viewer().expect("the large view").tile();
    assert!(tile.failed() && !tile.unreached());
    assert!(held(&runtime).ends_with("/late-retry"));
}

#[test]
fn the_large_views_retry_leaves_the_keyboard_a_place_when_the_line_is_cut() {
    let mut runtime = viewer_tried();
    breaks(&mut runtime);
    let place = held(&runtime);
    assert!(place.ends_with("/close-preview"), "{place}");
    let mut runtime = viewer_tried();
    // Given up by the client; the second time it is not asked for by itself.
    for _ in 0..2 {
        refused(&mut runtime, NOT_REACHED, "The connection broke.");
    }
    let place = held(&runtime);
    assert!(place.ends_with("/look-again"), "{place}");
}

/// Two changes wait, with their diffs open: the keyboard goes to the card whose diff came.
#[test]
fn a_diff_that_comes_leaves_the_keyboard_on_its_own_card() {
    let mut runtime = side_scene("tools");
    let (items, _) = change();
    let renamed = |from: &Value, pairs: &[(&str, &str)]| {
        let words = pairs.iter().fold(from.to_string(), |words, (from, to)| {
            words.replace(from, to)
        });
        serde_json::from_str::<Value>(&words).expect("an item")
    };
    let others = [
        ("aside-change", "other-change"),
        ("aside-asks", "other-asks"),
        ("let-me", "me-too"),
        ("\"turn\"", "\"other-turn\""),
        ("\"n\"", "\"other-n\""),
        ("src/lamp.rs", "src/horn.rs"),
    ];
    let mut all = items.to_vec();
    all.extend(items.iter().map(|one| renamed(one, &others)));
    let requests = json!([
        request("let-me", "file-change", "pending"),
        request("me-too", "file-change", "pending"),
    ]);
    hear(&mut runtime, &all, &requests);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.review("let-me");
        main.review("me-too");
    });
    settle(&mut runtime);
    let asked = |runtime: &Runtime<App>, item: &str| -> Vec<u64> {
        { actions(runtime).iter() }
            .filter_map(|action| match action {
                Action::Call { number, call } if call.payload["itemId"] == item => Some(*number),
                _ => None,
            })
            .collect()
    };
    for (item, label) in [
        ("aside-change", RETRY_LAMP),
        ("other-change", "Retry loading the diff of src/horn.rs"),
    ] {
        let number = asked(&runtime, item)[0];
        answer(&mut runtime, number, locked());
        assert!(labelled(&runtime, label).is_some(), "{label}");
    }
    let reviews = |runtime: &Runtime<App>| -> Vec<String> {
        { runtime.elements().into_iter() }
            .filter(|one| one.key.as_deref() == Some("review"))
            .map(|one| one.path)
            .collect()
    };
    let both = reviews(&runtime);
    assert_eq!(both.len(), 2, "{both:?}");
    for (at, (item, label)) in [
        ("other-change", "Retry loading the diff of src/horn.rs"),
        ("aside-change", RETRY_LAMP),
    ]
    .into_iter()
    .enumerate()
    {
        runtime.focus_by_role("button", label);
        runtime.key(KeyEvent::from(Key::Enter));
        settle(&mut runtime);
        let number = asked(&runtime, item)[1];
        let diff = "@@ -1 +1 @@\n-dark\n+lit\n";
        let whole = json!({"item": {"id": item, "type": "file_change", "runId": "run",
            "nodeId": "node", "ordinal": 1, "status": "running", "fileName": "src/x.rs",
            "diffStr": diff}});
        answer(&mut runtime, number, Ok(whole));
        assert!(labelled(&runtime, label).is_none(), "{label}");
        assert_eq!(held(&runtime), both[1 - at], "{item}");
    }
}

/// The server says that it may not be read: no button, and the next connection asks for nothing.
#[test]
fn a_diff_that_no_second_try_brings_has_no_retry() {
    let mut runtime = side_scene("tools");
    let (items, requests) = change();
    hear(&mut runtime, &items, &requests);
    review(&mut runtime);
    let asked = steps(&runtime, ASIDE);
    let denied = Err(Refusal {
        tag: "EnvironmentAuthorizationError".to_owned(),
        text: "The database is locked".to_owned(),
    });
    answer(&mut runtime, asked[0], denied);
    assert!(with_words(&runtime, DIFF).is_some());
    assert!(labelled(&runtime, RETRY_LAMP).is_none());
    breaks(&mut runtime);
    comes_back(&mut runtime);
    assert!(with_words(&runtime, DIFF).is_some());
    assert_eq!(steps(&runtime, ASIDE).len(), 1);
}

#[test]
fn earlier_messages_are_asked_for_again_by_the_next_connection() {
    let loads = |runtime: &Runtime<App>| {
        let all = actions(runtime).iter();
        all.filter(|action| matches!(action, Action::LoadOlder))
            .count()
    };
    let mut runtime = scene("late-earlier");
    let before = loads(&runtime);
    // As the client tells of it: what was lost can be asked for again (`older_lost`).
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut view = main.view.clone();
        let thread = view.thread.as_mut().expect("a thread");
        std::sync::Arc::make_mut(thread).older = Older::More;
        view.connection = Connection::Waiting {
            failures: 2,
            reason: "The server cannot be reached".into(),
        };
        main.show_at_once(view);
    });
    settle(&mut runtime);
    let why = "It is tried again when the connection is back.";
    assert!(with_words(&runtime, why).is_some());
    assert_eq!(loads(&runtime), before);
    comes_back(&mut runtime);
    runtime.update(|app, tx| {
        talia_native::app::poll(app, 0.0, tx);
    });
    settle(&mut runtime);
    assert_eq!(loads(&runtime), before + 1);
}

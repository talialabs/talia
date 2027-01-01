//! The server's speech engine on Settings → Voice, and a model tried with a made-up microphone.

use std::cell::Cell;
use std::rc::Rc;

use rune::{ElementInfo, Key, KeyEvent, Runtime};
use talia_native::app::App;
use talia_native::app::dictation::Microphone;
use talia_native::app::settings::Page;
use talia_native::dictation_scenes::{self, asked, engine, listed};
use talia_native::microphone::{Opened, Recording};
use talia_native::{SIZE, scenes};
use talia_native_client::dictation::{Ask, Heard, ModelChange, Way};
use talia_native_client::{Event, Session, Store};
use talia_native_testing::Home;

use crate::modal_keys::{tab_goes_on, tab_goes_on_from};
use crate::window::{main_of, toast, toasted};
use crate::{scene_with, settle};

thread_local! {
    static CLOCK: Cell<i64> = const { Cell::new(scenes::NOW) };
}

const RESTING: [(&str, &str, u64, bool); 2] = [
    ("Small", "installed", 0, true),
    ("Large", "downloadable", 0, false),
];

fn click(runtime: &mut Runtime<App>, key: &str) {
    // The models are in a box that scrolls by itself.
    if key.starts_with("model-") {
        runtime.update(|_, tx| tx.scroll_center("speech-model-list".to_owned()));
        settle(runtime);
    }
    let seen = key.to_owned();
    runtime.update(move |_, tx| tx.scroll_into_view(seen));
    settle(runtime);
    runtime.click(key);
    settle(runtime);
}

/// The settings of a server whose engine has a model, with nothing on its way. Each test keeps
/// what it chooses in a folder of its own.
fn resting() -> (Home, Runtime<App>) {
    resting_in(Home::new())
}

fn resting_in(home: Home) -> (Home, Runtime<App>) {
    let folder = home.path().to_owned();
    let mut runtime = scene_with(folder, "speech-models", SIZE, || CLOCK.with(Cell::get));
    answer_list(&mut runtime);
    (home, runtime)
}

fn answer_list(runtime: &mut Runtime<App>) {
    let main = runtime.state.main_mut().expect("the main screen");
    main.may_write(Some(true));
    main.may_read(Some(true));
    listed(main, &RESTING);
    settle(runtime);
}

fn changes(runtime: &Runtime<App>) -> Vec<(ModelChange, String)> {
    asked(main_of(runtime))
        .iter()
        .filter_map(|ask| match ask {
            Ask::Model { change, id, .. } => Some((*change, id.clone())),
            _ => None,
        })
        .collect()
}

fn hear(runtime: &mut Runtime<App>, number: u64, heard: Heard) {
    let main = runtime.state.main_mut().expect("the main screen");
    main.heard(Event::Voice { number, heard });
    settle(runtime);
}

/// The server's answer to the newest change.
fn answered(runtime: &mut Runtime<App>, done: Result<(), &str>) {
    let number = { asked(main_of(runtime)).into_iter().rev() }
        .find_map(|ask| match ask {
            Ask::Model { number, .. } => Some(*number),
            _ => None,
        })
        .expect("a change");
    hear(runtime, number, Heard::Changed(done.map_err(str::to_owned)));
    answer_list(runtime);
}

fn element(runtime: &Runtime<App>, key: &str) -> Option<ElementInfo> {
    let mut all = runtime.elements().into_iter();
    all.find(|one| one.key.as_deref() == Some(key) && !one.exiting)
}

fn disabled(runtime: &Runtime<App>, key: &str) -> bool {
    element(runtime, key).expect("the control").disabled
}

#[test]
fn the_hardware_the_unloading_and_the_streaming_are_chosen() {
    let (_home, mut runtime) = resting();
    assert!(main_of(&runtime).voice_device().streaming);
    click(&mut runtime, "speech-streaming");
    assert!(!main_of(&runtime).voice_device().streaming);

    click(&mut runtime, "speech-hardware");
    click(&mut runtime, "speech-choice:gpu:0");
    // Nothing else is changed until it is answered.
    assert!(disabled(&runtime, "speech-unload"));
    assert!(disabled(&runtime, "model-download"));
    answered(&mut runtime, Ok(()));
    click(&mut runtime, "speech-unload");
    click(&mut runtime, "speech-choice:never");
    answered(&mut runtime, Ok(()));
    click(&mut runtime, "speech-unload-now");
    answered(&mut runtime, Err("The server is busy with another model."));
    assert_eq!(
        toasted(&runtime),
        toast(
            "Could not unload the model",
            "The server is busy with another model."
        )
    );
    let expected = [
        (ModelChange::Hardware, "gpu:0".to_owned()),
        (ModelChange::UnloadTimeout, "never".to_owned()),
        (ModelChange::Unload, String::new()),
    ];
    assert_eq!(changes(&runtime), expected);
}

#[test]
fn a_file_on_the_server_is_used_and_a_refused_path_is_kept() {
    let (_home, mut runtime) = resting();
    assert!(disabled(&runtime, "speech-model-link"));
    click(&mut runtime, "speech-model-path");
    for letter in "/srv/models".chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(&mut runtime);
    click(&mut runtime, "speech-model-link");
    answered(&mut runtime, Err("No speech model was found at that path."));
    assert_eq!(&*main_of(&runtime).model_path().text, "/srv/models");
    click(&mut runtime, "speech-model-link");
    answered(&mut runtime, Ok(()));
    assert_eq!(&*main_of(&runtime).model_path().text, "");
    let link = (ModelChange::Link, "/srv/models".to_owned());
    assert_eq!(changes(&runtime), [link.clone(), link]);
    // A session that may not read the server's files names none of them.
    let main = runtime.state.main_mut().expect("the main screen");
    main.may_read(Some(false));
    settle(&mut runtime);
    assert!(runtime.find("speech-model-path").is_none());
}

#[test]
fn without_the_right_nothing_of_the_engine_is_changed() {
    let (_home, mut runtime) = resting();
    let main = runtime.state.main_mut().expect("the main screen");
    main.may_write(Some(false));
    settle(&mut runtime);
    for key in [
        "model-download",
        "model-delete",
        "speech-hardware",
        "speech-unload",
        "speech-unload-now",
    ] {
        assert!(disabled(&runtime, key), "{key}");
    }
}

#[derive(Default, Clone)]
struct Mic(Rc<Cell<u32>>);

struct Guard(Rc<Cell<u32>>);

impl Drop for Guard {
    fn drop(&mut self) {
        self.0.set(self.0.get() - 1);
    }
}

impl Mic {
    fn microphone(&self) -> Microphone {
        let open = Rc::clone(&self.0);
        Rc::new(move |_, mut hear, _| {
            open.set(open.get() + 1);
            hear(&dictation_scenes::voice());
            let guard = Guard(Rc::clone(&open));
            Ok(Opened::Recording(Recording {
                rate: 16_000,
                lost: Box::new(move || {
                    let _open = &guard;
                    false
                }),
            }))
        })
    }
}

/// [`resting`] with a microphone that counts how often it is open.
fn trying() -> (Home, Runtime<App>, Mic) {
    trying_in(Home::new())
}

fn trying_in(home: Home) -> (Home, Runtime<App>, Mic) {
    let (home, mut runtime) = resting_in(home);
    let mic = Mic::default();
    let main = runtime.state.main_mut().expect("the main screen");
    let chosen = main.voice_choice();
    main.dictation.set_up(Some(mic.microphone()), false, chosen);
    settle(&mut runtime);
    (home, runtime, mic)
}

/// What the app does when something woke it.
fn woken(runtime: &mut Runtime<App>) {
    runtime.update(|app, tx| {
        talia_native::app::poll(app, 0.0, tx);
    });
    settle(runtime);
}

/// The number of the newest recording, and how it was to be written down.
fn started(runtime: &Runtime<App>) -> (u64, Way, bool) {
    asked(main_of(runtime))
        .iter()
        .rev()
        .find_map(|ask| match ask {
            Ask::Start {
                number,
                way,
                options,
                ..
            } => Some((*number, *way, options.after_only)),
            _ => None,
        })
        .expect("a recording")
}

fn words(runtime: &Runtime<App>) -> Option<String> {
    element(runtime, "model-test-words").and_then(|one| one.label)
}

#[test]
fn the_chosen_model_is_tried_and_the_microphone_is_closed_again() {
    let (_home, mut runtime, mic) = trying();
    click(&mut runtime, "speech-streaming");
    click(&mut runtime, "model-test");
    assert_eq!(mic.0.get(), 1);
    let (number, way, after_only) = started(&runtime);
    assert!(way == Way::Server && after_only);
    let partial = Heard::Partial {
        committed: "check ".to_owned(),
        tentative: "this".to_owned(),
    };
    hear(&mut runtime, number, partial);
    assert_eq!(
        words(&runtime).as_deref(),
        Some("Test transcript: check this")
    );
    click(&mut runtime, "model-test-stop");
    assert_eq!(mic.0.get(), 0);
    let finished = |ask: &&Ask| matches!(ask, Ask::Finish { number: of } if *of == number);
    assert!(asked(main_of(&runtime)).iter().any(finished));
    hear(&mut runtime, number, Heard::Transcript(" ".to_owned()));
    assert_eq!(
        words(&runtime).as_deref(),
        Some("Test transcript: No speech recognized. Try again.")
    );
    // The words are not for the message field.
    assert_eq!(main_of(&runtime).draft_words(), "");
    click(&mut runtime, "model-test-close");
    assert!(runtime.find("model-test-box").is_none());
}

#[test]
fn a_test_ends_when_the_page_is_left_or_another_model_is_chosen() {
    let (_home, mut runtime, mic) = trying();
    click(&mut runtime, "model-test");
    let (number, ..) = started(&runtime);
    let main = runtime.state.main_mut().expect("the main screen");
    main.close_settings();
    settle(&mut runtime);
    assert_eq!(mic.0.get(), 0);
    let last = asked(main_of(&runtime));
    assert!(
        last.iter()
            .any(|ask| matches!(ask, Ask::Cancel { number: of } if *of == number))
    );
    assert!(matches!(last.last(), Some(Ask::ModelsUnseen)));
    // What comes late for it is nobody's.
    hear(&mut runtime, number, Heard::Transcript("late".to_owned()));
    assert_eq!(main_of(&runtime).draft_words(), "");

    let (_home, mut runtime, mic) = trying();
    click(&mut runtime, "model-test");
    let main = runtime.state.main_mut().expect("the main screen");
    listed(main, &[("Small", "installed", 0, false)]);
    settle(&mut runtime);
    assert_eq!(mic.0.get(), 0);
    assert!(main_of(&runtime).model_test().is_none());
    assert_eq!(engine().acceleration, "auto");
}

/// Another server is shown, or one is added: a test of a model records nothing from then on.
#[test]
fn another_server_closes_the_microphone_of_a_models_test() {
    for switching in [false, true] {
        let home = Home::new();
        let store = Store::new(home.path().to_owned());
        for id in ["beacon", "atlas"] {
            let session = Session {
                origin: "http://127.0.0.1:1".to_owned(),
                environment_id: id.to_owned(),
                label: id.to_owned(),
                token: "none".into(),
            };
            store.save(&session).expect("kept");
        }
        let (_home, mut runtime, mic) = trying_in(home);
        runtime.state.machines.current = Some("atlas".to_owned());
        click(&mut runtime, "model-test");
        assert_eq!(mic.0.get(), 1);
        let (number, ..) = started(&runtime);
        if switching {
            runtime.update(|app, tx| app.switch_machine("beacon", tx));
        } else {
            runtime.update(|app, _| app.add_machine());
        }
        settle(&mut runtime);
        assert_eq!(mic.0.get(), 0, "switching: {switching}");
        let parked = runtime.state.machines.parked("atlas").expect("put aside");
        assert!(parked.model_test().is_none());
        let asks = asked(parked);
        let cancelled = |ask: &&Ask| matches!(ask, Ask::Cancel { number: of } if *of == number);
        assert!(asks.iter().any(cancelled));
        assert!(matches!(asks.last(), Some(Ask::ModelsUnseen)));
        if !switching {
            // Back on it, with its page open, the models are looked at again.
            runtime.update(App::leave_pairing);
            settle(&mut runtime);
            let main = main_of(&runtime);
            assert_eq!(main.settings_page(), Some(Page::Voice));
            let again = |ask: &&Ask| matches!(ask, Ask::Models { .. });
            let after = asked(main).into_iter().rev();
            let after: Vec<_> = after
                .take_while(|ask| !matches!(ask, Ask::ModelsUnseen))
                .collect();
            assert!(after.iter().any(again));
        }
    }
}

#[test]
fn a_look_at_the_list_that_fails_takes_nothing_away() {
    let (_home, mut runtime, mic) = trying();
    click(&mut runtime, "model-test");
    let number = { asked(main_of(&runtime)).into_iter().rev() }
        .find_map(|ask| match ask {
            Ask::Models { number } => Some(*number),
            _ => None,
        })
        .expect("asked");
    let failed = Heard::Models(Err("Not connected.".to_owned()));
    hear(&mut runtime, number, failed);
    assert_eq!(mic.0.get(), 1);
    assert!(runtime.find("model-test-stop").is_some());
    assert!(runtime.find("model-download").is_some());
}

#[test]
fn a_test_stops_by_itself_after_a_minute_and_says_so() {
    let (_home, mut runtime, mic) = trying();
    click(&mut runtime, "model-test");
    woken(&mut runtime);
    CLOCK.with(|clock| clock.set(clock.get() + 59_000));
    woken(&mut runtime);
    assert_eq!(mic.0.get(), 1);
    assert!(runtime.find("model-test-cut").is_none());
    CLOCK.with(|clock| clock.set(clock.get() + 1_000));
    woken(&mut runtime);
    assert_eq!(mic.0.get(), 0);
    let (number, ..) = started(&runtime);
    let finished = |ask: &&Ask| matches!(ask, Ask::Finish { number: of } if *of == number);
    assert!(asked(main_of(&runtime)).iter().any(finished));
    assert!(runtime.find("model-test-cut").is_some());
}

#[test]
fn a_session_that_may_not_is_told_why_and_asked_in_words_that_hold() {
    let (_home, mut runtime) = resting();
    assert!(runtime.find("speech-locked").is_none());
    let main = runtime.state.main_mut().expect("the main screen");
    main.may_write(Some(false));
    settle(&mut runtime);
    let why = element(&runtime, "speech-locked").and_then(|one| one.label);
    assert_eq!(
        why.as_deref(),
        Some("This device is not allowed to change settings on atlas.")
    );
    let main = runtime.state.main_mut().expect("the main screen");
    main.may_write(Some(true));
    main.may_read(Some(false));
    settle(&mut runtime);
    click(&mut runtime, "model-delete");
    let said: Vec<String> = { runtime.elements().into_iter() }
        .filter_map(|one| one.text)
        .collect();
    let said = said.join("\n");
    assert!(said.contains("Remove Small?"), "{said}");
    assert!(said.contains("A file that was linked from disk stays there"));
}

fn labels(runtime: &Runtime<App>, key: &str) -> Vec<String> {
    { runtime.elements().into_iter() }
        .filter(|one| one.key.as_deref() == Some(key) && !one.exiting)
        .filter_map(|one| one.label)
        .collect()
}

fn typed(runtime: &mut Runtime<App>, key: &str, words: &str) {
    click(runtime, key);
    for letter in words.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(runtime);
}

/// Which of the two models are listed: the chosen one has "Delete", the other "Download".
fn shown(runtime: &Runtime<App>) -> (bool, bool) {
    let small = runtime.find("model-delete").is_some();
    (small, runtime.find("model-download").is_some())
}

#[test]
fn a_row_says_what_its_model_was_measured_at_and_is_good_for() {
    let (_home, runtime) = resting();
    let mut facts = labels(&runtime, "model-facts");
    facts.sort();
    assert_eq!(
        facts,
        [
            "English: B (4% error) · Speed: 12 s / 30 s · 3 languages · 200 MB",
            "English: B (8.25% error) · Speed: 3 s / 30 s · 2 languages · 200 MB",
        ]
    );
    let roles = labels(&runtime, "model-role");
    let first = |one: &&String| one.starts_with("Recommended: ");
    assert_eq!(roles.iter().filter(first).count(), 1, "{roles:?}");
    assert_eq!(labels(&runtime, "model-streams").len(), 1);
    // Nothing is on its way, so there is no bar.
    assert!(runtime.find("model-bar").is_none());
}

#[test]
fn a_download_that_runs_is_drawn_as_a_bar_too() {
    let (_home, mut runtime) = resting();
    let main = runtime.state.main_mut().expect("the main screen");
    listed(main, &[("Small", "downloading", 100, false)]);
    settle(&mut runtime);
    assert_eq!(labels(&runtime, "model-bar"), ["Small download progress"]);
}

#[test]
fn the_search_narrows_the_models_and_escape_empties_it() {
    let (_home, mut runtime) = resting();
    assert_eq!(shown(&runtime), (true, true));
    typed(&mut runtime, "speech-model-search", "lar");
    assert_eq!(shown(&runtime), (false, true));
    typed(&mut runtime, "speech-model-search", "zzz");
    assert_eq!(shown(&runtime), (false, false));
    assert!(runtime.find("speech-models-none").is_some());
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert_eq!(shown(&runtime), (true, true));
    assert_eq!(main_of(&runtime).settings_page(), Some(Page::Voice));
}

#[test]
fn the_models_are_chosen_by_every_picked_language_and_by_what_is_downloaded() {
    let (_home, mut runtime) = resting();
    click(&mut runtime, "speech-languages-trigger");
    // German beside the person's own English: only one model speaks both.
    click(&mut runtime, "speech-languages-option-de");
    assert_eq!(shown(&runtime), (false, true));
    click(&mut runtime, "speech-languages-option-all");
    assert_eq!(shown(&runtime), (true, true));
    // With no language picked nothing is recommended.
    assert!(labels(&runtime, "model-role").is_empty());
    click(&mut runtime, "speech-languages-trigger");
    click(&mut runtime, "speech-sort");
    click(&mut runtime, "speech-sort:downloaded");
    assert_eq!(shown(&runtime), (true, false));
    // It can go with each order, so its list is still there. An order closes it.
    assert!(element(&runtime, "voice-pick").is_some());
    click(&mut runtime, "speech-sort:Smallest");
    assert!(element(&runtime, "voice-pick").is_none());
    let said = element(&runtime, "speech-sort").and_then(|one| one.label);
    let expected = "Sort and filter models: Smallest, downloaded only";
    assert_eq!(said.as_deref(), Some(expected));
}

#[test]
fn several_languages_are_picked_with_the_keys_and_what_is_typed_stays() {
    let (_home, mut runtime) = resting();
    let key = |runtime: &mut Runtime<App>, key: Key| {
        runtime.key(KeyEvent::from(key));
        settle(runtime);
    };
    let types = |runtime: &mut Runtime<App>, words: &str| {
        for letter in words.chars() {
            key(runtime, Key::Text(letter.to_string()));
        }
    };
    let said = |runtime: &Runtime<App>| {
        let button = element(runtime, "speech-languages-trigger").expect("the button");
        button.label.unwrap_or_default()
    };
    let row = |runtime: &Runtime<App>, id: &str| {
        element(runtime, &format!("speech-languages-option-{id}")).is_some()
    };
    runtime.update(|_, tx| {
        tx.scroll_into_view("speech-languages-trigger".to_owned());
        tx.focus("speech-languages-trigger", true);
    });
    settle(&mut runtime);
    assert_eq!(said(&runtime), "Filter by language: English");
    // The keyboard is in the field at once.
    key(&mut runtime, Key::Enter);
    types(&mut runtime, "germ");
    assert!(row(&runtime, "de") && !row(&runtime, "ru") && !row(&runtime, "all"));
    key(&mut runtime, Key::Enter);
    assert_eq!(said(&runtime), "Filter by language: English, German");
    assert!(row(&runtime, "de") && !row(&runtime, "ru"));
    for _ in 0..4 {
        key(&mut runtime, Key::Backspace);
    }
    assert!(row(&runtime, "all"));
    // By its code too.
    types(&mut runtime, "ru");
    key(&mut runtime, Key::Enter);
    assert_eq!(
        said(&runtime),
        "Filter by language: English, German, Russian"
    );
    key(&mut runtime, Key::Enter);
    assert_eq!(said(&runtime), "Filter by language: English, German");
    types(&mut runtime, "zz");
    assert!(!row(&runtime, "ru") && !row(&runtime, "all"));
    key(&mut runtime, Key::Enter);
    assert_eq!(said(&runtime), "Filter by language: English, German");
    key(&mut runtime, Key::Escape);
    assert!(element(&runtime, "speech-languages-content").is_none());
    let button = element(&runtime, "speech-languages-trigger").expect("the button");
    assert!(button.focused);
    assert_eq!(main_of(&runtime).settings_page(), Some(Page::Voice));
    // Nothing that was typed is left.
    key(&mut runtime, Key::Enter);
    assert!(row(&runtime, "all") && row(&runtime, "ru"));
}

#[test]
fn the_order_is_chosen_with_the_keys_and_the_keyboard_comes_back() {
    let (_home, mut runtime) = resting();
    runtime.update(|_, tx| tx.focus("speech-sort", true));
    settle(&mut runtime);
    for key in [Key::Enter, Key::Down, Key::Enter] {
        runtime.key(KeyEvent::from(key));
        settle(&mut runtime);
    }
    assert!(element(&runtime, "voice-pick").is_none());
    let button = element(&runtime, "speech-sort").expect("the button");
    assert!(button.focused);
    let said = button.label.as_deref();
    assert_eq!(said, Some("Sort and filter models: Smallest"));
}

#[test]
fn tab_in_the_lists_over_the_models_goes_on_from_their_button() {
    let (_home, mut runtime) = resting();
    tab_goes_on(&mut runtime, "speech-languages");
    tab_goes_on_from(&mut runtime, ("speech-sort", "voice-pick"), |runtime| {
        runtime.key(KeyEvent::from(Key::Enter));
        settle(runtime);
        let mut elements = runtime.elements().into_iter();
        let held = elements.find(|one| one.focused).and_then(|one| one.key);
        assert_eq!(held.as_deref(), Some("speech-sort:Recommended"));
    });
}

#[test]
fn a_model_that_is_being_tried_is_not_searched_away() {
    let (_home, mut runtime, mic) = trying();
    click(&mut runtime, "model-test");
    assert_eq!(mic.0.get(), 1);
    typed(&mut runtime, "speech-model-search", "zzz");
    assert!(runtime.find("model-test-stop").is_some());
}

/// Nothing can be chosen until the server has answered: the keyboard comes back with the button.
#[test]
fn the_hardware_is_chosen_with_the_keys_and_the_keyboard_comes_back() {
    let (_home, mut runtime) = resting();
    runtime.update(|_, tx| tx.focus("speech-hardware", true));
    settle(&mut runtime);
    for key in [Key::Down, Key::Down, Key::Enter] {
        runtime.key(KeyEvent::from(key));
        settle(&mut runtime);
    }
    assert!(element(&runtime, "voice-pick").is_none());
    assert!(disabled(&runtime, "speech-hardware"));
    answered(&mut runtime, Ok(()));
    let button = element(&runtime, "speech-hardware").expect("the select");
    assert!(button.focused);
}

#[test]
fn escape_gives_the_keyboard_back_to_the_select_and_leaves_the_settings_open() {
    let (_home, mut runtime) = resting();
    for select in ["speech-hardware", "speech-unload"] {
        click(&mut runtime, select);
        assert!(element(&runtime, "voice-pick").is_some(), "{select}");
        runtime.key(KeyEvent::from(Key::Down));
        settle(&mut runtime);
        let held = |runtime: &Runtime<App>| {
            let held = runtime.elements().into_iter().find(|one| one.focused);
            held.and_then(|one| one.key).unwrap_or_default()
        };
        let at = held(&runtime);
        assert!(at.starts_with("speech-choice:"), "{select}: {at}");
        runtime.key(KeyEvent::from(Key::Escape));
        settle(&mut runtime);
        assert!(element(&runtime, "voice-pick").is_none(), "{select}");
        assert_eq!(held(&runtime), select);
    }
}

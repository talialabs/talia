//! Videos and sounds in a conversation. What plays them is made up and stands where it is put.

use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering::SeqCst};

use rune::{Env, Key, KeyEvent, Runtime};
use serde_json::json;
use talia_native::app::App;
use talia_native::app::players::{Face, Lost};
use talia_native::app::right::Surface;
use talia_native::clips::{State, begin};
use talia_native::player_scenes::{
    HORN, HORN_ASIDE, Made, QUAY, RUN, put_up, set_up, set_up_aside,
};
use talia_native::viewer_scenes::serve;
use talia_native::{host_with, scenes};
use talia_native_client::browser_files::Job;
use talia_native_client::{Action, Event, Refusal, Store};

use crate::window::{actions, main_of, toast, toasted};
use crate::{FRAME, beside, rests, scene_folder, settle};

/// All players of the thread are to be seen in it.
const SIZE: (f32, f32) = (1100.0, 1300.0);

fn ready(clock: fn() -> i64) -> (Runtime<App>, Rc<Made>) {
    let host = host_with(Store::new(scene_folder()), clock);
    let mut runtime = host.headless_runtime(SIZE, Env::new(false, 1.0));
    let made = set_up(&mut runtime.state, false);
    settle(&mut runtime);
    (runtime, made)
}

/// As after what wakes the app: a time that came, or a word from the player.
fn woken(runtime: &mut Runtime<App>) {
    runtime.update(|app, tx| {
        talia_native::app::poll(app, 0.0, tx);
    });
    settle(runtime);
}

fn face(runtime: &Runtime<App>, key: &str) -> Face {
    let shown = main_of(runtime).seen().player(key);
    shown.expect("a player").face
}

/// Presses `key` of the player that stands `at` this place in the answer.
fn press(runtime: &mut Runtime<App>, at: usize, key: &str) {
    let [x, y, w, h] = rect(runtime, at, key);
    runtime.pointer_move(x + w / 2.0, y + h / 2.0);
    settle(runtime);
    runtime.pointer_down(x + w / 2.0, y + h / 2.0);
    runtime.pointer_up(x + w / 2.0, y + h / 2.0);
    settle(runtime);
    woken(runtime);
}

fn rect(runtime: &Runtime<App>, at: usize, key: &str) -> [f32; 4] {
    let place = format!("media-{at}");
    let elements = runtime.elements();
    let found = { elements.iter() }
        .find(|one| one.key.as_deref() == Some(key) && one.path.contains(&place));
    found.unwrap_or_else(|| panic!("no {key} in {place}")).rect
}

fn says(runtime: &Runtime<App>, words: &str) -> bool {
    let elements = runtime.elements();
    elements
        .iter()
        .any(|one| one.text.as_deref() == Some(words))
}

fn key(runtime: &mut Runtime<App>, key: Key) {
    runtime.key(KeyEvent::from(key));
    woken(runtime);
}

#[test]
fn none_starts_by_itself_and_only_one_is_heard() {
    let (mut runtime, made) = ready(|| scenes::NOW);
    assert_eq!(made.times.get(), 4, "each is opened once");
    for one in ["horn.mp3", "run.mp4", "quay.mp4", "output.png"] {
        assert_eq!(made.clip(one).state.get(), State::Ready, "{one}");
    }
    assert!(!runtime.frame(1.0 / 60.0), "it rests");
    press(&mut runtime, 0, "play");
    assert_eq!(made.clip("horn.mp3").state.get(), State::Playing);
    press(&mut runtime, 1, "start");
    assert_eq!(made.clip("run.mp4").state.get(), State::Playing);
    assert_eq!(made.clip("horn.mp3").state.get(), State::Ready, "silenced");
    assert!(!face(&runtime, HORN).playing);
    // As a voice message or an answer that is read would.
    begin();
    woken(&mut runtime);
    assert_eq!(made.clip("run.mp4").state.get(), State::Ready);
}

#[test]
fn one_video_in_sight_gets_ready_once_nothing_has_moved_for_a_second() {
    static NOW: AtomicI64 = AtomicI64::new(scenes::NOW);
    let host = host_with(Store::new(scene_folder()), || NOW.load(SeqCst));
    // Not all of it is on the screen, so it can be scrolled.
    let mut runtime = host.headless_runtime((1100.0, 600.0), Env::new(false, 1.0));
    let made = set_up(&mut runtime.state, false);
    settle(&mut runtime);
    let (run, quay) = (made.clip("run.mp4"), made.clip("quay.mp4"));
    let count = || [&run, &quay].iter().filter(|one| one.neared.get()).count();
    let later = |runtime: &mut Runtime<App>, by: i64| {
        NOW.fetch_add(by, SeqCst);
        woken(runtime);
    };
    woken(&mut runtime);
    later(&mut runtime, 900);
    assert_eq!(count(), 0, "it was opened just now");
    // The conversation is scrolled a little: the second begins anew.
    runtime.wheel(700.0, 300.0, 40.0);
    settle(&mut runtime);
    woken(&mut runtime);
    later(&mut runtime, 900);
    assert_eq!(count(), 0, "it was scrolled just now");
    later(&mut runtime, 200);
    assert_eq!(count(), 1);
    later(&mut runtime, 60_000);
    assert_eq!(count(), 1, "one at a time");
    assert_eq!(run.state.get(), State::Ready, "nothing plays");
    assert_eq!(quay.state.get(), State::Ready);
    assert!(!face(&runtime, RUN).controls && !face(&runtime, QUAY).controls);
}

#[test]
fn no_video_gets_ready_under_a_page_or_while_something_plays() {
    static NOW: AtomicI64 = AtomicI64::new(scenes::NOW);
    let (mut runtime, made) = ready(|| NOW.load(SeqCst));
    let (run, quay) = (made.clip("run.mp4"), made.clip("quay.mp4"));
    let waits = |runtime: &mut Runtime<App>| {
        for _ in 0..3 {
            NOW.fetch_add(2_000, SeqCst);
            woken(runtime);
        }
        assert!(!run.neared.get() && !quay.neared.get());
    };
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_settings(talia_native::app::settings::Page::General);
    waits(&mut runtime);
    let main = runtime.state.main_mut().expect("the main screen");
    main.close_settings();
    settle(&mut runtime);
    press(&mut runtime, 0, "play");
    assert_eq!(made.clip("horn.mp3").state.get(), State::Playing);
    waits(&mut runtime);
}

#[test]
fn the_keyboard_plays_moves_mutes_and_fills_the_window() {
    let (mut runtime, made) = ready(|| scenes::NOW);
    let run = made.clip("run.mp4");
    assert!(!face(&runtime, RUN).controls, "one nobody touched has none");
    assert!(!run.neared.get());
    let [x, y, w, h] = rect(&runtime, 1, "position");
    runtime.pointer_move(x + w / 2.0, y + h / 2.0);
    settle(&mut runtime);
    assert!(face(&runtime, RUN).controls, "they come with the pointer");
    assert!(run.neared.get(), "and it gets ready");
    assert!(!made.clip("quay.mp4").neared.get(), "the other does not");
    // The slider comes to the keyboard when it is pressed, at the place that was pressed.
    press(&mut runtime, 1, "position");
    assert!((run.time.get() - 21.0).abs() < 0.5, "{}", run.time.get());
    assert!(!run.roughly.get(), "exact once let go");
    key(&mut runtime, Key::Right);
    assert!((run.time.get() - 26.0).abs() < 0.5, "{}", run.time.get());
    key(&mut runtime, Key::Home);
    assert!(run.time.get().abs() < f64::EPSILON);
    key(&mut runtime, Key::Text(" ".into()));
    assert_eq!(run.state.get(), State::Playing);
    key(&mut runtime, Key::Text("k".into()));
    assert_eq!(run.state.get(), State::Ready);
    key(&mut runtime, Key::Text("m".into()));
    assert!(run.muted.get());
    key(&mut runtime, Key::Text("f".into()));
    assert!(runtime.find("full-player").is_some());
    assert!(says(&runtime, "Playing in the full window"));
    key(&mut runtime, Key::Escape);
    assert!(runtime.find("full-player").is_none());
    assert_eq!(made.times.get(), 4, "the same player all along");
}

#[test]
fn a_sound_has_its_waveform_and_its_speed() {
    let (mut runtime, made) = ready(|| scenes::NOW);
    let shown = main_of(&runtime).seen().player(HORN).expect("a player");
    assert!(!shown.bars.is_empty());
    assert!(says(&runtime, "1:48"));
    press(&mut runtime, 0, "speed");
    assert!((made.clip("horn.mp3").rate.get() - 1.25).abs() < f32::EPSILON);
    assert!(says(&runtime, "1.25×"));
}

#[test]
fn the_controls_of_a_video_go_while_it_plays_and_nothing_is_drawn_then() {
    static CLOCK: AtomicI64 = AtomicI64::new(scenes::NOW);
    let (mut runtime, made) = ready(|| CLOCK.load(SeqCst));
    press(&mut runtime, 1, "start");
    assert!(face(&runtime, RUN).controls, "the pointer is over it");
    CLOCK.fetch_add(3_000, SeqCst);
    woken(&mut runtime);
    assert!(!face(&runtime, RUN).controls);
    let version = main_of(&runtime).seen().player(RUN).expect("one").face;
    made.clip("run.mp4").time.set(9.0);
    CLOCK.fetch_add(3_000, SeqCst);
    woken(&mut runtime);
    assert_eq!(face(&runtime, RUN), version, "its rows are left alone");
    let [x, y, ..] = rect(&runtime, 1, "controls");
    runtime.pointer_move(x + 30.0, y + 5.0);
    settle(&mut runtime);
    assert!(face(&runtime, RUN).controls);
    assert!(says(&runtime, "0:09 / 0:42"));
}

#[test]
fn what_the_system_cannot_play_is_read_here_or_says_so() {
    let (mut runtime, made) = ready(|| scenes::NOW);
    for name in ["horn.mp3", "run.mp4"] {
        made.clip(name).state.set(State::Failed);
    }
    woken(&mut runtime);
    serve(runtime.state.main_mut().expect("the main screen"));
    woken(&mut runtime);
    // The sound is small: it was fetched and read by the app.
    assert_eq!(face(&runtime, HORN).lost, None);
    press(&mut runtime, 0, "play");
    assert_eq!(made.clip("read").state.get(), State::Playing);
    // The video has a card, with a way to open it and to try again.
    assert_eq!(face(&runtime, RUN).lost, Some(Lost::Unplayable));
    assert!(says(&runtime, "Can’t be played here"));
    press(&mut runtime, 1, "open");
    let asked = format!("{:?}", actions(&runtime).last());
    assert!(asked.contains("Reach"), "{asked}");
    assert_eq!(toasted(&runtime), None);
    press(&mut runtime, 1, "again");
    serve(runtime.state.main_mut().expect("the main screen"));
    settle(&mut runtime);
    assert_eq!(face(&runtime, RUN).lost, None);
}

#[test]
fn a_lost_sound_in_a_message_has_room_for_its_words() {
    let host = host_with(Store::new(scene_folder()), || scenes::NOW);
    let mut runtime = host.headless_runtime(SIZE, Env::new(false, 1.0));
    let (_, fill) = { scenes::ALL.iter() }
        .find(|(scene, _)| *scene == "players-lost")
        .expect("a scene");
    fill(&mut runtime.state);
    settle(&mut runtime);
    let elements = runtime.elements();
    let found = |words: &str| -> Vec<[f32; 4]> {
        { elements.iter() }
            .filter(|one| one.text.as_deref() == Some(words))
            .map(|one| one.rect)
            .collect()
    };
    // The video has room enough: in the message the same words are as wide, so none is cut off.
    let why = found("Can’t be played here");
    let [sound, video] = why[..] else {
        panic!("{why:?}");
    };
    assert!((sound[2] - video[2]).abs() < 0.5, "{why:?}");
    let name = found("Lamp hum.m4a")[0];
    let again = { elements.iter() }
        .find(|one| one.accessible_name.as_deref() == Some("Retry audio Lamp hum.m4a"));
    let again = again.expect("its button").rect;
    assert!(again[1] >= sound[1] + sound[3], "{again:?} under {sound:?}");
    assert!((again[0] - name[0]).abs() < 0.5, "{again:?} at {name:?}");
}

/// How often the address of the last file asked for was asked for, and its number.
fn asked(runtime: &Runtime<App>) -> (usize, u64) {
    let all = actions(runtime);
    let numbers = all.iter().filter_map(|action| match action {
        Action::Call { number, call } if call.method == "assets.createUrl" => Some(*number),
        _ => None,
    });
    let numbers: Vec<u64> = numbers.collect();
    (numbers.len(), *numbers.last().expect("one"))
}

#[test]
fn a_file_that_is_gone_says_so_and_is_asked_for_again_only_by_its_button() {
    let (mut runtime, _made) = ready(|| scenes::NOW);
    let refuse = |runtime: &mut Runtime<App>, key: &str| {
        let main = runtime.state.main_mut().expect("the main screen");
        main.reopen_player(key);
        let (_, number) = asked(runtime);
        let main = runtime.state.main_mut().expect("the main screen");
        let refusal = Refusal {
            tag: "AssetWorkspaceContextNotFoundError".to_owned(),
            text: "No such file.".to_owned(),
        };
        main.heard(Event::Answered {
            number,
            answer: Err(refusal),
        });
        settle(runtime);
    };
    refuse(&mut runtime, HORN);
    refuse(&mut runtime, RUN);
    let (times, _) = asked(&runtime);
    woken(&mut runtime);
    woken(&mut runtime);
    assert_eq!(asked(&runtime).0, times, "not over and over");
    assert_eq!(face(&runtime, RUN).lost, Some(Lost::Gone));
    for words in [
        "Audio unavailable",
        "The horn",
        "Video unavailable",
        "The run",
    ] {
        assert!(says(&runtime, words), "{words}");
    }
    let elements = runtime.elements();
    assert!(
        !elements
            .iter()
            .any(|one| one.key.as_deref() == Some("open"))
    );
    press(&mut runtime, 1, "again");
    assert_eq!(asked(&runtime).0, times + 1);
    serve(runtime.state.main_mut().expect("the main screen"));
    settle(&mut runtime);
    assert_eq!(face(&runtime, RUN).lost, None);
}

#[test]
fn an_address_that_has_run_out_is_asked_for_again_and_it_goes_on_where_it_was() {
    static CLOCK: AtomicI64 = AtomicI64::new(scenes::NOW);
    let (mut runtime, made) = ready(|| CLOCK.load(SeqCst));
    press(&mut runtime, 1, "start");
    made.clip("run.mp4").time.set(20.0);
    CLOCK.fetch_add(3_700_000, SeqCst);
    woken(&mut runtime);
    made.clip("run.mp4").state.set(State::Failed);
    made.clip("run.mp4").time.set(0.0);
    woken(&mut runtime);
    serve(runtime.state.main_mut().expect("the main screen"));
    settle(&mut runtime);
    let run = made.clip("run.mp4");
    assert_eq!(made.times.get(), 5);
    assert_eq!(run.state.get(), State::Playing);
    assert!((run.time.get() - 20.0).abs() < 0.1, "{}", run.time.get());
}

#[test]
fn a_video_that_has_something_new_to_draw_is_drawn_once() {
    let (mut runtime, made) = ready(|| scenes::NOW);
    let formulas = rune_kit::math::Client::default();
    formulas.changed();
    woken(&mut runtime);
    // One's player steps in for its picture: nothing that is told of it is another.
    let draws = |runtime: &mut Runtime<App>| {
        let mut news = false;
        runtime.update(|app, tx| news = talia_native::app::poll(app, 0.0, tx));
        news
    };
    assert!(rests(&mut runtime, &formulas), "it rests");
    made.clip("run.mp4").brings.set(true);
    formulas.changed();
    assert!(draws(&mut runtime));
    assert!(rests(&mut runtime, &formulas), "it rests again");
}

#[test]
fn a_video_whose_file_was_written_anew_begins_with_the_new_one() {
    let (mut runtime, made) = ready(|| scenes::NOW);
    press(&mut runtime, 1, "start");
    let old = made.clip("run.mp4");
    assert_eq!(old.shows.get(), (480.0, false));
    old.time.set(3.0);
    woken(&mut runtime);
    let before = asked(&runtime).0;
    let again = |runtime: &mut Runtime<App>| {
        made.clip("run.mp4").changed.set(true);
        woken(runtime);
        assert!(face(runtime, RUN).playing, "the person still wants it");
        runtime.update(|app, _| serve(app.main_mut().expect("an app")));
        woken(runtime);
    };
    again(&mut runtime);
    assert!(asked(&runtime).0 > before, "its server is asked anew");
    let new = made.clip("run.mp4");
    assert!(!Rc::ptr_eq(&old, &new));
    assert_eq!(new.state.get(), State::Playing);
    assert!(new.time.get() < 0.1, "from its beginning");
    assert!(!new.shows.get().1);
    // Somebody is writing it: the player takes what is there.
    again(&mut runtime);
    let plain = made.clip("run.mp4");
    assert!(plain.shows.get().1);
    assert_eq!(plain.state.get(), State::Playing);
    assert_eq!(face(&runtime, RUN).lost, None);
}

#[test]
fn the_settings_pause_it_and_another_thread_ends_it() {
    let (mut runtime, made) = ready(|| scenes::NOW);
    press(&mut runtime, 0, "play");
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_settings(talia_native::app::settings::Page::General);
    settle(&mut runtime);
    assert_eq!(made.clip("horn.mp3").state.get(), State::Ready);
    let quay = made.clip("quay.mp4");
    assert_eq!(Rc::strong_count(&quay), 3, "the player holds it");
    let main = runtime.state.main_mut().expect("the main screen");
    let mut view = main.view.clone();
    let mut other = (**view.thread.as_ref().expect("a thread")).clone();
    main.close_settings();
    main.press_player(HORN);
    main.open_thread("another");
    settle(&mut runtime);
    assert_eq!(made.clip("horn.mp3").state.get(), State::Ready);
    other.id = "another".into();
    other.items = Vec::new().into();
    view.thread = Some(Arc::new(other));
    let main = runtime.state.main_mut().expect("the main screen");
    main.show_at_once(view);
    settle(&mut runtime);
    assert!(main_of(&runtime).seen().player(QUAY).is_none());
    assert_eq!(Rc::strong_count(&quay), 2, "it is gone with its thread");
}

#[test]
fn one_that_is_moved_back_from_its_end_stands_still() {
    let (mut runtime, made) = ready(|| scenes::NOW);
    press(&mut runtime, 0, "play");
    let horn = made.clip("horn.mp3");
    horn.state.set(State::Ended);
    woken(&mut runtime);
    press(&mut runtime, 0, "position");
    assert!(!face(&runtime, HORN).playing);
    press(&mut runtime, 0, "play");
    assert_eq!(horn.state.get(), State::Playing, "with one press");
}

#[test]
fn none_plays_on_where_the_changes_took_its_place() {
    let (mut runtime, made) = ready(|| scenes::NOW);
    press(&mut runtime, 0, "play");
    assert_eq!(made.clip("horn.mp3").state.get(), State::Playing);
    beside::new_tab(&mut runtime);
    let main = runtime.state.main_mut().expect("the main screen");
    main.from_launcher(|main| main.open_surface(Surface::Diff));
    woken(&mut runtime);
    assert_eq!(main_of(&runtime).surface(), Some(&Surface::Diff));
    assert_eq!(made.clip("horn.mp3").state.get(), State::Ready);
}

#[test]
fn a_side_chat_has_players_that_play_until_something_takes_its_place() {
    let host = host_with(Store::new(scene_folder()), || scenes::NOW);
    let mut runtime = host.headless_runtime(SIZE, Env::new(false, 1.0));
    let made = set_up_aside(&mut runtime.state, false);
    settle(&mut runtime);
    let side = Surface::Side("aside".to_owned());
    assert_eq!(main_of(&runtime).surface(), Some(&side));
    let main = runtime.state.main_mut().expect("the main screen");
    main.press_player(HORN_ASIDE);
    woken(&mut runtime);
    woken(&mut runtime);
    assert_eq!(made.clip("horn.mp3").state.get(), State::Playing);
    beside::new_tab_in_panel(&mut runtime);
    let main = runtime.state.main_mut().expect("the main screen");
    main.from_launcher(|main| main.open_surface(Surface::Diff));
    woken(&mut runtime);
    assert_eq!(made.clip("horn.mp3").state.get(), State::Ready);
}

#[test]
fn an_answer_that_comes_while_another_thread_is_on_its_way_is_kept() {
    let (mut runtime, _made) = ready(|| scenes::NOW);
    let main = runtime.state.main_mut().expect("the main screen");
    let open = main.thread_id().expect("a thread").to_owned();
    main.reopen_player(RUN);
    main.open_thread("another");
    serve(main);
    main.open_thread(&open);
    settle(&mut runtime);
    woken(&mut runtime);
    let face = face(&runtime, RUN);
    assert!(face.lost.is_none() && face.length.is_some(), "{face:?}");
    press(&mut runtime, 1, "start");
    assert!(self::face(&runtime, RUN).playing);
}

#[test]
fn a_late_answer_is_not_for_the_thread_that_is_open_now() {
    let (mut runtime, _made) = ready(|| scenes::NOW);
    let main = runtime.state.main_mut().expect("the main screen");
    main.reopen_player(RUN);
    let (_, number) = asked(&runtime);
    let main = runtime.state.main_mut().expect("the main screen");
    let mut view = main.view.clone();
    let mut other = (**view.thread.as_ref().expect("a thread")).clone();
    other.id = "another".into();
    other.items = Vec::new().into();
    main.open_thread("another");
    view.thread = Some(Arc::new(other));
    main.show_at_once(view);
    let refusal = Refusal {
        tag: "AssetWorkspaceContextNotFoundError".to_owned(),
        text: "No such file.".to_owned(),
    };
    main.heard(Event::Answered {
        number,
        answer: Err(refusal),
    });
    settle(&mut runtime);
    assert!(main_of(&runtime).seen().player(RUN).is_none());
}

/// What the client was last told to save: the server's path or the web's address, and the name.
fn saves(runtime: &mut Runtime<App>) -> (u64, String, String) {
    let main = runtime.state.main_mut().expect("the main screen");
    serve(main);
    settle(runtime);
    let job = actions(runtime)
        .iter()
        .rev()
        .find_map(|action| match action {
            Action::BrowserFile { number, job } => Some((*number, job.clone())),
            _ => None,
        });
    match job.expect("a download") {
        (number, Job::Served { path, folder, name }) => {
            assert_eq!(folder, Path::new(DOWNLOADS));
            (number, path, name)
        }
        (number, Job::Web { address, name, .. }) => (number, address, name),
        (_, job) => panic!("{job:?}"),
    }
}

const DOWNLOADS: &str = "/home/keeper/Downloads";

#[test]
fn every_video_and_sound_has_a_button_that_saves_its_file() {
    let (mut runtime, _made) = ready(|| scenes::NOW);
    runtime.state.downloads = Some(DOWNLOADS.into());
    // One that was sent with a message is asked for by its number. It comes first: it stands
    // at the top, where the notices of the others would lie over it.
    runtime.click_by_role("button", "Download Lamp hum.m4a");
    settle(&mut runtime);
    let asked = format!("{:?}", actions(&runtime).last());
    assert!(asked.contains("hum"), "{asked}");
    assert_eq!(toasted(&runtime), toast("Downloading Lamp hum.m4a…", ""));
    let (number, _, name) = saves(&mut runtime);
    assert_eq!(name, "Lamp hum.m4a");
    // Its notice says where it is.
    let main = runtime.state.main_mut().expect("the main screen");
    let path = "/home/keeper/Downloads/Lamp hum (1).m4a";
    main.heard(Event::Answered {
        number,
        answer: Ok(json!({ "path": path })),
    });
    settle(&mut runtime);
    assert_eq!(toasted(&runtime), toast("File downloaded", path));
    for (at, name) in [(0, "horn.mp3"), (1, "run.mp4"), (2, "quay.mp4")] {
        let label = format!("Download {name}");
        let elements = runtime.elements();
        let button = { elements.iter() }.find(|one| one.label.as_deref() == Some(&label));
        assert!(button.is_some_and(|one| one.focusable), "{name}");
        press(&mut runtime, at, "download");
        let (_, path, saved) = saves(&mut runtime);
        assert_eq!(
            (path, saved.as_str()),
            (format!("/api/assets/t/{name}"), name)
        );
    }
}

#[test]
fn the_keyboard_comes_to_the_controls_of_a_video_nobody_touched() {
    let (mut runtime, made) = ready(|| scenes::NOW);
    runtime.state.downloads = Some(DOWNLOADS.into());
    assert!(!face(&runtime, RUN).controls);
    let mut ways: Vec<String> = Vec::new();
    while !{ ways.last() }.is_some_and(|way| way.contains("media-1") && way.ends_with("download")) {
        assert!(ways.len() < 200, "Tab never comes to it: {ways:?}");
        key(&mut runtime, Key::Tab);
        runtime.update(|_, tx| ways.push(tx.focused_path().unwrap_or_default().to_owned()));
    }
    settle(&mut runtime);
    assert!(face(&runtime, RUN).controls, "they are seen then");
    assert!(made.clip("run.mp4").neared.get(), "and it gets ready");
    key(&mut runtime, Key::Enter);
    let (_, _, name) = saves(&mut runtime);
    assert_eq!(name, "run.mp4");
}

#[test]
fn a_press_where_the_controls_are_not_seen_is_one_on_the_video() {
    static CLOCK: AtomicI64 = AtomicI64::new(scenes::NOW);
    let (mut runtime, made) = ready(|| CLOCK.load(SeqCst));
    press(&mut runtime, 1, "start");
    let [x, y, w, h] = rect(&runtime, 1, "download");
    runtime.pointer_move(x + w / 2.0, y + h / 2.0);
    settle(&mut runtime);
    CLOCK.fetch_add(3_000, SeqCst);
    woken(&mut runtime);
    assert!(!face(&runtime, RUN).controls);
    // The pointer rested there: nothing told it that there is a button.
    runtime.pointer_down(x + w / 2.0, y + h / 2.0);
    runtime.pointer_up(x + w / 2.0, y + h / 2.0);
    settle(&mut runtime);
    assert_eq!(made.clip("run.mp4").state.get(), State::Ready, "it stops");
    assert_eq!(toasted(&runtime), None);
}

#[test]
fn a_download_that_fails_says_why() {
    let (mut runtime, _made) = ready(|| scenes::NOW);
    press(&mut runtime, 0, "download");
    let nowhere = "There is no folder for downloads.";
    assert_eq!(
        toasted(&runtime),
        toast("Could not download horn.mp3", nowhere)
    );
    runtime.state.downloads = Some(DOWNLOADS.into());
    let refused = |text: &str| {
        Err(Refusal {
            tag: String::new(),
            text: text.to_owned(),
        })
    };
    // The server gives no path for it, and the file does not come.
    press(&mut runtime, 1, "download");
    let (_, number) = asked(&runtime);
    let main = runtime.state.main_mut().expect("the main screen");
    main.heard(Event::Answered {
        number,
        answer: refused("No such file."),
    });
    assert_eq!(
        toasted(&runtime),
        toast("Could not download run.mp4", "No such file.")
    );
    press(&mut runtime, 1, "download");
    let (number, ..) = saves(&mut runtime);
    let main = runtime.state.main_mut().expect("the main screen");
    main.heard(Event::Answered {
        number,
        answer: refused("The download broke off."),
    });
    let broke = toast("Could not download run.mp4", "The download broke off.");
    assert_eq!(toasted(&runtime), broke);
}

#[test]
fn one_that_fills_the_window_or_cannot_be_played_is_saved_too() {
    let (mut runtime, made) = ready(|| scenes::NOW);
    runtime.state.downloads = Some(DOWNLOADS.into());
    let main = runtime.state.main_mut().expect("the main screen");
    main.fill_with_player(RUN, "run.mp4");
    settle(&mut runtime);
    runtime.click_by_role("button", "Download run.mp4");
    settle(&mut runtime);
    assert_eq!(saves(&mut runtime).1, "/api/assets/t/run.mp4");
    key(&mut runtime, Key::Escape);

    made.clip("quay.mp4").state.set(State::Failed);
    woken(&mut runtime);
    assert_eq!(face(&runtime, QUAY).lost, Some(Lost::Unplayable));
    press(&mut runtime, 2, "download");
    assert_eq!(saves(&mut runtime).1, "/api/assets/t/quay.mp4");
    // Of a file that is gone there is nothing to save.
    press(&mut runtime, 2, "again");
    let (_, number) = asked(&runtime);
    let main = runtime.state.main_mut().expect("the main screen");
    main.heard(Event::Answered {
        number,
        answer: Err(Refusal {
            tag: String::new(),
            text: "No such file.".to_owned(),
        }),
    });
    settle(&mut runtime);
    assert_eq!(face(&runtime, QUAY).lost, Some(Lost::Gone));
    let elements = runtime.elements();
    let label = Some("Download quay.mp4");
    assert!(!elements.iter().any(|one| one.label.as_deref() == label));
}

#[test]
fn one_of_the_web_or_of_a_side_chat_is_got_from_where_it_is() {
    let host = host_with(Store::new(scene_folder()), || scenes::NOW);
    let mut runtime = host.headless_runtime(SIZE, Env::new(false, 1.0));
    let _made = set_up_aside(&mut runtime.state, false);
    settle(&mut runtime);
    let main = runtime.state.main_mut().expect("the main screen");
    main.download_played(DOWNLOADS.into(), HORN_ASIDE, "horn.mp3");
    let asked = format!("{:?}", actions(&runtime).last());
    assert!(
        asked.contains("aside") && asked.contains("media/horn.mp3"),
        "{asked}"
    );
    assert_eq!(saves(&mut runtime).2, "horn.mp3");
    let main = runtime.state.main_mut().expect("the main screen");
    let address = "https://films.invalid/quay.mp4?of=today";
    main.download_played(DOWNLOADS.into(), address, "quay.mp4");
    let (_, from, name) = saves(&mut runtime);
    assert_eq!((from.as_str(), name.as_str()), (address, "quay.mp4"));
}

/// Where the words around the players are, from the top of the window.
fn words_stand(runtime: &Runtime<App>) -> Vec<f32> {
    let elements = runtime.elements();
    let top = |words: &str| {
        let is_it = |text: &str| text.contains(words);
        let found = { elements.iter() }.find(|one| one.text.as_deref().is_some_and(is_it));
        found.unwrap_or_else(|| panic!("no {words}")).rect[1]
    };
    [
        "The horn, as",
        "Then the run",
        "And from the quay",
        "Both start sooner",
    ]
    .map(top)
    .to_vec()
}

/// How high the player is that stands `at` this place in the answer.
fn height(runtime: &Runtime<App>, at: usize) -> f32 {
    let key = format!("media-{at}");
    let elements = runtime.elements();
    let found = (elements.iter()).find(|one| one.key.as_deref() == Some(&*key));
    found.unwrap_or_else(|| panic!("no {key}")).rect[3]
}

/// The server answers, then the videos are known: they stand upright.
fn load(runtime: &mut Runtime<App>, made: &Made, mut looks: impl FnMut(&Runtime<App>, &str)) {
    serve(runtime.state.main_mut().expect("the main screen"));
    woken(runtime);
    looks(runtime, "opened");
    for (name, size) in [
        ("horn.mp3", None),
        ("run.mp4", Some((720, 1280))),
        ("quay.mp4", Some((720, 1280))),
    ] {
        let clip = made.clip(name);
        clip.size.set(size);
        clip.length.set(Some(42.0));
        clip.state.set(State::Ready);
        woken(runtime);
        looks(runtime, name);
    }
}

fn slow(size: (f32, f32)) -> (Runtime<App>, Rc<Made>) {
    let host = host_with(Store::new(scene_folder()), || scenes::NOW);
    let mut runtime = host.headless_runtime(size, Env::new(false, 1.0));
    let made = put_up(&mut runtime.state, false);
    made.slow.set(true);
    runtime.update(|_, _| ());
    runtime.frame(FRAME);
    (runtime, made)
}

#[test]
fn nothing_moves_while_players_load_play_or_are_lost() {
    // All of it in sight; the end of it, with the first ones above the window; and the middle.
    for (size, up) in [
        (SIZE, 0.0),
        ((1100.0, 700.0), 0.0),
        ((1100.0, 700.0), 160.0),
    ] {
        let (mut runtime, made) = slow(size);
        assert!((height(&runtime, 1) - 270.0).abs() < 1.0, "from the start");
        settle(&mut runtime);
        runtime.wheel(500.0, 300.0, up);
        for _ in 0..120 {
            runtime.frame(FRAME);
        }
        settle(&mut runtime);
        let before = words_stand(&runtime);
        let same = |runtime: &Runtime<App>, when: &str| {
            let now = words_stand(runtime);
            let near = before.iter().zip(&now).all(|(a, b)| (a - b).abs() < 1.0);
            assert!(near, "{size:?}, {up}, {when}: {before:?} became {now:?}");
        };
        load(&mut runtime, &made, same);
        let main = runtime.state.main_mut().expect("the main screen");
        main.press_player(RUN);
        woken(&mut runtime);
        same(&runtime, "plays");
        for name in ["horn.mp3", "run.mp4", "quay.mp4"] {
            made.reads.set(false);
            made.clip(name).state.set(State::Failed);
            woken(&mut runtime);
            serve(runtime.state.main_mut().expect("the main screen"));
            woken(&mut runtime);
            same(&runtime, "lost");
        }
        assert_eq!(face(&runtime, HORN).lost, Some(Lost::Unplayable));
        assert_eq!(face(&runtime, RUN).lost, Some(Lost::Unplayable));
    }
}

#[test]
fn a_video_that_was_shown_has_its_own_room_when_its_thread_is_opened_again() {
    let (mut runtime, made) = slow(SIZE);
    settle(&mut runtime);
    load(&mut runtime, &made, |runtime, when| {
        assert!((height(runtime, 1) - 270.0).abs() < 1.0, "{when}");
    });
    let main = runtime.state.main_mut().expect("the main screen");
    let there = main.view.clone();
    let mut view = there.clone();
    let mut other = (**view.thread.as_ref().expect("a thread")).clone();
    let home = other.id.clone();
    other.id = "another".into();
    other.items = Vec::new().into();
    view.thread = Some(Arc::new(other));
    main.open_thread("another");
    main.show_at_once(view);
    settle(&mut runtime);
    let main = runtime.state.main_mut().expect("the main screen");
    assert!(main.seen().player(RUN).is_none());
    main.open_thread(&home);
    main.show_at_once(there);
    runtime.update(|_, _| ());
    runtime.frame(FRAME);
    assert!((height(&runtime, 1) - 360.0).abs() < 1.0, "from the start");
    settle(&mut runtime);
    let before = words_stand(&runtime);
    load(&mut runtime, &made, |runtime, when| {
        assert_eq!(words_stand(runtime), before, "{when}");
    });
}

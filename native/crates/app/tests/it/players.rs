//! Videos and sounds in a conversation. What plays them is made up and stands where it is put.

use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering::SeqCst};

use rune::{Env, Key, KeyEvent, Runtime};
use talia_native::app::App;
use talia_native::app::players::{Face, Lost};
use talia_native::app::right::Surface;
use talia_native::clips::{State, begin};
use talia_native::player_scenes::{
    HORN, HORN_ASIDE, Made, QUAY, RUN, put_up, set_up, set_up_aside,
};
use talia_native::viewer_scenes::serve;
use talia_native::{host_with, scenes};
use talia_native_client::{Action, Event, Refusal, Store};

use crate::window::{actions, main_of, toasted};
use crate::{FRAME, beside, scene_folder, settle};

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
fn the_keyboard_plays_moves_mutes_and_fills_the_window() {
    let (mut runtime, made) = ready(|| scenes::NOW);
    let run = made.clip("run.mp4");
    assert!(!face(&runtime, RUN).controls, "one nobody touched has none");
    let [x, y, w, h] = rect(&runtime, 1, "position");
    runtime.pointer_move(x + w / 2.0, y + h / 2.0);
    settle(&mut runtime);
    assert!(face(&runtime, RUN).controls, "they come with the pointer");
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

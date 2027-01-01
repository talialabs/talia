//! The tab of a video or a sound, and of a file that has no preview. What plays them is made up.

use std::path::Path;
use std::rc::Rc;

use rune::{Env, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::app::right::Surface;
use talia_native::clips::State;
use talia_native::player_scenes::{BELL, CLIP, Made, set_up_tab};
use talia_native::viewer_scenes::{serve, serve_at};
use talia_native::{SIZE, host_with, scenes};
use talia_native_client::attached::Source;
use talia_native_client::browser_files::Job;
use talia_native_client::{Action, Event, Refusal, Store};

use crate::browse::{narrow_by, narrow_to_one};
use crate::window::{actions, main_of};
use crate::{scene, scene_folder, settle};

const DOWNLOADS: &str = "/home/keeper/Downloads";

fn ready(path: &str) -> (Runtime<App>, Rc<Made>) {
    let host = host_with(Store::new(scene_folder()), || scenes::NOW);
    let mut runtime = host.headless_runtime(SIZE, Env::new(false, 1.0));
    let made = set_up_tab(&mut runtime.state, false, path);
    runtime.state.downloads = Some(DOWNLOADS.into());
    settle(&mut runtime);
    (runtime, made)
}

/// As after a word from the player.
fn woken(runtime: &mut Runtime<App>) {
    runtime.update(|app, tx| {
        talia_native::app::poll(app, 0.0, tx);
    });
    settle(runtime);
}

fn rect(runtime: &Runtime<App>, key: &str) -> [f32; 4] {
    let elements = runtime.elements();
    let found = elements.iter().find(|one| one.key.as_deref() == Some(key));
    found.unwrap_or_else(|| panic!("no {key}")).rect
}

fn press(runtime: &mut Runtime<App>, key: &str) {
    let [x, y, w, h] = rect(runtime, key);
    runtime.pointer_move(x + w / 2.0, y + h / 2.0);
    settle(runtime);
    runtime.pointer_down(x + w / 2.0, y + h / 2.0);
    runtime.pointer_up(x + w / 2.0, y + h / 2.0);
    settle(runtime);
    woken(runtime);
}

fn says(runtime: &Runtime<App>, words: &str) -> bool {
    let elements = runtime.elements();
    elements
        .iter()
        .any(|one| one.text.as_deref() == Some(words))
}

/// What the server was asked for an address of, one after the other.
fn asked(runtime: &Runtime<App>) -> Vec<Value> {
    let all = actions(runtime);
    all.iter()
        .filter_map(|action| match action {
            Action::Call { call, .. } if call.method == "assets.createUrl" => {
                Some(call.payload["resource"].clone())
            }
            _ => None,
        })
        .collect()
}

fn open(runtime: &mut Runtime<App>, surface: Surface) {
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_surface(surface);
    settle(runtime);
    woken(runtime);
}

/// What the client was last told to save.
fn saved(runtime: &mut Runtime<App>) -> (String, String) {
    serve(runtime.state.main_mut().expect("the main screen"));
    settle(runtime);
    let all = actions(runtime);
    let job = all.iter().rev().find_map(|action| match action {
        Action::BrowserFile { job, .. } => Some(job.clone()),
        _ => None,
    });
    match job.expect("a download") {
        Job::Served { path, folder, name } => {
            assert_eq!(folder, Path::new(DOWNLOADS));
            (path, name)
        }
        job => panic!("{job:?}"),
    }
}

#[test]
fn a_video_of_the_project_plays_in_its_tab_and_only_when_it_is_told_to() {
    let (mut runtime, made) = ready(CLIP);
    let resource = asked(&runtime).pop().expect("asked for");
    assert_eq!(resource["_tag"], "media-file");
    let path = resource["path"].as_str().expect("a path");
    assert!(path.starts_with('/') && path.ends_with(CLIP), "{path}");
    let all = format!("{:?}", actions(&runtime));
    assert!(!all.contains("projects.readFile"), "it is no text: {all}");
    // The projects' icons are got whole too: only the video must not be.
    let whole: Vec<String> = (actions(&runtime).iter())
        .filter_map(|action| match action {
            Action::Fetch {
                source: Source::Path(path),
                ..
            } => Some(path.clone()),
            _ => None,
        })
        .filter(|path| path.ends_with(".mp4"))
        .collect();
    assert!(whole.is_empty(), "it is not got whole: {whole:?}");
    let clip = made.clip("night run.mp4");
    assert_eq!(clip.state.get(), State::Ready);
    // As large as the tab lets it be, in its own shape and in the middle.
    let ([x, y, w, h], tab) = (rect(&runtime, "player"), rect(&runtime, "tab-player"));
    assert!((w / h - 1280.0 / 720.0).abs() < 0.02, "{w} {h}");
    assert!((w - (tab[2] - 32.0)).abs() < 1.0, "{w} of {tab:?}");
    assert!((x + w / 2.0 - tab[0] - tab[2] / 2.0).abs() < 1.0);
    assert!((y + h / 2.0 - tab[1] - tab[3] / 2.0).abs() < 1.0);
    press(&mut runtime, "start");
    assert_eq!(clip.state.get(), State::Playing);
    // Both buttons save it. The one in the head comes first: a notice would lie over it.
    for button in ["file-save", "download"] {
        press(&mut runtime, button);
        let (path, name) = saved(&mut runtime);
        assert_eq!(name, "night run.mp4", "{button}");
        assert_eq!(path, "/api/assets/t/night%20run.mp4", "{button}");
    }
}

#[test]
fn a_sound_from_elsewhere_on_the_machine_plays_in_its_tab() {
    let (mut runtime, made) = ready(BELL);
    assert_eq!(asked(&runtime).pop().expect("asked for")["path"], BELL);
    assert!(says(&runtime, "harbour bell.mp3"));
    press(&mut runtime, "play");
    let bell = made.clip("harbour bell.mp3");
    assert_eq!(bell.state.get(), State::Playing);
}

#[test]
fn another_tab_pauses_it_and_closing_its_own_ends_it() {
    let (mut runtime, made) = ready(CLIP);
    press(&mut runtime, "start");
    let clip = made.clip("night run.mp4");
    clip.time.set(20.0);
    open(&mut runtime, Surface::Diff);
    assert_eq!(clip.state.get(), State::Ready, "it is not heard any more");
    open(&mut runtime, Surface::File(CLIP.to_owned()));
    assert_eq!(
        clip.state.get(),
        State::Ready,
        "nor does it go on by itself"
    );
    // It was not written since: the same player, where it was.
    serve(runtime.state.main_mut().expect("the main screen"));
    settle(&mut runtime);
    assert_eq!(made.times.get(), 1);
    assert!((clip.time.get() - 20.0).abs() < f64::EPSILON);
    // One that was is got anew.
    open(&mut runtime, Surface::Diff);
    open(&mut runtime, Surface::File(CLIP.to_owned()));
    serve_at(
        runtime.state.main_mut().expect("the main screen"),
        "another",
    );
    settle(&mut runtime);
    assert_eq!(made.times.get(), 2);
    let newer = made.clip("night run.mp4");
    let held = Rc::strong_count(&newer);
    let main = runtime.state.main_mut().expect("the main screen");
    main.close_surface(&Surface::File(CLIP.to_owned()).id());
    settle(&mut runtime);
    assert!(Rc::strong_count(&newer) < held, "it is let go");
}

#[test]
fn an_address_that_comes_after_its_tab_was_closed_is_not_kept() {
    let (mut runtime, made) = ready(CLIP);
    let dawn = Surface::File("charts/dawn.mp4".to_owned());
    open(&mut runtime, dawn.clone());
    let main = runtime.state.main_mut().expect("the main screen");
    main.close_surface(&dawn.id());
    serve(main);
    settle(&mut runtime);
    assert_eq!(made.times.get(), 1, "nothing plays it any more");
    open(&mut runtime, dawn);
    serve(runtime.state.main_mut().expect("the main screen"));
    settle(&mut runtime);
    press(&mut runtime, "start");
    assert_eq!(made.clip("dawn.mp4").state.get(), State::Playing);
}

#[test]
fn it_falls_silent_when_the_tree_takes_its_place() {
    let (mut runtime, made) = ready(CLIP);
    press(&mut runtime, "start");
    let main = runtime.state.main_mut().expect("the main screen");
    main.show_folder("charts", CLIP, true);
    assert_eq!(made.clip("night run.mp4").state.get(), State::Ready);
}

/// The tree was opened while the panel was narrow, and is beside the film in a wide one.
#[test]
fn it_falls_silent_when_a_narrower_panel_brings_the_tree_into_its_place() {
    let (mut runtime, made) = ready(CLIP);
    let steps = narrow_to_one(&mut runtime);
    press(&mut runtime, "file-explorer");
    narrow_by(&mut runtime, -steps, |_| ());
    press(&mut runtime, "start");
    let clip = made.clip("night run.mp4");
    assert_eq!(clip.state.get(), State::Playing, "the tree is beside it");
    narrow_by(&mut runtime, steps, |_| ());
    woken(&mut runtime);
    assert_eq!(clip.state.get(), State::Ready);
    narrow_by(&mut runtime, -steps, |_| ());
    woken(&mut runtime);
    assert_eq!(
        clip.state.get(),
        State::Ready,
        "nor does it go on by itself"
    );
}

#[test]
fn a_video_of_a_message_that_could_not_be_had_is_asked_for_when_it_is_opened_again() {
    let (mut runtime, made) = ready(CLIP);
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_attachment("sent-1", "Quay.mov");
    let asked = |runtime: &Runtime<App>| {
        let all = actions(runtime);
        let numbers = all.iter().rev().find_map(|action| match action {
            Action::Call { number, call } if call.method == "assets.createUrl" => Some(*number),
            _ => None,
        });
        numbers.expect("asked for")
    };
    let number = asked(&runtime);
    let refusal = Refusal {
        tag: "AssetWorkspaceContextNotFoundError".to_owned(),
        text: "No such file.".to_owned(),
    };
    let main = runtime.state.main_mut().expect("the main screen");
    main.heard(Event::Answered {
        number,
        answer: Err(refusal),
    });
    settle(&mut runtime);
    assert!(says(&runtime, "Video unavailable"));
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_attachment("sent-1", "Quay.mov");
    assert_ne!(asked(&runtime), number);
    serve(runtime.state.main_mut().expect("the main screen"));
    settle(&mut runtime);
    assert_eq!(made.times.get(), 2);
}

#[test]
fn a_video_of_a_message_plays_in_its_tab_and_is_not_got_whole() {
    let (mut runtime, made) = ready(CLIP);
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_attachment("sent-1", "Quay.mov");
    serve(main);
    settle(&mut runtime);
    let resource = asked(&runtime).pop().expect("asked for");
    assert_eq!(resource["attachmentId"], "sent-1");
    assert_eq!(made.times.get(), 2);
    assert!(main_of(&runtime).opened_attachment("sent-1").is_none());
    press(&mut runtime, "start");
    // The made-up server calls it so.
    assert_eq!(made.clip("output.png").state.get(), State::Playing);
    press(&mut runtime, "attachment-save");
    assert_eq!(saved(&mut runtime).1, "Quay.mov");
}

#[test]
fn a_right_press_on_it_copies_its_path_and_opens_it_elsewhere() {
    let (mut runtime, _made) = ready(CLIP);
    let main = runtime.state.main_mut().expect("the main screen");
    main.set_config(&json!({"availableEditors": ["file-manager"], "settings": {}}));
    settle(&mut runtime);
    let [x, y, w, h] = rect(&runtime, "player");
    runtime.secondary_down(x + w / 2.0, y + h / 2.0);
    runtime.secondary_up(x + w / 2.0, y + h / 2.0);
    settle(&mut runtime);
    let entries = main_of(&runtime).small_menu_entries();
    assert_eq!(
        entries,
        ["Copy full path", "Copy relative path", "Open", "Save video"]
    );
}

#[test]
fn a_file_with_no_preview_is_saved_and_opened_elsewhere() {
    let mut runtime = scene("file-binary");
    assert!(says(&runtime, "No preview for this file"));
    let hint = "Save it to open in an app that supports bin files.";
    assert!(says(&runtime, hint));
    press(&mut runtime, "no-preview-download");
    assert_eq!(saved(&mut runtime).1, "lamp.bin");
    let resource = asked(&runtime).pop().expect("asked for");
    assert_eq!(resource["disposition"], "attachment");
    press(&mut runtime, "no-preview-open");
    let opened = format!("{:?}", actions(&runtime).last());
    assert!(opened.contains("shell.openInEditor"), "{opened}");
    assert!(opened.contains("data/lamp.bin"), "{opened}");
    press(&mut runtime, "no-preview-reveal");
    let shown = format!("{:?}", actions(&runtime).last());
    assert!(shown.contains("reveal"), "{shown}");
}

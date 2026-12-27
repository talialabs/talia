//! Recording a browser page.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, Ordering};

use rune::{Key, KeyEvent, Mods, Runtime};
use talia_native::app::{App, Server};
use talia_native::scenes;
use talia_native_client::Action;

use crate::attached_words::told;
use crate::window::main_of;
use crate::{scene, scene_timed, settle};

fn actions(runtime: &Runtime<App>) -> &[Action] {
    let main = runtime.state.main().expect("the main screen");
    let Server::Scripted(actions) = &main.server else {
        panic!("a scripted server");
    };
    actions
}

/// Sockets opened and not closed since.
fn watched(runtime: &Runtime<App>) -> usize {
    let count = |open: bool| {
        let kind = |action: &&Action| match action {
            Action::Watch { .. } => open,
            Action::Unwatch { .. } => !open,
            _ => false,
        };
        actions(runtime).iter().filter(kind).count()
    };
    count(true) - count(false)
}

/// A picture of one shade comes on the page's socket.
fn picture(runtime: &Runtime<App>, shade: u8) {
    let paint = actions(runtime)
        .iter()
        .rev()
        .find_map(|action| match action {
            Action::Watch { watch, .. } => Some(watch.paint.clone()),
            _ => None,
        })
        .expect("a socket");
    let mut file = Vec::new();
    let mut png = png::Encoder::new(&mut file, 64, 48);
    png.set_color(png::ColorType::Rgb);
    let mut writer = png.write_header().expect("a header");
    writer
        .write_image_data(&[shade; 64 * 48 * 3])
        .expect("a picture");
    writer.finish().expect("a file");
    paint(&file).expect("painted");
}

fn saved(folder: &Path) -> Vec<PathBuf> {
    let listed = std::fs::read_dir(folder).expect("the folder");
    listed
        .map(|entry| entry.expect("an entry").path())
        .collect()
}

/// The index is at the end of a movie: with it the file can be played.
fn whole(file: &Path) -> bool {
    let written = std::fs::read(file).unwrap_or_default();
    written.windows(4).any(|four| four == b"moov")
}

fn shows(runtime: &Runtime<App>, words: &str) -> bool {
    runtime.elements().into_iter().any(|element| {
        [element.text.as_deref(), element.label.as_deref()]
            .into_iter()
            .flatten()
            .any(|one| one.contains(words))
    })
}

/// Waits for the movie's thread: the ticks only ask whether it is done.
fn finished(runtime: &mut Runtime<App>, clock: &AtomicI64, words: &str) {
    for _ in 0..2_000 {
        clock.fetch_add(500, Ordering::SeqCst);
        runtime.update(|_, _| ());
        runtime.frame(0.5);
        if shows(runtime, words) {
            return;
        }
        std::thread::yield_now();
    }
    panic!("never said {words:?}");
}

#[test]
fn a_page_is_recorded_into_the_downloads_and_offered_to_the_chat() {
    static CLOCK: AtomicI64 = AtomicI64::new(0);
    CLOCK.store(scenes::NOW, Ordering::SeqCst);
    let folder = tempfile::tempdir().expect("a folder");
    let mut runtime = scene_timed("browser", || CLOCK.load(Ordering::SeqCst));
    // With nowhere to put it, there is no button.
    assert!(runtime.find("browser-record").is_none());
    runtime.state.downloads = Some(folder.path().to_owned());
    runtime.update(|_, _| ());
    settle(&mut runtime);
    picture(&runtime, 40);
    runtime.click("browser-record");
    settle(&mut runtime);
    assert!(shows(&runtime, "Stop recording"));
    CLOCK.fetch_add(2_000, Ordering::SeqCst);
    picture(&runtime, 200);
    CLOCK.fetch_add(63_000, Ordering::SeqCst);
    runtime.update(|_, _| ());
    runtime.frame(0.5);
    assert!(shows(&runtime, "1:05"));
    runtime.click("browser-record");
    finished(&mut runtime, &CLOCK, "Recording saved");
    let files = saved(folder.path());
    let [file] = files.as_slice() else {
        panic!("one file: {files:?}");
    };
    let written = std::fs::read(file).expect("the movie");
    assert_eq!(written.get(4..8), Some(b"ftyp".as_slice()));
    assert!(shows(&runtime, "Record page"));
    // The movie goes into the thread's message.
    let name = file
        .file_name()
        .and_then(|name| name.to_str())
        .expect("a name");
    // The page has the keyboard: the message is in the pane of its conversation, beside it.
    let message = |runtime: &Runtime<App>| {
        let main = main_of(runtime);
        let talk = main.pane_of("t1").expect("the conversation's pane");
        assert!(main.held().is_some());
        let words = main.with_pane(talk, |main| main.draft_words());
        told(&words.expect("its words"))
    };
    assert_eq!(message(&runtime), "");
    let button = runtime
        .elements()
        .into_iter()
        .find(|element| element.label.as_deref() == Some("Add to chat"))
        .expect("the button")
        .rect;
    let (x, y) = (button[0] + button[2] / 2.0, button[1] + button[3] / 2.0);
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    settle(&mut runtime);
    // It stands in the words as its chip, once, and goes with them.
    assert_eq!(message(&runtime), format!("<{name}> "));
    // The person sees it in the field, and no row says it again.
    assert!(shows(&runtime, name));
    assert!(!shows(&runtime, "Attached files"));
    let files = main_of(&runtime).files();
    let files: Vec<_> = files.iter().map(|one| &*one.name).collect();
    assert_eq!(files, [name]);
}

/// ⌥⌘B, or Alt+Ctrl+B elsewhere.
fn side_pane(runtime: &mut Runtime<App>) {
    let mac = cfg!(target_os = "macos");
    let mods = Mods {
        cmd: true,
        ctrl: !mac,
        logo: mac,
        alt: true,
        ..Mods::default()
    };
    runtime.key(KeyEvent {
        key: Key::Command('b'),
        mods,
    });
}

#[test]
fn a_recording_goes_on_while_its_page_is_off_the_screen() {
    let folder = tempfile::tempdir().expect("a folder");
    let mut runtime = scene("browser");
    runtime.state.downloads = Some(folder.path().to_owned());
    runtime.update(|_, _| ());
    settle(&mut runtime);
    runtime.click("browser-record");
    settle(&mut runtime);
    side_pane(&mut runtime);
    settle(&mut runtime);
    runtime.click("float-close");
    settle(&mut runtime);
    // Nothing shows the page, and its socket stays for the movie.
    assert_eq!(watched(&runtime), 1);
    side_pane(&mut runtime);
    settle(&mut runtime);
    assert_eq!(watched(&runtime), 1);
    assert!(shows(&runtime, "Stop recording"));
}

#[test]
fn going_to_pair_another_server_ends_the_movie_and_says_where_it_is() {
    let folder = tempfile::tempdir().expect("a folder");
    let mut runtime = scene("browser");
    runtime.state.downloads = Some(folder.path().to_owned());
    runtime.update(|_, _| ());
    settle(&mut runtime);
    picture(&runtime, 90);
    runtime.click("browser-record");
    settle(&mut runtime);
    runtime.update(|app, _| app.add_machine());
    settle(&mut runtime);
    // Another thread writes the movie.
    for _ in 0..2_000 {
        runtime.update(|_, _| ());
        runtime.frame(0.5);
        if let [file] = saved(folder.path()).as_slice()
            && whole(file)
        {
            return;
        }
        std::thread::yield_now();
    }
    panic!("one whole movie: {:?}", saved(folder.path()));
}

#[test]
fn a_device_screen_is_recorded_and_saved_when_it_is_no_longer_watched() {
    static CLOCK: AtomicI64 = AtomicI64::new(0);
    CLOCK.store(scenes::NOW, Ordering::SeqCst);
    let folder = tempfile::tempdir().expect("a folder");
    let mut runtime = scene_timed("device", || CLOCK.load(Ordering::SeqCst));
    assert!(runtime.find("device:record").is_none());
    runtime.state.downloads = Some(folder.path().to_owned());
    runtime.update(|_, _| ());
    settle(&mut runtime);
    runtime.click("device:record");
    settle(&mut runtime);
    CLOCK.fetch_add(4_000, Ordering::SeqCst);
    runtime.update(|_, _| ());
    runtime.frame(0.5);
    assert!(shows(&runtime, "Stop recording (0:04)"));
    runtime.click("device:record");
    finished(&mut runtime, &CLOCK, "Recording saved");

    // Put away while recording: there are no more pictures, and the movie is saved.
    runtime.click("device:record");
    settle(&mut runtime);
    side_pane(&mut runtime);
    for _ in 0..2_000 {
        CLOCK.fetch_add(500, Ordering::SeqCst);
        runtime.update(|_, _| ());
        runtime.frame(0.5);
        let files = saved(folder.path());
        if files.len() == 2 && files.iter().all(|file| whole(file)) {
            return;
        }
        std::thread::yield_now();
    }
    panic!("{:?}", saved(folder.path()));
}

/// The server's tabs are closed one after another: with the last one it goes, and the other is shown.
fn closes_the_tabs(runtime: &mut Runtime<App>) {
    let mac = cfg!(target_os = "macos");
    let mods = Mods {
        cmd: true,
        ctrl: !mac,
        logo: mac,
        ..Mods::default()
    };
    for _ in 0..6 {
        if runtime.state.main().expect("one").environment == "Tower" {
            break;
        }
        runtime.key(KeyEvent {
            key: Key::Command('w'),
            mods,
        });
        settle(runtime);
    }
    assert_eq!(runtime.state.main().expect("one").environment, "Tower");
}

#[test]
fn a_server_taken_off_the_window_ends_its_movie_and_the_other_says_where_it_is() {
    static CLOCK: AtomicI64 = AtomicI64::new(0);
    CLOCK.store(scenes::NOW, Ordering::SeqCst);
    let folder = tempfile::tempdir().expect("a folder");
    let mut runtime = scene_timed("two-servers-browser", || CLOCK.load(Ordering::SeqCst));
    runtime.state.downloads = Some(folder.path().to_owned());
    runtime.update(|_, _| ());
    settle(&mut runtime);
    picture(&runtime, 90);
    runtime.click("browser-record");
    settle(&mut runtime);
    closes_the_tabs(&mut runtime);
    assert_eq!(saved(folder.path()).len(), 1);
    // Whether it was written before that server went, and said there, or after.
    finished(&mut runtime, &CLOCK, "Recording saved");
}

#[test]
fn where_a_movie_is_goes_along_when_its_server_is_taken_off_the_window() {
    static CLOCK: AtomicI64 = AtomicI64::new(0);
    CLOCK.store(scenes::NOW, Ordering::SeqCst);
    let folder = tempfile::tempdir().expect("a folder");
    let mut runtime = scene_timed("two-servers-browser", || CLOCK.load(Ordering::SeqCst));
    runtime.state.downloads = Some(folder.path().to_owned());
    runtime.update(|_, _| ());
    settle(&mut runtime);
    picture(&runtime, 90);
    runtime.click("browser-record");
    settle(&mut runtime);
    runtime.click("browser-record");
    finished(&mut runtime, &CLOCK, "Recording saved");
    // It is said in a thread of the server that goes now.
    closes_the_tabs(&mut runtime);
    assert!(shows(&runtime, "Recording saved"));
    // Closed by nobody, it goes by itself, and is not said again.
    for _ in 0..40 {
        CLOCK.fetch_add(500, Ordering::SeqCst);
        runtime.update(|_, _| ());
        runtime.frame(0.5);
    }
    assert!(!shows(&runtime, "Recording saved"));
}

/// What is done on the page while it is recorded.
#[derive(Clone, Copy)]
enum Done {
    Nothing,
    /// Letters, a capital, digits, a space and a sign.
    Secret,
    Enter,
    Press,
}

/// The movie of the same two pictures at the same times, with `done` in between.
fn movie_of(done: Done, clock: &'static AtomicI64, read: fn() -> i64) -> Vec<u8> {
    clock.store(scenes::NOW, Ordering::SeqCst);
    let folder = tempfile::tempdir().expect("a folder");
    let mut runtime = scene_timed("browser", read);
    for key in [
        "browserRecordingShowKeyPresses",
        "browserRecordingShowMousePresses",
    ] {
        let setting = talia_native_client::preferences::setting(key).expect("a setting");
        runtime.update(|app, _| app.set_setting(setting, true.into()));
    }
    runtime.state.downloads = Some(folder.path().to_owned());
    runtime.update(|_, _| ());
    settle(&mut runtime);
    picture(&runtime, 40);
    // The page has the keyboard before the recording: the press is not in the movie.
    runtime.click("browser-page");
    settle(&mut runtime);
    runtime.click("browser-record");
    settle(&mut runtime);
    runtime.click("browser-page");
    settle(&mut runtime);
    clock.fetch_add(500, Ordering::SeqCst);
    let key = |runtime: &mut Runtime<App>, key: Key, shift: bool| {
        let mods = Mods {
            shift,
            ..Mods::default()
        };
        runtime.key(KeyEvent {
            key: key.clone(),
            mods,
        });
        runtime.key_up(KeyEvent { key, mods });
    };
    match done {
        Done::Nothing => {}
        Done::Secret => {
            for (one, shift) in [
                ("h", false),
                ("U", true),
                ("7", false),
                (" ", false),
                ("@", true),
            ] {
                key(&mut runtime, Key::Text(one.into()), shift);
            }
        }
        Done::Enter => key(&mut runtime, Key::Enter, false),
        Done::Press => runtime.click("browser-page"),
    }
    settle(&mut runtime);
    clock.fetch_add(2_000, Ordering::SeqCst);
    picture(&runtime, 200);
    runtime.click("browser-record");
    finished(&mut runtime, clock, "Recording saved");
    let files = saved(folder.path());
    let [file] = files.as_slice() else {
        panic!("one file: {files:?}");
    };
    std::fs::read(file).expect("the movie")
}

#[test]
fn what_is_typed_never_reaches_the_movie_and_other_keys_and_presses_do() {
    static CLOCK: AtomicI64 = AtomicI64::new(0);
    let of = |done| movie_of(done, &CLOCK, || CLOCK.load(Ordering::SeqCst));
    // The clock stops moving once the movie is written, so the same pictures give the same file.
    let plain = of(Done::Nothing);
    assert_eq!(of(Done::Nothing), plain);
    assert!(of(Done::Secret) == plain, "a typed key changed the movie");
    assert!(of(Done::Enter) != plain, "Enter is not in the movie");
    assert!(of(Done::Press) != plain, "a press is not in the movie");
}

#[test]
fn a_second_recording_starts_at_once_after_the_first_is_stopped() {
    let folder = tempfile::tempdir().expect("a folder");
    let mut runtime = scene("browser");
    runtime.state.downloads = Some(folder.path().to_owned());
    runtime.update(|_, _| ());
    settle(&mut runtime);
    picture(&runtime, 90);
    runtime.click("browser-record");
    settle(&mut runtime);
    // Stop and start again with no time between: the first movie is still being written.
    runtime.click("browser-record");
    settle(&mut runtime);
    runtime.click("browser-record");
    settle(&mut runtime);
    assert!(
        shows(&runtime, "Stop recording"),
        "{:#?}",
        runtime.elements()
    );
    picture(&runtime, 40);
    runtime.click("browser-record");
    settle(&mut runtime);
    runtime.update(|app, _| app.add_machine());
    settle(&mut runtime);
    let files = saved(folder.path());
    assert_eq!(files.len(), 2, "{files:?}");
}

/// A message about a movie stands under the page's tools, so the record button is free at once.
/// The web app's toast lies over it for as long as it stays.
#[test]
fn the_message_about_a_movie_leaves_the_record_button_to_be_pressed_again() {
    static CLOCK: AtomicI64 = AtomicI64::new(0);
    CLOCK.store(scenes::NOW, Ordering::SeqCst);
    let folder = tempfile::tempdir().expect("a folder");
    let mut runtime = scene_timed("browser", || CLOCK.load(Ordering::SeqCst));
    runtime.state.downloads = Some(folder.path().to_owned());
    runtime.update(|_, _| ());
    settle(&mut runtime);
    picture(&runtime, 90);
    runtime.click("browser-record");
    settle(&mut runtime);
    runtime.click("browser-record");
    finished(&mut runtime, &CLOCK, "Recording saved");
    let rect = |runtime: &Runtime<App>, key: &str| {
        let elements = runtime.elements();
        let found = elements
            .iter()
            .find(|one| one.path.to_string().ends_with(key));
        found.unwrap_or_else(|| panic!("no {key}")).rect
    };
    let [_, y, _, high] = rect(&runtime, "browser-record");
    let [_, top, _, _] = rect(&runtime, "notices");
    assert!(y + high <= top, "over the button: {y} + {high}, from {top}");
    runtime.click("browser-record");
    settle(&mut runtime);
    assert!(shows(&runtime, "Stop recording"));
    // And the message goes by itself.
    for _ in 0..12 {
        CLOCK.fetch_add(1_000, Ordering::SeqCst);
        runtime.update(|_, _| ());
        runtime.frame(1.0);
    }
    settle(&mut runtime);
    assert!(!shows(&runtime, "Recording saved"));
}

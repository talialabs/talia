//! "Take snapshot" with the system stood in: no picture of a screen is taken here.

use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use rune::privacy::{self, Permission, PermissionStatus};
use rune::{
    Env, Key, KeyEvent, Mods, PhysicalInput, PhysicalKeyCode, Runtime, Shortcut, ShortcutError,
};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::app::settings::Page;
use talia_native::app::snapshot_settings::{
    Bound, Choices, ENABLED, Hotkeys, INCLUDE_TEXT, RESUME, SHORTCUT, Sound, Step, unfit_on,
};
use talia_native::{SIZE, host_with};
use talia_native_client::send::Picture;
use talia_native_client::snapshot::app_text::Context;
use talia_native_client::snapshot::{self, Ask, Desktop, Failure, Taken};
use talia_native_client::{Action, Event, Refusal, Store};
use talia_native_testing::{Home, Server};

use crate::attached_words::told;
use crate::machines::open;
use crate::many;
use crate::palette::chord;
use crate::server::{now, until};
use crate::settings_chat::{attach_beside, hold_pictures, large_picture, wait_for_pictures};
use crate::window::{actions, main_of, toast, toasted};
use crate::{FRAME, enter, scene, settle};

#[derive(Debug, Default)]
struct Stood {
    asks_leave: bool,
    fails: Option<fn() -> Failure>,
    /// The capture ends only when this says so.
    waits: Option<Mutex<Receiver<()>>>,
    /// The window is so large that its picture is made smaller first.
    large: bool,
    /// The system can read a window's text.
    reads: bool,
    icon: Option<String>,
}

impl Desktop for Stood {
    fn take(&self, _: &Ask) -> Result<Taken, Failure> {
        if let Some(waits) = &self.waits {
            waits.lock().expect("unshared").recv().ok();
        }
        if let Some(failure) = self.fails {
            return Err(failure());
        }
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        png.extend([0, 0, 0, 4, 0, 0, 0, 3, 8, 6, 0, 0, 0]);
        if self.large {
            // Large enough that it has to be made smaller.
            let rgba = vec![200; 3000 * 1500 * 4];
            png = rune::image::encode_png_rgba8(3000, 1500, &rgba).expect("a PNG");
        }
        Ok(Taken {
            png,
            app_name: "Notes".to_owned(),
            window_title: "Shopping".to_owned(),
            app_identifier: None,
        })
    }

    fn needs_screen_recording(&self) -> bool {
        self.asks_leave
    }

    fn can_flash(&self) -> bool {
        true
    }

    fn can_read_text(&self) -> bool {
        self.reads
    }

    fn take_with_text(&self, ask: &Ask) -> Result<(Taken, Option<Context>), Failure> {
        let taken = self.take(ask)?;
        let size = snapshot::png_size(&taken.png).expect("a PNG");
        let tree = json!({
            "format": "element-tree", "coordinateSpace": "captured-image",
            "imageSize": {"width": size.0, "height": size.1}, "truncated": false,
            "root": {"role": "window", "name": "Shopping", "children": [],
                "bounds": {"x": 0, "y": 0, "width": size.0, "height": size.1}},
        });
        let read = ask.text.then(|| Context {
            text: Some("oat milk".to_owned()),
            tree: Some(tree),
            icon: None,
        });
        let mut context = read.unwrap_or_default();
        context.icon.clone_from(&self.icon);
        Ok((taken, Some(context)))
    }
}

/// The chords asked of the system, which answers when a test says so.
#[derive(Default)]
struct Keys(Mutex<Vec<Option<String>>>);

impl Hotkeys for Keys {
    fn bind(&self, chord: Option<Shortcut>) {
        let mut asked = self.0.lock().expect("lock");
        asked.push(chord.map(|chord| chord.to_string()));
    }
}

fn keyed(runtime: &mut Runtime<App>) -> Arc<Keys> {
    let keys = Arc::new(Keys::default());
    runtime.state.hotkeys = Some(keys.clone());
    keys
}

fn asked(keys: &Keys) -> Vec<Option<String>> {
    std::mem::take(&mut *keys.0.lock().expect("lock"))
}

fn bound(runtime: &mut Runtime<App>, chord: &str, result: Result<(), ShortcutError>) {
    let chord = chord.parse().ok();
    runtime.update(move |app, _| app.snapshot_shortcut_bound(chord, result));
    settle(runtime);
}

fn page(runtime: &mut Runtime<App>) {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        main.open_settings(Page::SnapShots);
    });
    settle(runtime);
}

fn with(stood: Stood) -> Runtime<App> {
    let mut runtime = scene("tools");
    runtime.state.snapshots = Some(Arc::new(stood));
    let main = runtime.state.main_mut().expect("main");
    main.keep_preference(ENABLED, json!(true));
    runtime
}

fn choose(runtime: &mut Runtime<App>) {
    chord(runtime);
    for letter in "take snapshot".chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(runtime);
    runtime.key(KeyEvent::from(Key::Enter));
    settle(runtime);
}

fn press(runtime: &mut Runtime<App>, key: &str) {
    runtime.click(key);
    settle(runtime);
}

/// Does what the client does with the last capture asked for.
fn answered(runtime: &mut Runtime<App>) {
    let asked = actions(runtime)
        .iter()
        .rev()
        .find_map(|action| match action {
            Action::SnapShot {
                number,
                desktop,
                ask,
                captured_at,
            } => Some((
                *number,
                snapshot::answer(desktop.as_ref(), ask, captured_at),
            )),
            _ => None,
        });
    let (number, answer) = asked.expect("a capture was asked for");
    let main = runtime.state.main_mut().expect("the main screen");
    main.heard(Event::Answered { number, answer });
    runtime.update(|_, _| ());
}

#[test]
fn the_picture_goes_into_the_draft_with_what_it_is_of() {
    let mut runtime = with(Stood::default());
    choose(&mut runtime);
    assert!(main_of(&runtime).pictures().is_empty());
    answered(&mut runtime);
    let [picture] = main_of(&runtime).pictures() else {
        panic!("one picture");
    };
    assert!(picture.name.starts_with("window-"), "{}", picture.name);
    let source = picture.source.as_deref().expect("a source");
    assert_eq!(source["kind"], "snap-shot");
    assert_eq!(source["appName"], "Notes");
    assert_eq!(source["windowTitle"], "Shopping");
    // What goes to the agent with it is on the tile, and whole above the picture.
    let said = |runtime: &Runtime<App>, key: &str| {
        let all = runtime.elements().into_iter();
        let under = all.filter(|one| one.path.contains(key));
        let words: Vec<String> = under.filter_map(|one| one.accessible_name).collect();
        words.join(" ")
    };
    settle(&mut runtime);
    let tile = said(&runtime, "snap-shot-details");
    assert!(
        tile.contains("Notes") && tile.contains("Shopping"),
        "{tile}"
    );
    let mark = said(&runtime, "snap-shot-mark");
    assert!(mark.contains("No accessibility data"), "{mark}");
    press(&mut runtime, "snap-shot-mark");
    assert!(runtime.find("snap-shot-no-data").is_some());
    let whole = said(&runtime, "snap-shot-source");
    assert!(
        whole.contains("Notes") && whole.contains("Shopping"),
        "{whole}"
    );
}

/// The source that a message about to leave carries for its first picture.
fn title_sent(attachments: &Value) -> &Value {
    &attachments[0]["source"]["windowTitle"]
}

fn stored() -> Result<Value, Refusal> {
    Ok(
        json!({"attachments": [{"type": "image", "id": "stored", "name": "window.png",
        "mimeType": "image/png", "sizeBytes": 1}]}),
    )
}

#[test]
fn a_new_thread_s_first_message_says_what_the_picture_is_of() {
    let mut runtime = with(Stood::default());
    runtime.click("new-thread");
    crate::take_the_current(&mut runtime);
    settle(&mut runtime);
    choose(&mut runtime);
    answered(&mut runtime);
    runtime.click("message");
    enter(&mut runtime, "What is this?");
    settle(&mut runtime);
    let (number, _) = many::calls(&runtime, "assets.persistChatAttachments")
        .pop()
        .expect("stored first");
    many::answer(&mut runtime, number, stored());
    let (_, launch) = many::calls(&runtime, "orchestration.launchThread")
        .pop()
        .expect("a launch");
    let attachments = &launch.payload["initialMessage"]["attachments"];
    assert_eq!(title_sent(attachments), "Shopping", "{}", launch.payload);
}

/// With nothing here to begin a thread in, the picture is for one on the machine that has a
/// project.
#[test]
fn a_snapshot_with_no_project_here_begins_its_thread_on_another_machine() {
    let mut runtime = scene("spread");
    let project = crate::spread::only_tower_has_a_project(&mut runtime);
    runtime.state.snapshots = Some(Arc::new(Stood::default()));
    let main = runtime.state.main_mut().expect("main");
    main.keep_preference(ENABLED, json!(true));
    runtime.update(|app, _| app.take_snapshot());
    settle(&mut runtime);
    let main = runtime.state.main().expect("main");
    assert_eq!(main.environment, "Tower");
    let draft = main.new_draft().expect("a new thread");
    assert_eq!(draft.row.project_id, project);
}

/// The window is not moved where this machine may only not have said yet what it has: while its
/// list has not arrived, or with a thread open that the list does not have.
#[test]
fn a_snapshot_stays_here_while_this_machine_may_have_a_place_for_it() {
    for way in ["no list", "a thread without a row"] {
        let mut runtime = scene("spread");
        crate::spread::only_tower_has_a_project(&mut runtime);
        runtime.state.snapshots = Some(Arc::new(Stood::default()));
        let main = runtime.state.main_mut().expect("main");
        main.keep_preference(ENABLED, json!(true));
        match way {
            "no list" => Arc::make_mut(&mut main.view.shell).loaded = false,
            _ => main.open_thread("not-listed"),
        }
        runtime.update(|app, _| app.take_snapshot());
        settle(&mut runtime);
        let main = runtime.state.main().expect("main");
        assert_eq!(main.environment, "Desk", "{way}");
    }
}

/// Without leave to record the screen it is refused where the window is, and nothing is begun.
#[test]
fn a_snapshot_without_leave_moves_no_window() {
    let _turn = turn();
    privacy::set_headless_status(Permission::ScreenRecording, PermissionStatus::Denied);
    let mut runtime = scene("spread");
    crate::spread::only_tower_has_a_project(&mut runtime);
    runtime.state.snapshots = Some(Arc::new(Stood {
        asks_leave: true,
        ..Stood::default()
    }));
    let main = runtime.state.main_mut().expect("main");
    main.keep_preference(ENABLED, json!(true));
    runtime.update(|app, _| app.take_snapshot());
    settle(&mut runtime);
    let main = runtime.state.main().expect("main");
    assert_eq!(main.environment, "Desk");
    assert_eq!(main.thread_id(), None);
    assert_eq!(toasted(&runtime).expect("a notice").0, "Snapshot failed");
    privacy::clear_headless_status(Permission::ScreenRecording);
}

#[test]
fn a_message_to_several_models_says_it_to_each() {
    let mut runtime = many::writing();
    runtime.state.snapshots = Some(Arc::new(Stood::default()));
    let main = runtime.state.main_mut().expect("main");
    main.keep_preference(ENABLED, json!(true));
    choose(&mut runtime);
    answered(&mut runtime);
    runtime.click("message");
    enter(&mut runtime, "What is this?");
    settle(&mut runtime);
    for (number, _) in many::calls(&runtime, "workspace.layoutCommands") {
        many::answer(&mut runtime, number, Ok(json!({"commands": []})));
    }
    let persisted = many::calls(&runtime, "assets.persistChatAttachments");
    assert_eq!(persisted.len(), 2);
    for (number, _) in persisted {
        many::answer(&mut runtime, number, stored());
    }
    let launches = many::calls(&runtime, "orchestration.launchThread");
    assert_eq!(launches.len(), 2);
    for (_, launch) in launches {
        let attachments = &launch.payload["initialMessage"]["attachments"];
        assert_eq!(title_sent(attachments), "Shopping", "{}", launch.payload);
    }
}

#[test]
fn one_capture_at_a_time_passes_over_this_app_and_goes_where_it_was_asked() {
    let mut runtime = with(Stood::default());
    let thread = main_of(&runtime).thread_id().expect("open").to_owned();
    choose(&mut runtime);
    choose(&mut runtime);
    let asked: Vec<Option<u32>> = actions(&runtime)
        .iter()
        .filter_map(|action| match action {
            Action::SnapShot { ask, .. } => Some(ask.not_process),
            _ => None,
        })
        .collect();
    assert_eq!(asked, [Some(std::process::id())]);
    let notice = toasted(&runtime).expect("a notice").0;
    assert_eq!(notice, "A snapshot is already being taken.");
    runtime.update(|app, _| app.main_mut().expect("main").open_thread("elsewhere"));
    answered(&mut runtime);
    assert!(main_of(&runtime).pictures().is_empty());
    assert_eq!(main_of(&runtime).pictures_for(&thread).len(), 1);
}

#[test]
fn a_drawing_over_it_is_still_of_that_window() {
    let mut runtime = with(Stood::default());
    choose(&mut runtime);
    answered(&mut runtime);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        let old = Arc::clone(&main.pictures()[0].bytes);
        let drawn = Picture::new("drawn.png", old.to_vec()).expect("a picture");
        let thread = main.thread_id().expect("open").to_owned();
        assert!(main.replace_picture(&thread, &old, drawn));
    });
    let [picture] = main_of(&runtime).pictures() else {
        panic!("one picture");
    };
    assert_eq!(&*picture.name, "drawn.png");
    assert!(picture.source.is_some());
}

#[test]
fn a_snapshot_that_arrives_after_the_press_takes_the_message_back() {
    let home = Home::new();
    let file = large_picture(home.path());
    let mut runtime = with(Stood::default());
    let thread = main_of(&runtime).thread_id().expect("open").to_owned();
    choose(&mut runtime);
    // A message that waits for a picture of its own, when the capture ends.
    let gate = hold_pictures(&mut runtime);
    attach_beside(&mut runtime, &file);
    runtime.click("message");
    enter(&mut runtime, "The chart.");
    press(&mut runtime, "send");
    assert!(main_of(&runtime).sending_is_held());
    answered(&mut runtime);
    assert!(!main_of(&runtime).sending_is_held());
    assert_eq!(toasted(&runtime).expect("a notice").0, "Message not sent");
    drop(gate);
    wait_for_pictures(&mut runtime, &thread);
    let sent = actions(&runtime)
        .iter()
        .any(|action| matches!(action, Action::Send { .. }));
    assert!(!sent, "nothing went");
    assert_eq!(main_of(&runtime).pictures().len(), 2);
    // The snapshot came to words and stands in them; the picture was there before any.
    let main = main_of(&runtime);
    let snapshot = main.pictures().iter().find(|one| one.source.is_some());
    let name = &snapshot.expect("the snapshot").name;
    assert_eq!(told(&main.draft_words()), format!("The chart. <{name}> "));
}

#[test]
fn a_snapshot_still_being_made_smaller_at_the_press_takes_the_message_back() {
    let mut runtime = with(Stood {
        large: true,
        ..Stood::default()
    });
    let thread = main_of(&runtime).thread_id().expect("open").to_owned();
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        main.set_picture_waker(Some(Arc::new(|| {})));
    });
    let gate = hold_pictures(&mut runtime);
    choose(&mut runtime);
    answered(&mut runtime);
    assert_eq!(main_of(&runtime).pictures_coming(&thread), 1);
    runtime.click("message");
    enter(&mut runtime, "The chart.");
    press(&mut runtime, "send");
    assert!(main_of(&runtime).sending_is_held());
    drop(gate);
    wait_for_pictures(&mut runtime, &thread);
    assert!(!main_of(&runtime).sending_is_held());
    let why = "A snapshot was not ready when you pressed send. Look at it, then send again.";
    assert_eq!(toasted(&runtime), toast("Message not sent", why));
    assert_eq!(main_of(&runtime).pictures().len(), 1);
}

#[test]
fn a_capture_ends_in_the_server_that_asked_after_another_was_shown() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (first, second, own) = (Home::new(), Home::new(), Home::new());
    let serve = |home: &Home, thread: &'static str| {
        tokio.block_on(async {
            let server = Server::start(home, 0).await;
            let session = server.pair().await;
            server.create_project(home, &session).await;
            server.create_thread(&session, thread, thread).await;
            let link = server.new_pairing_url(&session).await;
            (server, link)
        })
    };
    let (a, link_a) = serve(&first, "one");
    let (b, link_b) = serve(&second, "two");
    let store = Store::in_home(&own.path().join("home"));
    let host = host_with(store.clone(), now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link_a);
    until(&mut runtime, "the first server", |runtime| {
        open(runtime) == Some("one")
    });
    let id_a = store.load().expect("a session").environment_id;

    let (release, waits) = mpsc::channel();
    runtime.state.snapshots = Some(Arc::new(Stood {
        waits: Some(Mutex::new(waits)),
        ..Stood::default()
    }));
    let main = runtime.state.main_mut().expect("main");
    main.keep_preference(ENABLED, json!(true));
    runtime.update(|app, _| app.take_snapshot());
    crate::machines::pair_another(&mut runtime);
    runtime.click("link");
    enter(&mut runtime, &link_b);
    until(&mut runtime, "the second server", |runtime| {
        open(runtime) == Some("two")
    });
    release.send(()).expect("the capture waits");
    crate::machines::switch_to(&mut runtime, &id_a);
    until(&mut runtime, "the picture", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.pictures_for("one").len() == 1)
    });
    drop(runtime);
    tokio.block_on(a.kill());
    tokio.block_on(b.kill());
}

#[test]
fn a_failure_is_said_and_a_closed_chooser_is_not() {
    let mut runtime = with(Stood {
        fails: Some(|| Failure::Cancelled),
        ..Stood::default()
    });
    choose(&mut runtime);
    answered(&mut runtime);
    assert_eq!(toasted(&runtime), None);
    assert!(main_of(&runtime).pictures().is_empty());

    runtime.state.snapshots = Some(Arc::new(Stood {
        fails: Some(|| Failure::Refused),
        ..Stood::default()
    }));
    choose(&mut runtime);
    answered(&mut runtime);
    let said = toasted(&runtime).expect("a notice");
    assert_eq!(said.0, "Snapshot failed");
    assert_eq!(said.1, "Your desktop did not allow the snapshot.");
}

/// The system's answers are one for the whole process: the tests that set them take turns.
static PRIVACY: Mutex<()> = Mutex::new(());

fn turn() -> MutexGuard<'static, ()> {
    PRIVACY.lock().unwrap_or_else(PoisonError::into_inner)
}

#[test]
fn allow_says_that_it_asked_until_the_answer_is_known() {
    let _turn = turn();
    let mut runtime = scene("snapshot-settings-set-up");
    let words = |runtime: &Runtime<App>| -> Vec<String> {
        { runtime.elements().into_iter() }
            .flat_map(|element| [element.label, element.text])
            .flatten()
            .collect()
    };
    let asked = |runtime: &Runtime<App>| {
        words(runtime)
            .iter()
            .any(|words| words.starts_with("Asked."))
    };
    assert!(!asked(&runtime));
    press(&mut runtime, "snap-shot-allow-screen");
    let said = words(&runtime);
    assert!(asked(&runtime), "{said:#?}");
    assert!(
        said.iter()
            .any(|words| words.contains("Privacy & Security, Screen Recording.")),
        "{said:#?}"
    );
    // Allowed in System Settings: seen when the window is looked at again.
    privacy::set_headless_status(Permission::ScreenRecording, PermissionStatus::Granted);
    runtime.window_focus(false);
    runtime.window_focus(true);
    settle(&mut runtime);
    let said = words(&runtime);
    assert!(!asked(&runtime), "{said:#?}");
    assert!(said.iter().any(|words| words == "Allowed"), "{said:#?}");
    privacy::clear_headless_status(Permission::ScreenRecording);
}

#[test]
fn a_mac_that_has_not_allowed_it_is_asked_and_told() {
    let _turn = turn();
    privacy::set_headless_status(Permission::ScreenRecording, PermissionStatus::Denied);
    let mut runtime = with(Stood {
        asks_leave: true,
        ..Stood::default()
    });
    choose(&mut runtime);
    let asked = actions(&runtime)
        .iter()
        .any(|action| matches!(action, Action::SnapShot { .. }));
    assert!(!asked, "nothing is taken without leave");
    let said = toasted(&runtime).expect("a notice");
    assert_eq!(said.0, "Snapshot failed");
    assert!(said.1.contains("System Settings"), "{}", said.1);
    // Nor is its key taken from other programs.
    let keys = keyed(&mut runtime);
    runtime.update(|app, _| app.sync_snapshot_shortcut());
    assert!(keys.0.lock().expect("lock").is_empty());
    assert!(!privacy::take_open_settings_requests().is_empty());
    privacy::clear_headless_status(Permission::ScreenRecording);
}

#[test]
fn a_system_that_cannot_has_no_row_for_it() {
    let mut runtime = scene("tools");
    chord(&mut runtime);
    for letter in "take snapshot".chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(&mut runtime);
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    let asked = actions(&runtime)
        .iter()
        .any(|action| matches!(action, Action::SnapShot { .. }));
    assert!(!asked);

    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        main.open_settings(Page::Home);
    });
    settle(&mut runtime);
    assert!(runtime.find("nav-keybindings").is_some());
    assert!(runtime.find("nav-snap-shot").is_none());
    runtime.state.snapshots = Some(Arc::new(Stood::default()));
    settle(&mut runtime);
    runtime.update(|_, _| {});
    assert!(runtime.find("nav-snap-shot").is_some());
}

#[test]
fn turning_it_on_sets_it_up_with_the_shortcut() {
    let mut runtime = with(Stood::default());
    let keys = keyed(&mut runtime);
    let main = runtime.state.main_mut().expect("main");
    main.keep_preference(ENABLED, json!(false));
    page(&mut runtime);
    assert!(runtime.find("snap-shot-shortcut").is_none());

    press(&mut runtime, "snap-shot-enable");
    assert!(runtime.find("snap-shot-setup").is_some());
    assert_eq!(asked(&keys), [Some("ctrl+shift+2".to_owned())]);
    press(&mut runtime, "snap-shot-continue");
    assert!(
        runtime.find("snap-shot-done").is_none(),
        "the system has not answered"
    );
    assert_eq!(runtime.state.snap.bound, Bound::Binding);
    bound(&mut runtime, "ctrl+shift+2", Ok(()));
    press(&mut runtime, "snap-shot-done");
    assert!(runtime.find("snap-shot-setup").is_none());
    assert!(Choices::of(&runtime.state.snapshot_device()).enabled);

    // Turned off, the shortcut is let go.
    press(&mut runtime, "snap-shot-enable");
    assert_eq!(asked(&keys), [None]);
}

#[test]
fn a_set_up_left_unfinished_turns_it_off_again() {
    let mut runtime = with(Stood::default());
    let keys = keyed(&mut runtime);
    let main = runtime.state.main_mut().expect("main");
    main.keep_preference(ENABLED, json!(false));
    page(&mut runtime);
    press(&mut runtime, "snap-shot-enable");
    press(&mut runtime, "snap-shot-later");
    assert!(!Choices::of(&runtime.state.snapshot_device()).enabled);
    assert_eq!(
        asked(&keys),
        [Some("ctrl+shift+2".to_owned()), None],
        "asked for and let go"
    );
}

#[test]
fn a_refused_shortcut_is_said_and_can_be_tried_again() {
    let mut runtime = with(Stood::default());
    let keys = keyed(&mut runtime);
    page(&mut runtime);
    runtime.update(|app, _| app.sync_snapshot_shortcut());
    bound(&mut runtime, "ctrl+shift+2", Err(ShortcutError::Conflict));
    asked(&keys);
    press(&mut runtime, "snap-shot-again");
    assert_eq!(asked(&keys), [Some("ctrl+shift+2".to_owned())]);
    // The answer about a chord that was given up changes nothing.
    runtime.update(|app, _| app.set_snapshot_shortcut("ctrl+alt+s".parse().ok().as_ref()));
    bound(&mut runtime, "ctrl+shift+2", Ok(()));
    assert_eq!(runtime.state.snap.bound, Bound::Binding);
    assert_eq!(asked(&keys), [Some("ctrl+alt+s".to_owned())]);
}

fn struck(runtime: &mut Runtime<App>, key: PhysicalKeyCode, mods: Mods) {
    for pressed in [true, false] {
        runtime.physical_input(PhysicalInput::Key {
            key,
            mods,
            pressed,
            repeat: false,
            text: None,
            consumed_mods: Mods::default(),
        });
    }
    settle(runtime);
}

/// The page with `ctrl+shift+2` held.
fn holding() -> (Runtime<App>, Arc<Keys>) {
    let mut runtime = with(Stood::default());
    let keys = keyed(&mut runtime);
    page(&mut runtime);
    runtime.update(|app, _| app.sync_snapshot_shortcut());
    bound(&mut runtime, "ctrl+shift+2", Ok(()));
    asked(&keys);
    (runtime, keys)
}

fn chosen(runtime: &Runtime<App>) -> Option<String> {
    let choices = Choices::of(&runtime.state.snapshot_device());
    choices.shortcut.map(|chord| chord.to_string())
}

#[test]
fn a_press_into_the_open_recorder_takes_no_picture() {
    let (mut runtime, _) = holding();
    press(&mut runtime, "snap-shot-shortcut");
    assert!(runtime.state.snap.recorder.is_recording());
    runtime.update(|app, _| app.snapshot_pressed());
    settle(&mut runtime);
    assert!(
        !actions(&runtime)
            .iter()
            .any(|action| matches!(action, Action::SnapShot { .. }))
    );
    // Left open on a page that is gone, it holds nothing back.
    runtime.update(|app, _| app.main_mut().expect("main").close_settings());
    settle(&mut runtime);
    runtime.update(|app, _| app.snapshot_pressed());
    settle(&mut runtime);
    answered(&mut runtime);
    assert_eq!(main_of(&runtime).pictures().len(), 1);
}

#[test]
fn a_refused_chord_leaves_the_one_that_works() {
    let (mut runtime, keys) = holding();
    let other = || "ctrl+alt+s".parse::<Shortcut>().ok();
    runtime.update(move |app, _| app.set_snapshot_shortcut(other().as_ref()));
    assert_eq!(asked(&keys), [Some("ctrl+alt+s".to_owned())]);
    // Not kept before the system gives it.
    assert_eq!(chosen(&runtime).as_deref(), Some("ctrl+shift+2"));
    bound(&mut runtime, "ctrl+alt+s", Err(ShortcutError::Conflict));
    assert_eq!(chosen(&runtime).as_deref(), Some("ctrl+shift+2"));
    assert_eq!(runtime.state.snap.bound, Bound::On);
    assert_eq!(
        main_of(&runtime).snapshot_refusal(),
        Some(&ShortcutError::Conflict)
    );
    let shown = runtime
        .state
        .snap
        .recorder
        .shortcut()
        .map(ToString::to_string);
    assert_eq!(shown.as_deref(), Some("ctrl+shift+2"));
    assert!(runtime.find("snap-shot-bound").is_some());
    assert!(asked(&keys).is_empty());

    runtime.update(move |app, _| app.set_snapshot_shortcut(other().as_ref()));
    bound(&mut runtime, "ctrl+alt+s", Ok(()));
    assert_eq!(chosen(&runtime).as_deref(), Some("ctrl+alt+s"));
    assert_eq!(main_of(&runtime).snapshot_refusal(), None);

    // Said while the page stays; the next visit starts clean.
    runtime.update(|app, _| {
        app.set_snapshot_shortcut("ctrl+alt+d".parse::<Shortcut>().ok().as_ref());
    });
    bound(&mut runtime, "ctrl+alt+d", Err(ShortcutError::Conflict));
    assert!(main_of(&runtime).snapshot_refusal().is_some());
    runtime.update(|app, _| app.main_mut().expect("main").close_settings());
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).snapshot_refusal(), None);
}

#[test]
fn a_refusal_nobody_recorded_leaves_no_key_taken() {
    let (mut runtime, keys) = holding();
    // Another chord is in the preferences, as a second talia leaves them.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        main.keep_preference(SHORTCUT, json!("ctrl+alt+s"));
        app.sync_snapshot_shortcut();
    });
    settle(&mut runtime);
    assert_eq!(asked(&keys), [Some("ctrl+alt+s".to_owned())]);
    bound(&mut runtime, "ctrl+alt+s", Err(ShortcutError::Conflict));
    assert_eq!(asked(&keys), [None]);
    assert_eq!(
        runtime.state.snap.bound,
        Bound::Failed(ShortcutError::Conflict)
    );
}

#[test]
fn a_chord_that_other_programs_need_is_not_taken() {
    let none = Mods::default();
    let ctrl = Mods { ctrl: true, ..none };
    let logo = Mods { logo: true, ..none };
    for (key, mods) in [
        (PhysicalKeyCode::F5, none),
        (PhysicalKeyCode::KeyC, ctrl),
        (PhysicalKeyCode::KeyC, logo),
        (PhysicalKeyCode::KeyK, logo),
        (PhysicalKeyCode::BracketLeft, logo),
        (PhysicalKeyCode::Slash, logo),
    ] {
        let (mut runtime, keys) = holding();
        press(&mut runtime, "snap-shot-shortcut");
        struck(&mut runtime, key, mods);
        let recorder = &runtime.state.snap.recorder;
        assert!(
            recorder.rejection().is_some(),
            "{key:?} {mods:?}: recording {} {recorder:?} {:?}",
            recorder.is_recording(),
            keys.0.lock().expect("lock")
        );
        assert!(asked(&keys).is_empty(), "{key:?} {mods:?}");
        assert_eq!(chosen(&runtime).as_deref(), Some("ctrl+shift+2"));
    }
}

#[test]
fn a_cleared_shortcut_can_finish_the_first_set_up() {
    let mut runtime = with(Stood::default());
    let keys = keyed(&mut runtime);
    page(&mut runtime);
    runtime.update(|app, _| {
        app.open_snapshot_setup(Step::Shortcut, false);
        app.set_snapshot_shortcut(None);
    });
    settle(&mut runtime);
    assert_eq!(asked(&keys).last(), Some(&None));
    press(&mut runtime, "snap-shot-done");
    assert!(Choices::of(&runtime.state.snapshot_device()).enabled);
}

#[test]
fn the_shortcut_takes_a_picture_only_while_it_is_on() {
    let mut runtime = with(Stood::default());
    runtime.update(|app, _| app.snapshot_pressed());
    settle(&mut runtime);
    answered(&mut runtime);
    assert_eq!(main_of(&runtime).pictures().len(), 1);
    assert_eq!(runtime.state.snap.played, Some(Sound::Whoosh));

    let main = runtime.state.main_mut().expect("main");
    main.keep_preference(ENABLED, json!(false));
    runtime.update(|app, _| app.snapshot_pressed());
    settle(&mut runtime);
    let said = toasted(&runtime).expect("a notice");
    assert_eq!(said.0, "Enable SnapShots in Settings first.");
}

#[test]
fn the_sound_is_chosen_or_silenced() {
    let mut runtime = with(Stood::default());
    page(&mut runtime);
    press(&mut runtime, "snap-shot-click");
    assert_eq!(runtime.state.snap.played, Some(Sound::Click));
    press(&mut runtime, "snap-shot-silent");
    let chosen = Choices::of(&runtime.state.snapshot_device());
    assert_eq!(chosen.sound, None);
    assert!(chosen.flash);
    press(&mut runtime, "snap-shot-flash");
    assert!(!Choices::of(&runtime.state.snapshot_device()).flash);
    // Heard from the page, without being chosen.
    let chosen = Choices::of(&runtime.state.snapshot_device()).sound;
    press(&mut runtime, "snap-shot-play-whoosh");
    assert_eq!(runtime.state.snap.played, Some(Sound::Whoosh));
    press(&mut runtime, "snap-shot-play-click");
    assert_eq!(runtime.state.snap.played, Some(Sound::Click));
    assert_eq!(Choices::of(&runtime.state.snapshot_device()).sound, chosen);
}

/// What the source of the draft's picture holds.
fn source_of(runtime: &Runtime<App>) -> Value {
    let [picture] = main_of(runtime).pictures() else {
        panic!("one picture");
    };
    picture.source.as_deref().expect("a source").clone()
}

fn named_under(runtime: &Runtime<App>, key: &str) -> String {
    let all = runtime.elements().into_iter();
    let under = all.filter(|one| one.path.contains(key));
    let words: Vec<String> = under
        .filter_map(|one| one.accessible_name.or(one.text))
        .collect();
    words.join(" ")
}

/// Other tests draw the page's scenes at any moment, and the system's answers are one for the whole
/// process: a scene that gave a leave would let this test's window be read.
#[test]
fn a_scene_drawn_beside_a_capture_gives_no_leave() {
    let _turn = turn();
    privacy::set_headless_status(Permission::Accessibility, PermissionStatus::Denied);
    let mut runtime = with(Stood {
        reads: true,
        ..Stood::default()
    });
    for (name, _) in talia_native::scenes::ALL {
        if name.starts_with("snapshot-") {
            // Each is a screen of its own.
            crate::still::forget();
            scene(name);
        }
    }
    crate::still::forget();
    choose(&mut runtime);
    answered(&mut runtime);
    assert_eq!(source_of(&runtime).get("accessibleText"), None);
    privacy::clear_headless_state();
}

#[test]
fn the_window_s_text_goes_along_only_with_the_leave_to_read_it() {
    let _turn = turn();
    let reading = || Stood {
        reads: true,
        ..Stood::default()
    };
    privacy::set_headless_status(Permission::Accessibility, PermissionStatus::Denied);
    privacy::take_open_settings_requests();
    let mut runtime = with(reading());
    choose(&mut runtime);
    answered(&mut runtime);
    assert_eq!(source_of(&runtime).get("accessibleText"), None);
    let said = toasted(&runtime).expect("a notice");
    assert_eq!(said.0, "Only the picture was added");
    assert!(said.1.contains("Accessibility"), "{}", said.1);
    // Nothing is asked of the system unasked.
    assert!(privacy::take_open_settings_requests().is_empty());

    privacy::set_headless_status(Permission::Accessibility, PermissionStatus::Granted);
    let mut runtime = with(reading());
    choose(&mut runtime);
    answered(&mut runtime);
    assert_eq!(toasted(&runtime), None);
    assert_eq!(source_of(&runtime)["accessibleText"], "oat milk");
    settle(&mut runtime);
    // Seen on the tile, and a press on it shows the words.
    assert!(runtime.find("snap-shot-mark").is_some());
    let mark = named_under(&runtime, "snap-shot-mark");
    assert!(mark.contains("View accessibility data"), "{mark}");
    press(&mut runtime, "snap-shot-mark");
    let shown = named_under(&runtime, "snap-shot-data");
    assert!(shown.contains("element-tree"), "{shown}");

    // Switched off, nothing is read.
    let mut runtime = with(reading());
    let main = runtime.state.main_mut().expect("main");
    main.keep_preference(INCLUDE_TEXT, json!(false));
    choose(&mut runtime);
    answered(&mut runtime);
    assert_eq!(source_of(&runtime).get("accessibleText"), None);
    privacy::clear_headless_state();
}

#[test]
fn the_elements_frames_follow_the_picture_made_smaller() {
    let _turn = turn();
    privacy::set_headless_status(Permission::Accessibility, PermissionStatus::Granted);
    let mut runtime = with(Stood {
        reads: true,
        large: true,
        ..Stood::default()
    });
    let main = runtime.state.main_mut().expect("main");
    main.keep_preference("resizeImageAttachments", json!(true));
    choose(&mut runtime);
    answered(&mut runtime);
    let [picture] = main_of(&runtime).pictures() else {
        panic!("one picture");
    };
    let size = snapshot::png_size(&picture.bytes).expect("a PNG");
    assert!(size.0 < 3000, "{size:?}");
    let tree = &source_of(&runtime)["accessibility"];
    assert_eq!(
        tree["imageSize"],
        json!({"width": size.0, "height": size.1})
    );
    assert_eq!(tree["root"]["bounds"]["width"], size.0);
    privacy::clear_headless_state();
}

#[test]
fn switching_the_text_on_asks_for_accessibility() {
    let _turn = turn();
    privacy::set_headless_status(Permission::Accessibility, PermissionStatus::Denied);
    privacy::set_headless_status(Permission::ScreenRecording, PermissionStatus::Granted);
    let mut runtime = with(Stood {
        reads: true,
        asks_leave: true,
        ..Stood::default()
    });
    page(&mut runtime);
    let said = |runtime: &Runtime<App>| named_under(runtime, "snap-shot-text-status");
    // What other tests' presses left.
    privacy::take_open_settings_requests();
    assert!(said(&runtime).contains("Allow Accessibility"));
    assert!(privacy::take_open_settings_requests().is_empty());
    press(&mut runtime, "snap-shot-text");
    assert!(!Choices::of(&runtime.state.snapshot_device()).text);
    assert!(privacy::take_open_settings_requests().is_empty());
    assert!(runtime.find("snap-shot-text-status").is_none());
    press(&mut runtime, "snap-shot-text");
    assert!(Choices::of(&runtime.state.snapshot_device()).text);
    assert_eq!(privacy::take_open_settings_requests().len(), 1);

    // The set-up waits for it while it is wanted.
    runtime.update(|app, _| app.open_snapshot_setup(Step::Access, true));
    settle(&mut runtime);
    assert!(runtime.find("snap-shot-allow-text").is_some());
    assert!(runtime.find("snap-shot-continue").is_none());
    privacy::set_headless_status(Permission::Accessibility, PermissionStatus::Granted);
    settle(&mut runtime);
    assert!(runtime.find("snap-shot-continue").is_some());
    privacy::clear_headless_state();

    // A system that cannot read text has no switch, and says so.
    let mut runtime = with(Stood::default());
    page(&mut runtime);
    assert!(runtime.find("snap-shot-text").is_none());
    assert!(said(&runtime).contains("only provides a screenshot"));
}

#[test]
fn a_snapshot_moves_into_the_draft_unless_that_or_motion_is_off() {
    let moves = |runtime: &Runtime<App>| {
        let source = source_of(runtime);
        main_of(runtime).snapshot_arrives(&source)
    };
    let mut runtime = with(Stood::default());
    choose(&mut runtime);
    answered(&mut runtime);
    settle(&mut runtime);
    assert!(moves(&runtime));
    // The system asks for less motion.
    runtime.set_system_reduced_motion(true);
    settle(&mut runtime);
    runtime.update(|_, _| ());
    assert!(!moves(&runtime));
    runtime.set_system_reduced_motion(false);
    settle(&mut runtime);
    runtime.update(|_, _| ());
    assert!(moves(&runtime));
    // Seen from another thread and back, it is where it is.
    let thread = main_of(&runtime).thread_id().expect("open").to_owned();
    runtime.update(|app, _| app.main_mut().expect("main").open_thread("elsewhere"));
    runtime.update(move |app, _| app.main_mut().expect("main").open_thread(&thread));
    settle(&mut runtime);
    assert!(!moves(&runtime));

    let mut runtime = with(Stood::default());
    page(&mut runtime);
    press(&mut runtime, "snap-shot-animations");
    assert!(!Choices::of(&runtime.state.snapshot_device()).animations);
    runtime.update(|app, _| app.main_mut().expect("main").close_settings());
    settle(&mut runtime);
    choose(&mut runtime);
    answered(&mut runtime);
    assert!(!moves(&runtime));
}

/// Does what the client does with a capture, and says what was asked.
fn tried(runtime: &mut Runtime<App>) -> Option<u32> {
    let asked = actions(runtime)
        .iter()
        .rev()
        .find_map(|action| match action {
            Action::SnapShot { ask, .. } => Some(ask.not_process),
            _ => None,
        });
    answered(runtime);
    settle(runtime);
    asked.expect("a capture was asked for")
}

fn mac() -> Stood {
    Stood {
        asks_leave: true,
        ..Stood::default()
    }
}

#[test]
fn a_mac_s_set_up_tries_a_capture_before_it_goes_on() {
    let _turn = turn();
    privacy::set_headless_status(Permission::ScreenRecording, PermissionStatus::Granted);
    let mut runtime = with(Stood {
        fails: Some(|| Failure::NoWindow),
        ..mac()
    });
    let keys = keyed(&mut runtime);
    page(&mut runtime);
    runtime.update(|app, _| app.open_snapshot_setup(Step::Access, true));
    press(&mut runtime, "snap-shot-continue");
    assert!(runtime.find("snap-shot-testing").is_some());
    assert!(
        runtime.find("snap-shot-continue").is_none(),
        "one at a time"
    );
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert!(
        runtime.find("snap-shot-setup").is_some(),
        "not while a step is at work"
    );
    assert_eq!(tried(&mut runtime), None, "this app is not passed over");
    let said = named_under(&runtime, "snap-shot-test-failed");
    assert!(said.contains("No window is available"), "{said}");
    assert!(runtime.find("snap-shot-shortcut").is_none());

    runtime.state.snapshots = Some(Arc::new(mac()));
    press(&mut runtime, "snap-shot-continue");
    tried(&mut runtime);
    assert!(runtime.find("snap-shot-shortcut").is_some());
    assert!(main_of(&runtime).pictures().is_empty(), "thrown away");
    bound(&mut runtime, "ctrl+shift+2", Ok(()));
    assert!(!asked(&keys).is_empty());
    press(&mut runtime, "snap-shot-back");
    assert!(runtime.find("snap-shot-continue").is_some());
    // An answer of a step that was left changes nothing.
    press(&mut runtime, "snap-shot-continue");
    runtime.update(|app, _| app.close_snapshot_setup(true));
    runtime.update(|app, _| app.open_snapshot_setup(Step::Access, true));
    tried(&mut runtime);
    assert!(runtime.find("snap-shot-shortcut").is_none());
    privacy::clear_headless_state();
}

#[test]
fn a_set_up_the_app_was_ended_in_opens_again() {
    let _turn = turn();
    privacy::set_headless_status(Permission::ScreenRecording, PermissionStatus::Denied);
    let mut runtime = with(mac());
    page(&mut runtime);
    runtime.update(|app, _| app.open_snapshot_setup(Step::Access, false));
    settle(&mut runtime);
    press(&mut runtime, "snap-shot-allow-screen");
    let kept = runtime.state.snapshot_device().value(RESUME);
    assert_eq!(kept, "disabled");

    // As after a restart.
    runtime.update(|app, _| {
        app.snap = Default::default();
        app.main_mut().expect("main").close_settings();
        app.resume_snapshot_setup();
    });
    settle(&mut runtime);
    assert!(runtime.find("snap-shot-setup").is_some());
    press(&mut runtime, "snap-shot-later");
    assert!(runtime.state.snapshot_device().value(RESUME).is_null());
    assert!(!Choices::of(&runtime.state.snapshot_device()).enabled);
    runtime.update(|app, _| {
        app.main_mut().expect("main").close_settings();
        app.resume_snapshot_setup();
    });
    settle(&mut runtime);
    assert!(runtime.find("snap-shot-setup").is_none());
    privacy::clear_headless_state();
}

#[test]
fn the_tile_shows_the_app_s_icon_where_there_is_one() {
    let mut runtime = with(Stood::default());
    choose(&mut runtime);
    answered(&mut runtime);
    settle(&mut runtime);
    assert!(runtime.find("snap-shot-icon").is_none());

    // An 8 by 8 PNG.
    let url = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAgAAAAICAYAAADED76LAAAAD0lEQVR4nGM4QQAwjAwFACcRyAFnOMn1AAAAAElFTkSuQmCC".to_owned();
    runtime.state.snapshots = Some(Arc::new(Stood {
        icon: Some(url),
        ..Stood::default()
    }));
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        let thread = main.thread_id().expect("open").to_owned();
        main.detach(&thread, 0);
    });
    choose(&mut runtime);
    answered(&mut runtime);
    settle(&mut runtime);
    assert!(runtime.find("snap-shot-icon").is_some());
}

#[test]
fn a_chord_of_the_menus_is_named_for_what_it_does() {
    let rules = talia_native_client::shortcuts::defaults();
    let said = |mac: bool, keys: &str| {
        let chord: Shortcut = keys.parse().expect("a chord");
        unfit_on(mac, &chord, rules)
    };
    let taken = |name: &str| Some(format!("talia already uses this for \"{name}\"."));
    for (keys, name) in [
        ("super+comma", "Settings"),
        ("super+0", "Actual Size"),
        ("ctrl+super+f", "Toggle Full Screen"),
        ("super+h", "Hide"),
        ("super+m", "Minimize"),
        ("super+k", "Command Palette: Toggle"),
    ] {
        assert_eq!(said(true, keys), taken(name), "{keys}");
    }
    // Elsewhere there is no menu bar, and Super belongs to the desktop.
    for keys in ["super+comma", "ctrl+super+f", "super+h", "super+m"] {
        assert_eq!(said(false, keys), None, "{keys}");
    }
    // What talia's own rules hold stays held there.
    assert_eq!(said(false, "super+k"), taken("Command Palette: Toggle"));
    // talia has no Back, but a system-wide shortcut would take it from every browser.
    for (keys, name) in [
        ("super+bracketleft", "Back"),
        ("super+bracketright", "Forward"),
    ] {
        let common = format!("This shortcut is {name} in most apps.");
        for mac in [true, false] {
            assert_eq!(said(mac, keys), Some(common.clone()), "{keys}");
        }
    }
}

#[test]
fn a_mac_s_set_up_goes_on_without_the_text_once_it_is_switched_off() {
    let _turn = turn();
    privacy::set_headless_status(Permission::ScreenRecording, PermissionStatus::Granted);
    privacy::set_headless_status(Permission::Accessibility, PermissionStatus::Denied);
    let mut runtime = with(Stood {
        reads: true,
        ..mac()
    });
    page(&mut runtime);
    runtime.update(|app, _| app.open_snapshot_setup(Step::Access, false));
    settle(&mut runtime);
    assert!(runtime.find("snap-shot-continue").is_none());
    press(&mut runtime, "snap-shot-text");
    assert!(runtime.find("snap-shot-continue").is_some());
    privacy::clear_headless_state();
}

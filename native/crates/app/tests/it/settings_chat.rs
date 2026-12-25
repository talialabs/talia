//! The General and Chat settings of this device: time format, shown usage, the question before
//! archiving, image resizing, opening at the last message and tool calls in the chat.

use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};

use rune::{Env, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::{SIZE, host_with};
use talia_native_client::thread::Kind;
use talia_native_client::{Action, Store, limits, time};
use talia_native_testing::{Home, Server};

use crate::attached_words::words;
use crate::server::{now, until};
use crate::threads::{choose, right_click, wait_out_a_double_click};
use crate::window::{actions, main_of};
use crate::{FRAME, enter, scene, settle};

/// The scene `name`, keeping what is chosen in `folder`: a second one with the same folder is the
/// app started again.
fn kept(name: &str, folder: &std::path::Path) -> Runtime<App> {
    let mut runtime = scene(name);
    let store = Store::in_home(folder);
    runtime.update(|app, _| app.main_mut().expect("main").load_preferences(store));
    settle(&mut runtime);
    runtime
}

fn value(runtime: &Runtime<App>, key: &str) -> Value {
    main_of(runtime).device().value(key)
}

fn click(runtime: &mut Runtime<App>, key: &str) {
    runtime.update(|_, tx| tx.scroll_center(key.to_owned()));
    settle(runtime);
    runtime.click(key);
    settle(runtime);
}

fn said(runtime: &Runtime<App>, key: &str) -> String {
    let elements = runtime.elements();
    let element = elements.iter().find(|one| one.key.as_deref() == Some(key));
    let element = element.unwrap_or_else(|| panic!("no {key}"));
    element.label.clone().unwrap_or_default()
}

fn has_text(runtime: &Runtime<App>, words: &str) -> bool {
    let elements = runtime.elements();
    { elements.iter() }.any(|one| one.text.as_deref().is_some_and(|text| text.contains(words)))
}

#[test]
fn the_time_format_is_chosen_followed_and_kept() {
    let home = Home::new();
    let mut runtime = kept("settings-general", home.path());
    click(&mut runtime, "set-time-format-trigger");
    runtime.click("set-time-format-option-2");
    settle(&mut runtime);
    assert_eq!(value(&runtime, "timestampFormat"), "24-hour");
    assert!(!time::hour12());

    let mut runtime = kept("tools", home.path());
    assert_eq!(value(&runtime, "timestampFormat"), "24-hour");
    assert!(!time::hour12());
    assert!(!has_text(&runtime, " AM") && !has_text(&runtime, " PM"));
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        main.keep_preference("timestampFormat", "12-hour".into());
    });
    settle(&mut runtime);
    assert!(time::hour12());
}

#[test]
fn usage_is_shown_as_consumed_once_asked() {
    let home = Home::new();
    let mut runtime = kept("limits-plain", home.path());
    assert!(said(&runtime, "limit-five_hour").starts_with("Session: 62% left"));
    let mut settings = kept("settings-general", home.path());
    click(&mut settings, "set-usage-limits-show-used");
    assert_eq!(value(&settings, "usageLimitsShowUsed"), true);

    let runtime_again = kept("limits-plain", home.path());
    assert!(limits::shows_used());
    assert!(said(&runtime_again, "limit-five_hour").starts_with("Session: 38% used"));
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        main.keep_preference("usageLimitsShowUsed", false.into());
    });
    settle(&mut runtime);
    assert!(said(&runtime, "limit-five_hour").starts_with("Session: 62% left"));
}

/// The commands the app has asked for.
fn commands(runtime: &Runtime<App>) -> Vec<String> {
    let calls = actions(runtime).iter().filter_map(|action| match action {
        Action::Call { call, .. } => call.payload["type"].as_str().map(str::to_owned),
        _ => None,
    });
    calls.filter(|kind| kind != "thread.visit").collect()
}

#[test]
fn archiving_is_asked_about_when_the_setting_says_so() {
    let home = Home::new();
    let mut settings = kept("settings-general", home.path());
    click(&mut settings, "set-archive-confirmation");
    assert_eq!(value(&settings, "confirmThreadArchive"), true);

    let mut runtime = kept("tools", home.path());
    right_click(&mut runtime, "t3");
    choose(&mut runtime, "Archive");
    assert!(runtime.find("archive-thread").is_some());
    assert_eq!(commands(&runtime), Vec::<String>::new());
    wait_out_a_double_click(&mut runtime);
    click(&mut runtime, "delete-cancel");
    assert!(runtime.find("archive-thread").is_none());
    assert_eq!(commands(&runtime), Vec::<String>::new());

    right_click(&mut runtime, "t3");
    choose(&mut runtime, "Archive");
    wait_out_a_double_click(&mut runtime);
    click(&mut runtime, "delete-confirm");
    assert_eq!(commands(&runtime), ["thread.archive"]);
}

#[test]
fn archiving_goes_at_once_while_the_setting_is_off() {
    let mut runtime = scene("tools");
    right_click(&mut runtime, "t3");
    choose(&mut runtime, "Archive");
    assert!(runtime.find("archive-thread").is_none());
    assert_eq!(commands(&runtime), ["thread.archive"]);
}

#[test]
fn a_real_server_archives_after_the_question_and_the_setting_is_kept() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let (server, link) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        server.create_thread(&session, "one", "First thread").await;
        let link = server.new_pairing_url(&session).await;
        (server, link)
    });
    let folder = home.path().join("home");
    Store::in_home(&folder)
        .change_device("confirmThreadArchive", |_| json!(true))
        .expect("kept");
    let host = host_with(Store::in_home(&folder), now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(&mut runtime, "the thread", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.view.shell.thread("one").is_some())
    });
    right_click(&mut runtime, "one");
    choose(&mut runtime, "Archive");
    assert!(runtime.find("archive-thread").is_some());
    wait_out_a_double_click(&mut runtime);
    runtime.click("delete-confirm");
    until(&mut runtime, "the thread gone", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.view.shell.thread("one").is_none())
    });
    drop(runtime);
    let kept = Store::in_home(&folder).device();
    assert!(kept.on("confirmThreadArchive"));
    tokio.block_on(server.kill());
}

/// The row of the item is in the conversation, by itself or among the steps of a group.
fn has_row(runtime: &Runtime<App>, item: &str) -> bool {
    let part = format!("/{item}/");
    let elements = runtime.elements();
    { elements.iter() }.any(|one| {
        { one.path.split_once("timeline/rows/") }
            .is_some_and(|(_, rest)| format!("/{rest}").contains(&part))
    })
}

#[test]
fn tool_calls_are_hidden_once_asked_and_stay_hidden() {
    let home = Home::new();
    let runtime = kept("tools", home.path());
    assert!(has_row(&runtime, "search") && has_row(&runtime, "read"));

    let mut settings = kept("settings-chat", home.path());
    click(&mut settings, "set-tool-call-visibility-trigger");
    settings.click("set-tool-call-visibility-option-2");
    settle(&mut settings);
    assert_eq!(value(&settings, "toolCallVisibility"), "hideAll");

    let runtime = kept("tools", home.path());
    assert!(!has_row(&runtime, "search") && !has_row(&runtime, "read"));
}

/// A picture of 3000 by 1500 pixels in `folder`.
pub(crate) fn large_picture(folder: &std::path::Path) -> std::path::PathBuf {
    let file = folder.join("chart.png");
    let rgba = vec![200; 3000 * 1500 * 4];
    let bytes = rune::image::encode_png_rgba8(3000, 1500, &rgba).expect("a PNG");
    std::fs::write(&file, bytes).expect("a file");
    file
}

/// The names of the pictures of the message and their size in pixels.
fn attached(runtime: &mut Runtime<App>, file: &std::path::Path) -> Vec<[u32; 2]> {
    let main = runtime.state.main_mut().expect("main");
    main.attach_files(&[file.to_owned()]);
    settle(runtime);
    let pictures = main_of(runtime).pictures().iter();
    pictures
        .map(|picture| {
            let limits = rune::image::ImageLimits::default();
            let info = rune::image::probe_raster(&picture.bytes, limits).expect("a picture");
            info.encoded_size
        })
        .collect()
}

#[test]
fn a_large_picture_is_brought_down_until_the_setting_says_no() {
    let home = Home::new();
    let file = large_picture(home.path());

    let mut runtime = kept("tools", home.path());
    assert_eq!(attached(&mut runtime, &file), [[2000, 1000]]);

    let mut settings = kept("settings-chat", home.path());
    click(&mut settings, "set-resize-image-attachments");
    assert_eq!(value(&settings, "resizeImageAttachments"), false);

    let mut runtime = kept("tools", home.path());
    assert_eq!(attached(&mut runtime, &file), [[3000, 1500]]);
}

/// Opens the thread of the long scene again, its last answer far longer than the window, and
/// says whether the last message of the user is in sight.
fn last_message_in_sight(runtime: &mut Runtime<App>) -> bool {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        let mut view = main.view.clone();
        let thread = view.thread.as_mut().expect("a thread");
        let thread = Arc::make_mut(thread);
        let mut items = thread.items.to_vec();
        if let Some(last) = items.last_mut()
            && let Kind::Assistant { text, .. } = &mut Arc::make_mut(last).kind
        {
            *text = "The lamp turns once.\n\n".repeat(80);
        }
        thread.items = items.into();
        main.open_thread("elsewhere");
        main.show_at_once(view);
    });
    settle(runtime);
    let id = main_of(runtime)
        .view
        .thread
        .as_ref()
        .expect("a thread")
        .id
        .clone();
    runtime.update(|app, _| app.main_mut().expect("main").open_thread(&id));
    settle(runtime);
    has_text(runtime, "Question 402 about")
}

#[test]
fn a_thread_opens_at_the_last_message_once_asked() {
    let home = Home::new();
    let mut runtime = kept("long", home.path());
    assert!(!last_message_in_sight(&mut runtime));

    let mut settings = kept("settings-chat", home.path());
    click(&mut settings, "set-open-threads-at-last-user-message");
    assert_eq!(value(&settings, "openThreadsAtLastUserMessage"), true);

    let mut runtime = kept("long", home.path());
    assert!(last_message_in_sight(&mut runtime));
}

/// Attaches a large picture as a window does: made ready beside it.
pub(crate) fn attach_beside(runtime: &mut Runtime<App>, file: &std::path::Path) {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        main.set_picture_waker(Some(Arc::new(|| {})));
        main.attach_files(&[file.to_owned()]);
    });
}

/// Holds the making of pictures beside the window until what is returned is dropped, so that a
/// test can look at what is shown while one is on its way. Before the first picture.
#[must_use]
pub(crate) fn hold_pictures(runtime: &mut Runtime<App>) -> Sender<()> {
    let (open, opened) = channel::<()>();
    let opened = Mutex::new(opened);
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("main");
        main.set_picture_gate(Arc::new(move || {
            // Nothing is ever sent: this returns once the other end is gone.
            let _ = opened.lock().expect("the gate").recv();
        }));
    });
    open
}

/// Polls, as a woken window does, until no picture of the thread is on its way.
pub(crate) fn wait_for_pictures(runtime: &mut Runtime<App>, thread: &str) {
    let start = std::time::Instant::now();
    while main_of(runtime).pictures_coming(thread) > 0 {
        assert!(start.elapsed().as_secs() < 120, "the picture did not come");
        std::thread::sleep(std::time::Duration::from_millis(5));
        runtime.update(|app, tx| {
            talia_native::app::poll(app, 0.0, tx);
        });
    }
    settle(runtime);
}

#[test]
fn a_message_waits_for_its_picture_which_goes_to_its_own_thread() {
    let home = Home::new();
    let file = large_picture(home.path());
    let mut runtime = scene("tools");
    let thread = main_of(&runtime).thread_id().expect("open").to_owned();
    let gate = hold_pictures(&mut runtime);
    attach_beside(&mut runtime, &file);
    assert_eq!(main_of(&runtime).pictures_coming(&thread), 1);
    assert!(main_of(&runtime).pictures().is_empty());
    runtime.click("message");
    enter(&mut runtime, "The chart.");
    runtime.click("send");
    assert_eq!(commands(&runtime), Vec::<String>::new());
    assert!(main_of(&runtime).sending_is_held());
    drop(gate);
    wait_for_pictures(&mut runtime, &thread);
    let sent = actions(&runtime).iter().find_map(|action| match action {
        Action::Send { thread, message } => Some((thread.clone(), message.pictures.len())),
        _ => None,
    });
    assert_eq!(sent, Some((thread, 1)));
}

#[test]
fn a_picture_added_after_the_press_does_not_leave_unseen() {
    let home = Home::new();
    let file = large_picture(home.path());
    let mut runtime = scene("tools");
    let thread = main_of(&runtime).thread_id().expect("open").to_owned();
    let gate = hold_pictures(&mut runtime);
    attach_beside(&mut runtime, &file);
    runtime.click("message");
    enter(&mut runtime, "The chart.");
    runtime.click("send");
    assert!(main_of(&runtime).sending_is_held());
    attach_beside(&mut runtime, &file);
    drop(gate);
    wait_for_pictures(&mut runtime, &thread);
    assert!(!main_of(&runtime).sending_is_held());
    let sent = actions(&runtime)
        .iter()
        .any(|action| matches!(action, Action::Send { .. }));
    assert!(!sent, "nothing went");
    assert_eq!(main_of(&runtime).pictures().len(), 2);
    // The second was put behind the words, and so has its chip there.
    assert_eq!(words(&runtime), "The chart. <chart.png> ");
}

#[test]
fn a_picture_arrives_in_its_thread_after_another_was_opened() {
    let home = Home::new();
    let file = large_picture(home.path());
    let mut runtime = scene("tools");
    let thread = main_of(&runtime).thread_id().expect("open").to_owned();
    let gate = hold_pictures(&mut runtime);
    attach_beside(&mut runtime, &file);
    runtime.update(|app, _| app.main_mut().expect("main").open_thread("elsewhere"));
    drop(gate);
    wait_for_pictures(&mut runtime, &thread);
    assert!(main_of(&runtime).pictures().is_empty());
    assert_eq!(main_of(&runtime).pictures_for(&thread).len(), 1);
}

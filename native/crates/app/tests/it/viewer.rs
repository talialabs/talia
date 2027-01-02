//! Looking closely at pictures: those of a thread over the window, and those an answer names.

use std::sync::Arc;

use rune::{Key, KeyEvent, Runtime};
use talia_native::app::pages::Page;
use talia_native::app::settings::Page as SettingsPage;
use talia_native::app::viewer::Origin;
use talia_native::app::{App, Main};
use talia_native::menu;
use talia_native::scenes::NOW;
use talia_native::viewer_scenes::{serve, serve_at};
use talia_native_client::report_box::WRITING;
use talia_native_client::send::Picture;
use talia_native_client::thread::{Item, Kind, Status, ToolKind};
use talia_native_client::{Action, Beside, Event, Refusal, shortcuts};

use crate::window::{actions, image, main_of};
use crate::{FRAME, scene, settle};

fn click(runtime: &mut Runtime<App>, key: &str) {
    assert!(runtime.find(key).is_some(), "no {key}");
    runtime.click(key);
    settle(runtime);
}

fn main_mut(runtime: &mut Runtime<App>, act: impl FnOnce(&mut Main)) {
    act(runtime.state.main_mut().expect("the main screen"));
    settle(runtime);
}

fn says(runtime: &Runtime<App>, label: &str) -> bool {
    let elements = runtime.elements();
    { elements.iter() }.any(|one| {
        one.label.as_deref() == Some(label) || one.accessible_name.as_deref() == Some(label)
    })
}

fn at(runtime: &Runtime<App>) -> usize {
    main_of(runtime).viewer().expect("a viewer").at
}

/// Waits for a picture to be named. It is decoded on a thread of its own, which in a scene wakes
/// nothing: on a busy machine it comes after the window is at rest.
fn pictured(runtime: &mut Runtime<App>, label: &str) {
    let start = std::time::Instant::now();
    while !says(runtime, label) {
        assert!(start.elapsed().as_secs() < 20, "no {label}");
        std::thread::yield_now();
        runtime.update(|_, _| ());
        settle(runtime);
    }
}

/// The same for the picture the viewer shows, by its size.
pub(crate) fn opened(runtime: &mut Runtime<App>, size: (u32, u32)) {
    let start = std::time::Instant::now();
    let here = |runtime: &Runtime<App>| {
        let tile = main_of(runtime).viewer().expect("a viewer").tile();
        let full = tile.full.as_ref().map(|full| full.shown.natural);
        full.map(|(wide, high)| (wide.round(), high.round()))
    };
    #[expect(clippy::cast_precision_loss, reason = "small pictures")]
    let size = (size.0 as f32, size.1 as f32);
    while here(runtime) != Some(size) {
        assert!(start.elapsed().as_secs() < 20, "no picture of {size:?}");
        std::thread::yield_now();
        runtime.update(|_, _| ());
        settle(runtime);
    }
}

#[test]
fn a_threads_pictures_are_gone_through_and_the_viewer_closes_on_escape() {
    let mut runtime = scene("viewer");
    let gallery = main_of(&runtime).gallery();
    // The tool's two, then the answer's two pictures; the video is none.
    let names: Vec<&str> = gallery.iter().map(|one| one.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "screenshot image 1",
            "screenshot image 2",
            "The two curves",
            "The harbour"
        ]
    );
    assert_eq!(at(&runtime), 2);
    assert!(says(&runtime, "The two curves (3/4)"));
    assert!(says(&runtime, "Next media"));

    runtime.key(KeyEvent::from(Key::Right));
    main_mut(&mut runtime, serve);
    assert_eq!(at(&runtime), 3);
    // Around the end to the first.
    runtime.key(KeyEvent::from(Key::Right));
    main_mut(&mut runtime, serve);
    assert_eq!(at(&runtime), 0);
    runtime.key(KeyEvent::from(Key::Left));
    main_mut(&mut runtime, serve);
    assert_eq!(at(&runtime), 3);
    click(&mut runtime, "picture-after");
    assert_eq!(at(&runtime), 0);
    click(&mut runtime, "picture-before");
    assert_eq!(at(&runtime), 3);

    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert!(runtime.find("preview").is_none());
}

#[test]
fn a_picture_of_an_answer_is_added_to_the_message() {
    let mut runtime = scene("viewer");
    assert!(main_of(&runtime).pictures().is_empty());
    click(&mut runtime, "add-to-chat");
    let pictures = main_of(&runtime).pictures();
    assert_eq!(pictures.len(), 1);
    assert_eq!(pictures[0].name, "curves.png");
    // Saved where the dialog says.
    let (name, _) = main_of(&runtime).saved_picture().expect("a picture");
    assert_eq!(name, "curves.png");
    let folder = tempfile::tempdir().expect("a folder");
    let path = folder.path().join("curves.png");
    main_mut(&mut runtime, |main| {
        let (_, bytes) = main.saved_picture().expect("a picture");
        main.save_picture_to(&path, bytes);
    });
    assert!(actions(&runtime).iter().any(|action| matches!(
        action,
        Action::Save { name, .. } if name == "curves.png"
    )));

    // The one of the message being written opens among its own.
    click(&mut runtime, "close-preview");
    click(&mut runtime, "open-picture");
    main_mut(&mut runtime, serve);
    let viewer = main_of(&runtime).viewer().expect("a viewer");
    assert!(viewer.draft());
    assert_eq!(viewer.entries.len(), 1);
    assert!(runtime.find("add-to-chat").is_none());
}

#[test]
fn a_picture_that_cannot_be_got_says_so_and_a_blocked_one_is_never_asked_for() {
    let mut runtime = scene("answer-pictures");
    let asked = |runtime: &Runtime<App>| {
        { actions(runtime).iter() }
            .filter(|action| matches!(action, Action::Call { call, .. } if call.method == "assets.createUrl"))
            .count()
    };
    let before = asked(&runtime);
    main_mut(&mut runtime, |main| main.want_answer_media("said"));
    // Nothing is asked for twice.
    assert_eq!(asked(&runtime), before);
    main_mut(&mut runtime, |main| {
        main.open_picture(&Origin::Named {
            item: "said".to_owned(),
            source: "~/secret.png".to_owned(),
        });
    });
    assert!(main_of(&runtime).viewer().is_none());
}

#[test]
fn the_pictures_of_a_tools_open_row_open_large() {
    let mut runtime = scene("tool-pictures");
    let second = image(&runtime, 1);
    click(&mut runtime, &second);
    main_mut(&mut runtime, serve);
    let viewer = main_of(&runtime).viewer().expect("a viewer");
    assert_eq!(viewer.at, 1);
    assert_eq!(viewer.entry().name, "screenshot image 2");
}

#[test]
fn a_picture_of_the_message_is_drawn_on_and_takes_its_place() {
    let mut runtime = scene("drawing");
    let marks = |runtime: &Runtime<App>| {
        let drawing = main_of(runtime).drawing().expect("a drawing");
        drawing.marks.len()
    };
    let before = main_of(&runtime).pictures()[0].clone();
    assert_eq!(marks(&runtime), 3);
    click(&mut runtime, "undo-drawing");
    assert_eq!(marks(&runtime), 2);
    click(&mut runtime, "tool-erase");
    main_mut(&mut runtime, |main| {
        let theme = [0x25, 0x63, 0xeb];
        main.draw_pointer(rune::Phase::Down, [160.0, 80.0], 1.0, theme);
    });
    assert_eq!(marks(&runtime), 1);
    // Looking elsewhere would lose it.
    main_mut(&mut runtime, |main| main.step_picture(1));
    assert!(main_of(&runtime).drawing().is_some());

    runtime.key(KeyEvent::from(Key::Text("d".to_owned())));
    settle(&mut runtime);
    let drawing = main_of(&runtime).drawing().expect("a drawing");
    assert_eq!(drawing.tool, talia_native::draw::Tool::Draw);
    // A stroke of the pointer itself, and Return is Done: the press put the focus there.
    click(&mut runtime, "tool-draw");
    let (x, y) = runtime.find("drawing-surface").expect("the picture");
    runtime.pointer_down(x, y);
    runtime.pointer_move(x + 40.0, y + 20.0);
    runtime.pointer_up(x + 40.0, y + 20.0);
    settle(&mut runtime);
    assert_eq!(marks(&runtime), 2);
    let focused = { runtime.elements().into_iter() }.find(|one| one.focused);
    let focused = focused.and_then(|one| one.accessible_name);
    assert_eq!(focused.as_deref(), Some("Done"));
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    main_mut(&mut runtime, serve);
    assert!(main_of(&runtime).drawing().is_none());
    let after = &main_of(&runtime).pictures()[0];
    assert_eq!(main_of(&runtime).pictures().len(), 1);
    assert_eq!(after.name, "harbour.png");
    assert_ne!(after.bytes, before.bytes);
}

/// The same picture, not only an equal one, stands in two messages, as a copied chip has it.
#[test]
fn done_changes_only_the_message_the_picture_was_opened_in() {
    let report = talia_native_client::report_box::WRITING;
    for (first, second) in [("t1", "t3"), ("t3", "t1"), ("t1", report), (report, "t1")] {
        let mut runtime = scene("answer-pictures");
        let png = rune::image::encode_png_rgba8(200, 100, &vec![128; 80_000]).expect("a PNG");
        let picture = Picture::new("own.png", png).expect("a picture");
        let plain = Arc::clone(&picture.bytes);
        main_mut(&mut runtime, |main| {
            for message in [first, second] {
                main.attach_to(message, picture.clone());
                // What is attached has bytes of its own: here both are the same.
                let own = Arc::clone(&main.pictures_for(message)[0].bytes);
                assert!(main.replace_picture(message, &own, picture.clone()));
            }
            main.open_draft_picture(second, 0);
            serve(main);
            let theme = [0x25, 0x63, 0xeb];
            main.start_drawing();
            main.draw_pointer(rune::Phase::Down, [10.0, 10.0], 1.0, theme);
            main.draw_pointer(rune::Phase::Move, [30.0, 20.0], 1.0, theme);
            main.draw_pointer(rune::Phase::Up, [40.0, 40.0], 1.0, theme);
            main.finish_drawing();
        });
        let main = main_of(&runtime);
        assert!(main.drawing().is_none(), "{second}");
        let [of_first] = main.pictures_for(first) else {
            panic!("one picture in {first}");
        };
        let [of_second] = main.pictures_for(second) else {
            panic!("one picture in {second}");
        };
        assert!(Arc::ptr_eq(&of_first.bytes, &plain), "{first} was changed");
        assert_ne!(of_second.bytes, plain, "{second} has no drawing");
    }
}

/// Neither is another message changed when the picture is gone from the one it was opened in.
#[test]
fn a_drawing_whose_picture_is_gone_changes_no_other_message() {
    let mut runtime = scene("drawing");
    let picture = main_of(&runtime).pictures()[0].clone();
    main_mut(&mut runtime, |main| {
        main.attach_to("t3", picture.clone());
        let own = Arc::clone(&main.pictures_for("t3")[0].bytes);
        assert!(main.replace_picture("t3", &own, picture.clone()));
        main.detach("t1", 0);
        main.finish_drawing();
    });
    let main = main_of(&runtime);
    assert!(Arc::ptr_eq(
        &main.pictures_for("t3")[0].bytes,
        &picture.bytes
    ));
    assert!(main.pictures_for("t1").is_empty());
    assert_eq!(main.drawing().expect("the drawing").marks.len(), 3);
}

#[test]
fn escape_leaves_the_drawing_first_and_the_viewer_after_it() {
    let mut runtime = scene("drawing");
    let before = main_of(&runtime).pictures()[0].clone();
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert!(main_of(&runtime).drawing().is_none());
    assert!(main_of(&runtime).viewer().is_some());
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert!(main_of(&runtime).viewer().is_none());
    assert_eq!(main_of(&runtime).pictures()[0].bytes, before.bytes);
}

/// "Settings…" in the menu bar, which has the key ⌘, too: the window itself knows no such key.
pub(crate) fn settings_by_menu(runtime: &mut Runtime<App>) {
    let items = menu::items(true, false, shortcuts::defaults());
    let item = items.iter().find(|item| item.title() == "Settings…");
    let item = item.expect("the entry");
    runtime.update(|app, tx| assert!(item.invoke(app, tx)));
    settle(runtime);
    assert!(main_of(runtime).settings_page().is_some());
}

#[test]
fn the_viewer_goes_when_something_else_comes_in_its_place() {
    type Way = (&'static str, fn(&mut Runtime<App>));
    let ways: [Way; 4] = [
        ("the menu bar and its key", settings_by_menu),
        ("the usage", |runtime| {
            main_mut(runtime, |main| main.open_usage(NOW));
        }),
        ("a page", |runtime| {
            main_mut(runtime, |main| main.open_page(Page::Issues));
        }),
        ("a notice of another thread", |runtime| {
            let open = main_of(runtime).thread_id().map(str::to_owned);
            let threads = main_of(runtime).view.shell.threads.iter();
            let other = { threads.map(|one| one.id.clone()) }.find(|id| Some(id) != open.as_ref());
            let other = other.expect("another thread");
            main_mut(runtime, |main| main.open_thread(&other));
        }),
    ];
    for (way, go) in ways {
        let mut runtime = scene("viewer");
        assert!(runtime.find("preview").is_some());
        go(&mut runtime);
        assert!(runtime.find("preview").is_none(), "{way}");
        assert!(main_of(&runtime).viewer().is_none(), "{way}");
    }
}

pub(crate) const DIAGRAM: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="10" height="10" fill="#0a0"/></svg>"##;

/// The report box is open with a picture, over the thread or over what covers it.
fn enlarge_of_report(runtime: &mut Runtime<App>) {
    main_mut(runtime, |main| {
        main.open_draft_picture(WRITING, 0);
        serve(main);
    });
}

#[test]
fn a_picture_of_a_report_opens_over_the_settings_too() {
    let mut runtime = scene("report-writing");
    settings_by_menu(&mut runtime);
    enlarge_of_report(&mut runtime);
    assert!(runtime.find("preview").is_some());
    main_mut(&mut runtime, Main::close_settings);
    assert!(runtime.find("preview").is_none());
}

#[test]
fn the_viewer_goes_when_another_pane_gets_the_keyboard() {
    let mut runtime = scene("beside-streaming");
    let front = main_of(&runtime).keyboard_pane();
    main_mut(&mut runtime, |main| {
        main.open_diagram("graph TD", DIAGRAM, (10, 10));
    });
    assert!(runtime.find("preview").is_some());
    let other = { main_of(&runtime).panes().into_iter() }.find(|id| *id != front);
    let other = other.expect("another pane");
    let thread = main_of(&runtime).with_pane(other, |main| main.thread_id().map(str::to_owned));
    let thread = thread.flatten().expect("its thread");
    main_mut(&mut runtime, |main| main.open_thread(&thread));
    assert_eq!(main_of(&runtime).keyboard_pane(), other);
    assert!(runtime.find("preview").is_none());
    assert!(main_of(&runtime).viewer().is_none());
}

#[test]
fn no_dialog_of_a_thread_or_a_page_lies_over_the_settings() {
    let dialogs = [
        ("publish", "publish-dialog"),
        ("issue-picker", "issue-link-picker"),
        ("link-pull", "link-pull-dialog"),
        ("start-checkout", "pull-dialog"),
        ("plan-save", "plan-save-dialog"),
        ("file-picker", "file-picker"),
    ];
    for (name, dialog) in dialogs {
        let mut runtime = scene(name);
        assert!(runtime.find(dialog).is_some(), "{name}");
        if name == "file-picker" {
            // It lies over the palette's place, so it holds "Settings…" back. "Check for Updates…"
            // is not held back, and does this.
            main_mut(&mut runtime, |main| main.open_settings(SettingsPage::About));
        } else {
            settings_by_menu(&mut runtime);
        }
        assert!(runtime.find(dialog).is_none(), "{name}");
        main_mut(&mut runtime, Main::close_settings);
        assert!(runtime.find(dialog).is_some(), "{name}");
        main_mut(&mut runtime, |main| main.open_usage(NOW));
        assert!(runtime.find(dialog).is_none(), "{name}");
    }
}

/// Closing it would lose the drawing without a question.
#[test]
fn a_drawing_that_is_not_saved_stays_when_the_settings_open() {
    let mut runtime = scene("drawing");
    settings_by_menu(&mut runtime);
    assert!(runtime.find("preview").is_some());
    main_mut(&mut runtime, Main::close_settings);
    let drawing = main_of(&runtime).drawing().expect("the drawing");
    assert_eq!(drawing.marks.len(), 3);
}

/// The path or thread of everything whose address was asked for.
fn asked_for(runtime: &Runtime<App>, field: &str) -> Vec<String> {
    let calls = actions(runtime).iter().filter_map(|action| match action {
        Action::Call { call, .. } if call.method == "assets.createUrl" => {
            call.payload["resource"][field].as_str().map(str::to_owned)
        }
        _ => None,
    });
    calls.collect()
}

fn times(runtime: &Runtime<App>, name: &str) -> usize {
    let paths = asked_for(runtime, "path");
    paths.iter().filter(|path| path.ends_with(name)).count()
}

fn fetched(runtime: &Runtime<App>) -> usize {
    let actions = actions(runtime).iter();
    actions
        .filter(|action| matches!(action, Action::Fetch { .. }))
        .count()
}

/// Another step of the turn ended: a search that looked at `path`, which writes nothing, or else
/// a command.
fn stepped(main: &mut Main, id: &str, path: Option<&str>) {
    let mut view = main.view.clone();
    let mut thread = (**view.thread.as_ref().expect("a thread")).clone();
    let mut items = thread.items.to_vec();
    let step = items.iter().find(|item| matches!(item.kind, Kind::Tool(_)));
    let mut step: Item = (**step.expect("a step")).clone();
    step.id = id.to_owned();
    step.status = Status::Done;
    if let Kind::Tool(tool) = &mut step.kind {
        tool.kind = if path.is_some() {
            ToolKind::Search
        } else {
            ToolKind::Command
        };
        tool.viewed = path.map(str::to_owned);
        tool.pictures = 0;
    }
    items.push(Arc::new(step));
    thread.items = items.into();
    view.thread = Some(Arc::new(thread));
    main.show_at_once(view);
}

#[test]
fn the_pictures_a_line_of_steps_looked_at_stand_under_it() {
    let mut runtime = scene("viewed-strip");
    pictured(&mut runtime, "Preview before.png");
    pictured(&mut runtime, "Preview curves.png");
    // The one a step under way is opening has a place and is not asked for.
    let coming = image(&runtime, 2);
    assert!(runtime.find(&coming).is_some());
    assert!(!says(&runtime, "Preview next.png"));
    assert_eq!(times(&runtime, "curves.png"), 1);
    assert_eq!(times(&runtime, "next.png"), 0);
    let second = image(&runtime, 1);
    click(&mut runtime, &second);
    main_mut(&mut runtime, serve);
    let viewer = main_of(&runtime).viewer().expect("a viewer");
    let names: Vec<&str> = { viewer.entries.iter() }
        .map(|one| one.name.as_str())
        .collect();
    assert_eq!((names, viewer.at), (vec!["before.png", "curves.png"], 1));
}

#[test]
fn a_picture_a_step_looked_at_waits_in_the_room_it_will_have() {
    let mut runtime = scene("viewed-strip");
    let room = |runtime: &Runtime<App>, at: usize| {
        let path = image(runtime, at);
        let elements = runtime.elements();
        let found = { elements.iter() }.find(|one| one.path == path);
        let [_, _, wide, high] = found.expect("the image").rect;
        (wide.round(), high.round())
    };
    // Nobody knows the size of this one: 16:9.
    let (wide, high) = room(&runtime, 2);
    assert!((wide - 280.0).abs() < 1.0 && (high - 157.5).abs() < 1.0);
    // This one is a square, which is known once it was decoded.
    let start = std::time::Instant::now();
    while room(&runtime, 0) != (160.0, 160.0) {
        assert!(start.elapsed().as_secs() < 20, "never there");
        std::thread::yield_now();
        main_mut(&mut runtime, |_| ());
    }
    let answered = actions(&runtime).len();
    go_and_come_back(&mut runtime);
    // It is not to be had now, so this is what is kept of its size.
    main_mut(&mut runtime, |main| refuse(main, answered));
    assert_eq!(room(&runtime, 0), (160.0, 160.0));
}

#[test]
fn a_side_chats_pictures_are_its_own() {
    let mut runtime = scene("side-pictures");
    main_mut(&mut runtime, serve);
    let threads = asked_for(&runtime, "threadId");
    assert!(!threads.is_empty() && threads.iter().all(|one| one == "aside"));
    pictured(&mut runtime, "Preview The two curves");
    runtime.click_by_role("button", "Preview The two curves");
    settle(&mut runtime);
    main_mut(&mut runtime, serve);
    let viewer = main_of(&runtime).viewer().expect("a viewer");
    let names: Vec<&str> = { viewer.entries.iter() }
        .map(|one| one.name.as_str())
        .collect();
    assert_eq!(
        (names, viewer.at),
        (vec!["before.png", "The two curves"], 1)
    );
}

/// The same for a picture in an answer as for a sent one: no box goes on fading under it.
#[test]
fn an_answers_picture_takes_the_place_of_its_box_at_once() {
    let (label, waits) = ("Preview The quay", "Loading image");
    let mut runtime = scene("answer-pictures");
    // An answer whose pictures were asked for, and are not here yet.
    show_sized(&mut runtime);
    let drawn = |runtime: &Runtime<App>| {
        { runtime.elements().into_iter() }
            .map(|one| (one.label.or(one.accessible_name), one.opacity, one.exiting))
            .filter_map(|(name, seen, goes)| Some((name?, seen, goes)))
            .filter(|(name, ..)| name == label || name == waits)
            .collect::<Vec<_>>()
    };
    let before = drawn(&runtime);
    assert!(before.iter().any(|(name, ..)| name == waits), "{before:?}");
    assert!(!before.iter().any(|(name, ..)| name == label), "{before:?}");
    serve(runtime.state.main_mut().expect("the main screen"));
    // It is read on a thread of its own, so each of these frames may be the one that has it.
    let start = std::time::Instant::now();
    loop {
        assert!(start.elapsed().as_secs() < 20, "no picture");
        std::thread::yield_now();
        runtime.update(|_, tx| tx.animated());
        runtime.frame(FRAME);
        let now = drawn(&runtime);
        let whole = |(_, seen, goes): &(_, f32, bool)| *seen > 0.999 && !goes;
        assert!(now.iter().all(whole), "{now:?}");
        if now.iter().any(|(name, ..)| name == label) {
            return;
        }
    }
}

#[test]
fn a_rewritten_file_is_asked_for_again_and_got_only_if_it_changed() {
    let mut runtime = scene("answer-pictures");
    assert_eq!(times(&runtime, "curves.png"), 1);
    let before = fetched(&runtime);
    main_mut(&mut runtime, |main| {
        stepped(main, "wrote", None);
        serve(main);
    });
    assert_eq!(times(&runtime, "curves.png"), 2);
    assert_eq!(fetched(&runtime), before);
    main_mut(&mut runtime, |main| {
        stepped(main, "wrote-again", None);
        serve_at(main, "second");
    });
    assert_eq!(times(&runtime, "curves.png"), 3);
    assert_eq!(fetched(&runtime), before + 1);
    pictured(&mut runtime, "Preview The two curves");
}

/// Another thread is open for a moment, and then the one from before again.
pub(crate) fn go_and_come_back(runtime: &mut Runtime<App>) {
    let there = main_of(runtime).view.clone();
    let mut view = there.clone();
    let mut other = (**view.thread.as_ref().expect("a thread")).clone();
    let home = other.id.clone();
    let next = if home == "t3" { "t4" } else { "t3" };
    other.id = next.to_owned();
    other.items = Vec::new().into();
    view.thread = Some(Arc::new(other));
    main_mut(runtime, |main| {
        main.open_thread(next);
        main.show_at_once(view);
    });
    main_mut(runtime, |main| {
        main.open_thread(&home);
        main.show_at_once(there);
    });
}

/// How far each of these words stands under the first of them.
fn stand(runtime: &Runtime<App>, words: &[&str]) -> Vec<f32> {
    let elements = runtime.elements();
    let top = |words: &&str| {
        let is_it = |text: &str| text.contains(*words);
        let found = { elements.iter() }.find(|one| one.text.as_deref().is_some_and(is_it));
        found.unwrap_or_else(|| panic!("no {words}")).rect[1]
    };
    let tops: Vec<f32> = words.iter().map(top).collect();
    tops.iter().map(|one| one - tops[0]).collect()
}

fn same(now: &[f32], before: &[f32]) {
    let near = { now.iter().zip(before) }.all(|(a, b)| (a - b).abs() < 1.0);
    assert!(near, "{before:?} became {now:?}");
}

/// A picture whose size came with the answer: alone, in a table's cell and among words.
const SIZED: &str = "The quay:\n\n![The quay](charts/quay.png)\n\nAfter it.\n\n\
| Page |\n|---|\n| ![The wharf](charts/wharf.png) |\n\nAfter the table.\n\n\
- the lamp ![The lamp](signs/lamp.png) is lit\n\nAt the end.";

/// The last answer names three pictures that nothing has come of yet.
fn show_sized(runtime: &mut Runtime<App>) {
    main_mut(runtime, |main| {
        let mut view = main.view.clone();
        let mut thread = (**view.thread.as_ref().expect("a thread")).clone();
        let mut items = thread.items.to_vec();
        let last = Arc::make_mut(items.last_mut().expect("an answer"));
        last.id = "sized".to_owned();
        last.kind = Kind::Assistant {
            text: SIZED.to_owned(),
            streaming: false,
        };
        thread.items = items.into();
        let sizes = [
            ("charts/quay.png", (320, 320)),
            ("charts/wharf.png", (320, 320)),
            ("signs/lamp.png", (16, 16)),
        ];
        let sizes = sizes.map(|(name, size)| (name.to_owned(), size));
        let sizes = Arc::new(sizes.into_iter().collect());
        thread.sizes = Arc::new([("sized".to_owned(), sizes)].into_iter().collect());
        view.thread = Some(Arc::new(thread));
        main.show_at_once(view);
    });
}

#[test]
fn a_picture_that_comes_while_a_new_thread_is_written_is_there_afterwards() {
    let mut runtime = scene("answer-pictures");
    show_sized(&mut runtime);
    assert_eq!(times(&runtime, "quay.png"), 1);
    let there = main_of(&runtime).view.clone();
    let home = there.thread.as_ref().expect("a thread").id.clone();
    main_mut(&mut runtime, Main::new_thread);
    assert!(main_of(&runtime).new_draft().is_some());
    main_mut(&mut runtime, serve);
    main_mut(&mut runtime, |main| {
        main.open_thread(&home);
        main.show_at_once(there);
    });
    pictured(&mut runtime, "Preview The quay");
}

#[test]
fn a_picture_asked_for_in_a_thread_that_was_loaded_ahead_is_shown() {
    let mut runtime = scene("answer-pictures");
    let there = main_of(&runtime).view.clone();
    let mut next = (**there.thread.as_ref().expect("a thread")).clone();
    let id = if next.id == "t3" { "t4" } else { "t3" };
    next.id = id.to_owned();
    let next = Arc::new(next);
    let one = Beside {
        thread: next.clone(),
        changes: None,
        no_repository: false,
        details: Arc::default(),
    };
    main_mut(&mut runtime, |main| {
        let mut view = there.clone();
        view.beside = Arc::new([(id.to_owned(), one)].into());
        main.show_at_once(view);
    });
    let before = fetched(&runtime);
    main_mut(&mut runtime, |main| main.open_thread(id));
    // It is on the screen, and its picture on the web on its way, before the server's next word.
    assert!(fetched(&runtime) > before);
    main_mut(&mut runtime, |main| {
        let mut view = there;
        view.thread = Some(next);
        main.show_at_once(view);
    });
    main_mut(&mut runtime, serve);
    pictured(&mut runtime, "Preview The harbour");
}

#[test]
fn nothing_moves_when_a_picture_comes_whose_size_the_server_said() {
    let mut runtime = scene("answer-pictures");
    show_sized(&mut runtime);
    let words = ["The quay:", "After it.", "After the table.", "At the end."];
    let before = stand(&runtime, &words);
    assert!(before[1] > 320.0, "{before:?}");
    main_mut(&mut runtime, serve);
    for name in ["The quay", "The wharf", "The lamp"] {
        pictured(&mut runtime, &format!("Preview {name}"));
        same(&stand(&runtime, &words), &before);
    }
}

#[test]
fn a_picture_that_was_shown_has_its_room_when_its_thread_is_opened_again() {
    let mut runtime = scene("answer-pictures");
    pictured(&mut runtime, "Preview The two curves");
    pictured(&mut runtime, "Preview The harbour");
    let words = ["I drew both curves", "The harbour, from", "And the run as"];
    let before = stand(&runtime, &words);
    go_and_come_back(&mut runtime);
    // The harbour is on the web, and nothing of it is kept.
    assert!(!says(&runtime, "Preview The harbour"));
    same(&stand(&runtime, &words), &before);
    main_mut(&mut runtime, serve);
    pictured(&mut runtime, "Preview The harbour");
    same(&stand(&runtime, &words), &before);
}

#[test]
fn a_thread_opened_again_has_its_answers_pictures_and_asks_whether_they_changed() {
    let mut runtime = scene("answer-pictures");
    pictured(&mut runtime, "Preview The two curves");
    let (asked, got) = (times(&runtime, "curves.png"), fetched(&runtime));
    go_and_come_back(&mut runtime);
    // Before the server has said anything.
    pictured(&mut runtime, "Preview The two curves");
    assert_eq!(times(&runtime, "curves.png"), asked + 1);
    main_mut(&mut runtime, serve);
    let of_the_web = fetched(&runtime) - got;
    go_and_come_back(&mut runtime);
    main_mut(&mut runtime, |main| serve_at(main, "second"));
    // Only the changed file is got now, beside what is not kept.
    assert!(fetched(&runtime) > got + 2 * of_the_web);
    pictured(&mut runtime, "Preview The two curves");
}

#[test]
fn a_picture_of_an_answer_far_from_the_window_is_not_got() {
    let mut runtime = scene("answer-pictures");
    main_mut(&mut runtime, |main| {
        let mut view = main.view.clone();
        let mut thread = (**view.thread.as_ref().expect("a thread")).clone();
        let first = |is: fn(&Kind) -> bool| {
            let found = thread.items.iter().find(|item| is(&item.kind));
            (**found.expect("one of the kind")).clone()
        };
        let asks = first(|kind| matches!(kind, Kind::User { .. }));
        let says = first(|kind| matches!(kind, Kind::Assistant { .. }));
        let turn = |at: usize| {
            let of = |item: &Item, name: &str| {
                let mut item = item.clone();
                item.id = format!("{name}-{at}");
                item.message = Some(item.id.clone());
                item.run = Some(format!("run-{at}"));
                item
            };
            let mut says = of(&says, "says");
            says.kind = Kind::Assistant {
                text: format!("Here:\n\n![Picture {at}](charts/far-{at}.png)"),
                streaming: false,
            };
            [Arc::new(of(&asks, "asks")), Arc::new(says)]
        };
        let items: Vec<_> = (0..12).flat_map(turn).collect();
        thread.items = items.into();
        view.thread = Some(Arc::new(thread));
        main.show_at_once(view);
    });
    let asked = |runtime: &Runtime<App>| -> Vec<usize> {
        let asked = (0..12).filter(|at| times(runtime, &format!("far-{at}.png")) > 0);
        asked.collect()
    };
    let seen = asked(&runtime);
    assert_eq!(seen.last(), Some(&11), "{seen:?}");
    assert!(!seen.contains(&0) && seen.len() < 5, "{seen:?}");
    // Once those are here, the next two above are got before somebody scrolls there.
    main_mut(&mut runtime, serve);
    runtime.update(|app, tx| {
        talia_native::app::poll(app, 0.0, tx);
    });
    let with_next: Vec<usize> = (seen[0] - 2..12).collect();
    assert_eq!(asked(&runtime), with_next, "{seen:?}");
    for _ in 0..40 {
        runtime.wheel(800.0, 450.0, 200.0);
        settle(&mut runtime);
    }
    for at in 0..12 {
        assert_eq!(times(&runtime, &format!("far-{at}.png")), 1, "{at}");
    }
}

/// Refuses the address of every file asked for after the first `answered` actions.
fn refuse(main: &mut Main, answered: usize) {
    let talia_native::app::Server::Scripted(actions) = &main.server else {
        return;
    };
    let numbers: Vec<_> = (actions[answered..].iter())
        .filter_map(|action| match action {
            Action::Call { number, call } if call.method == "assets.createUrl" => Some(*number),
            _ => None,
        })
        .collect();
    for number in numbers {
        let refusal = Refusal {
            tag: "AssetWorkspaceContextNotFoundError".to_owned(),
            text: "No such file.".to_owned(),
        };
        main.heard(Event::Answered {
            number,
            answer: Err(refusal),
        });
    }
}

#[test]
fn a_picture_that_failed_is_asked_for_again_when_its_row_is_new() {
    let mut runtime = scene("viewed-strip");
    let answered = actions(&runtime).len();
    main_mut(&mut runtime, |main| {
        stepped(main, "lost", Some("charts/gone.png"));
    });
    main_mut(&mut runtime, |main| refuse(main, answered));
    assert!(says(
        &runtime,
        "Couldn't load the image “gone.png”: No such file."
    ));
    // Not over and over while the row stays.
    settle(&mut runtime);
    assert_eq!(times(&runtime, "gone.png"), 1);
    main_mut(&mut runtime, |main| {
        stepped(main, "later", Some("charts/late.png"));
        serve(main);
    });
    assert_eq!(times(&runtime, "gone.png"), 2);
}

#[test]
fn a_video_of_an_answer_is_a_player_and_no_broken_picture() {
    let runtime = scene("answer-pictures");
    assert!(runtime.find("media-2").is_some(), "its player");
    assert!(!says(&runtime, "run"), "no picture stands for it");
}

#[test]
fn pictures_of_one_paragraph_stand_side_by_side_and_one_that_is_gone_is_a_box() {
    let mut runtime = scene("gone-pictures");
    // They are decoded on a thread of their own, which in a scene wakes nothing.
    let start = std::time::Instant::now();
    while !says(&runtime, "Preview The new curves") && start.elapsed().as_secs() < 5 {
        std::thread::yield_now();
        runtime.update(|_, _| ());
        settle(&mut runtime);
    }
    let rect = |name: &str| {
        let elements = runtime.elements().into_iter();
        let mut found = elements.filter(|one| one.accessible_name.as_deref() == Some(name));
        found.next().unwrap_or_else(|| panic!("no {name}")).rect
    };
    let [left, top, wide, _] = rect("Preview The old curves");
    let [right, beside, ..] = rect("Preview The new curves");
    assert!((top - beside).abs() < 1.0, "{top} and {beside}");
    assert!(right >= left + wide, "one covers the other");
    // One alone has the room a picture has; one among words, and one of several, a small box.
    let missing = |name: &str| format!("Couldn't load the image “{name}”: No such file.");
    let [_, _, wide, high] = rect(&missing("The harbour from the quay"));
    assert!((wide / high - 16.0 / 9.0).abs() < 0.1, "{wide} x {high}");
    for name in ["Left", "a lamp", "The old page"] {
        let [_, _, _, high] = rect(&missing(name));
        assert!(high < 72.0, "{name}: {high}");
    }
    assert!(says(&runtime, &missing("the first")));
}

/// The rectangle of an element of the large view, not of one like it in the thread behind.
fn rect(runtime: &Runtime<App>, key: &str) -> [f32; 4] {
    let elements = runtime.elements();
    let found = elements
        .iter()
        .find(|one| one.key.as_deref() == Some(key) && one.path.contains("preview"));
    found.unwrap_or_else(|| panic!("no {key}")).rect
}

/// The picture is in the middle of the room that is its own, and inside it.
fn in_the_middle(runtime: &Runtime<App>, what: &str) {
    let [x, y, w, h] = rect(runtime, "picture");
    let stage = rect(runtime, &format!("stage-{}", at(runtime)));
    let [left, top, width, height] = stage;
    let off = [
        (x + w / 2.0) - (left + width / 2.0),
        (y + h / 2.0) - (top + height / 2.0),
    ];
    assert!(
        off.iter().all(|one| one.abs() <= 1.0),
        "{what}: {:?} in {stage:?}",
        [x, y, w, h]
    );
    assert!(x >= left && y >= top, "{what}: {:?}", [x, y, w, h]);
    assert!(x + w <= left + width && y + h <= top + height, "{what}");
}

#[test]
fn a_large_view_has_its_picture_in_the_middle() {
    // Named in an answer: one of several.
    let mut runtime = scene("viewer");
    opened(&mut runtime, (640, 360));
    in_the_middle(&runtime, "of an answer");

    // Of the message being written: small, wide, larger than the window and tall.
    let sizes = [
        (64, 64, "small"),
        (1200, 200, "wide"),
        (2000, 1500, "large"),
        (200, 2000, "tall"),
    ];
    for (width, height, what) in sizes {
        let mut runtime = scene("answer-pictures");
        let rgba = vec![128; width as usize * height as usize * 4];
        let png = rune::image::encode_png_rgba8(width, height, &rgba).expect("a PNG");
        let picture = Picture::new("own.png", png).expect("a picture");
        main_mut(&mut runtime, |main| {
            main.attach(picture);
            let thread = main.thread_id().expect("a thread").to_owned();
            main.open_draft_picture(&thread, 0);
            serve(main);
        });
        opened(&mut runtime, (width, height));
        in_the_middle(&runtime, what);
        // Enlarged, it is seen by its middle, and the rest of it is moved into sight.
        if width == 2000 {
            let before = rect(&runtime, "picture")[2];
            runtime.click("viewer-area");
            settle(&mut runtime);
            let [x, y, w, h] = rect(&runtime, "picture");
            let [left, top, wide, high] = rect(&runtime, "stage-0");
            assert!((w - 2.0 * before).abs() <= 1.0, "{w} from {before}");
            let off = [
                x + w / 2.0 - (left + wide / 2.0),
                y + h / 2.0 - (top + high / 2.0),
            ];
            assert!(off.iter().all(|one| one.abs() <= 1.0), "{off:?}");
        }
    }
}

/// The answer of `answer-players` gets `more` words, and is said or not.
fn said_more(main: &mut Main, more: &str, still: bool) {
    let mut view = main.view.clone();
    let mut thread = (**view.thread.as_ref().expect("a thread")).clone();
    let mut items = thread.items.to_vec();
    let said = items.iter_mut().find(|item| item.id == "said");
    let said = said.expect("the answer");
    let mut one: Item = (**said).clone();
    if let Kind::Assistant { text, streaming } = &mut one.kind {
        text.push_str(more);
        *streaming = still;
    }
    *said = Arc::new(one);
    thread.items = items.into();
    view.thread = Some(Arc::new(thread));
    main.show_at_once(view);
}

/// Where each player is: its path and its rectangle, in the order of the screen.
fn players(runtime: &Runtime<App>) -> Vec<(String, [f32; 4])> {
    let elements = runtime.elements().into_iter();
    let mut found: Vec<(String, [f32; 4])> = elements
        .filter(|one| {
            let key = one.key.as_deref();
            key.is_some_and(|key| key.starts_with("media-"))
        })
        .map(|one| (one.path, one.rect))
        .collect();
    found.sort_by(|a, b| a.1[1].total_cmp(&b.1[1]));
    found
}

/// How high on the screen these words begin.
fn height_of(runtime: &Runtime<App>, words: &str) -> f32 {
    let mut elements = runtime.elements().into_iter();
    let found = elements.find(|one| {
        let text = one.text.as_deref();
        text.is_some_and(|text| text.contains(words))
    });
    found.unwrap_or_else(|| panic!("no {words}")).rect[1]
}

#[test]
fn a_player_stands_where_the_answer_has_it_also_while_it_is_said() {
    let mut runtime = scene("answer-players");
    let placed = |runtime: &Runtime<App>| {
        let players = players(runtime);
        assert_eq!(players.len(), 3, "{players:?}");
        let words = [
            "First the horn",
            "Then the run",
            "And from the quay",
            "nothing at night",
        ];
        let [first, second, third, last] = words.map(|words| height_of(runtime, words));
        let tops = [players[0].1[1], players[1].1[1], players[2].1[1]];
        assert!(
            first < tops[0] && tops[0] < second,
            "{first} {tops:?} {second}"
        );
        assert!(
            second < tops[1] && tops[1] < third,
            "{second} {tops:?} {third}"
        );
        // The one in the list is in its item, above the next one.
        assert!(third < tops[2] && tops[2] < last, "{third} {tops:?} {last}");
        players
    };
    let before = placed(&runtime);
    for (name, label) in [
        ("horn.mp3", "Open audio horn.mp3"),
        ("run.mp4", "Open video run.mp4"),
        ("quay.mp4", "Open video quay.mp4"),
    ] {
        assert!(says(&runtime, label), "no {label}");
        assert_eq!(times(&runtime, name), 1, "{name}");
    }
    // More comes in behind them: each is the same player where it was.
    main_mut(&mut runtime, |main| {
        said_more(main, "\n\nAnd more of it.", true);
    });
    assert_eq!(placed(&runtime), before);
    main_mut(&mut runtime, |main| said_more(main, " Done.", false));
    assert_eq!(
        placed(&runtime),
        before,
        "nothing is added under the answer"
    );
    assert_eq!(times(&runtime, "horn.mp3"), 1);
}

#[test]
fn a_press_on_the_picture_doubles_it_and_one_beside_it_closes_the_viewer() {
    let mut runtime = scene("viewer");
    opened(&mut runtime, (640, 360));
    // A second press within the time of a double click drags, as a double click does not zoom.
    let press = |runtime: &mut Runtime<App>, x: f32, y: f32| {
        for _ in 0..8 {
            runtime.frame(0.1);
        }
        runtime.pointer_down(x, y);
        runtime.pointer_up(x, y);
        settle(runtime);
    };
    let [x, y, w, h] = rect(&runtime, "picture");
    press(&mut runtime, x + w / 2.0, y + h / 2.0);
    assert!(main_of(&runtime).viewer().is_some(), "on the picture");
    let [_, _, closer, _] = rect(&runtime, "picture");
    assert!((closer - 2.0 * w).abs() <= 1.0, "{closer} from {w}");
    // Again, and far enough away that it is no double press: it fits as before.
    press(&mut runtime, x + w / 2.0 + 60.0, y + h / 2.0 + 40.0);
    assert_eq!(rect(&runtime, "picture"), [x, y, w, h]);
    press(&mut runtime, 4.0, y + h / 2.0);
    assert!(main_of(&runtime).viewer().is_none(), "beside the picture");
}

#[test]
fn a_picture_of_a_thread_without_a_folder_does_not_load_for_good() {
    let mut runtime = scene("gone-pictures");
    let say = |main: &mut Main, folder: &str| {
        let mut view = main.view.clone();
        let shell = Arc::make_mut(&mut view.shell);
        for row in &mut shell.threads {
            Arc::make_mut(row).cwd = folder.to_owned();
        }
        let mut thread = (**view.thread.as_ref().expect("a thread")).clone();
        let mut items = thread.items.to_vec();
        let said = items.iter_mut().find(|item| item.id == "said");
        if let Kind::Assistant { text, streaming } =
            &mut Arc::make_mut(said.expect("the answer")).kind
        {
            *text = "![The north lamp](charts/north.png)".to_owned();
            *streaming = true;
        }
        thread.items = items.into();
        view.thread = Some(Arc::new(thread));
        main.show_at_once(view);
    };
    main_mut(&mut runtime, |main| say(main, "/work/lighthouse"));
    assert!(says(&runtime, "Loading image"));
    main_mut(&mut runtime, |main| say(main, ""));
    assert!(!says(&runtime, "Loading image"));
    let why = "Couldn't load the image “The north lamp”: Images are not loaded from its address.";
    assert!(says(&runtime, why));
}

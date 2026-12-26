//! Looking closely at pictures: those of a thread over the window, and those an answer names.

use std::sync::Arc;

use rune::{Key, KeyEvent, Mods, Runtime};
use talia_native::app::pages::Page;
use talia_native::app::viewer::Origin;
use talia_native::app::{App, Main};
use talia_native::menu;
use talia_native::scenes::NOW;
use talia_native::viewer_scenes::{serve, serve_at};
use talia_native_client::report_box::WRITING;
use talia_native_client::send::Picture;
use talia_native_client::tabs::Direction;
use talia_native_client::thread::{Item, Kind, Status, ToolKind};
use talia_native_client::{Action, Event, Refusal, shortcuts};

use crate::window::{actions, main_of};
use crate::{scene, settle};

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
    click(&mut runtime, "tool-picture-1");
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

/// "Settings…" by its key.
fn settings_key(runtime: &mut Runtime<App>) {
    runtime.key(KeyEvent {
        key: Key::Command(','),
        mods: Mods {
            cmd: true,
            ..Mods::default()
        },
    });
    settle(runtime);
}

#[test]
fn the_viewer_goes_when_something_else_comes_in_its_place() {
    type Way = (&'static str, fn(&mut Runtime<App>));
    let ways: [Way; 5] = [
        ("the key of the settings", settings_key),
        ("the menu bar", |runtime| {
            let items = menu::items(true, false, shortcuts::defaults());
            let item = items.iter().find(|item| item.title() == "Settings…");
            let item = item.expect("the entry");
            runtime.update(|app, tx| assert!(item.invoke(app, tx)));
            settle(runtime);
        }),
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

const DIAGRAM: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="10" height="10" fill="#0a0"/></svg>"##;

/// Goes to this thread, whose conversation arrives.
fn go_to_thread(runtime: &mut Runtime<App>, id: &str) {
    main_mut(runtime, |main| {
        main.open_thread(id);
        let mut view = main.view.clone();
        let thread = view.thread.as_mut().expect("a conversation");
        Arc::make_mut(thread).id = id.into();
        main.show_at_once(view);
    });
}

#[test]
fn a_drawing_that_is_not_saved_waits_for_its_thread() {
    let mut runtime = scene("drawing");
    let own = main_of(&runtime).thread_id().expect("a thread").to_owned();
    let threads = main_of(&runtime).view.shell.threads.iter();
    let other = { threads.map(|one| one.id.clone()) }.find(|id| *id != own);
    go_to_thread(&mut runtime, &other.expect("another thread"));
    assert!(runtime.find("preview").is_none());
    assert!(main_of(&runtime).drawing().is_none());
    // Another picture that is opened there does not take its place.
    main_mut(&mut runtime, |main| {
        main.open_diagram("graph TD", DIAGRAM, (10, 10));
    });
    assert!(runtime.find("preview").is_some());
    go_to_thread(&mut runtime, &own);
    assert!(runtime.find("preview").is_some());
    let drawing = main_of(&runtime).drawing().expect("the drawing");
    assert_eq!(drawing.marks.len(), 3);
}

#[test]
fn a_drawing_that_is_not_saved_comes_back_in_another_pane() {
    let mut runtime = scene("drawing");
    let own = main_of(&runtime).thread_id().expect("a thread").to_owned();
    let first = main_of(&runtime).keyboard_pane();
    main_mut(&mut runtime, |main| {
        let tab = main.tab_pane().and_then(|pane| pane.active.clone());
        main.open_beside("t3", Direction::Right);
        main.close_tab(&tab.expect("its tab"));
    });
    assert!(!main_of(&runtime).panes().contains(&first));
    assert!(main_of(&runtime).drawing().is_none());
    go_to_thread(&mut runtime, &own);
    assert!(runtime.find("preview").is_some());
    let drawing = main_of(&runtime).drawing().expect("the drawing");
    assert_eq!(drawing.marks.len(), 3);
    main_mut(&mut runtime, Main::finish_drawing);
    assert_eq!(main_of(&runtime).pictures_for(&own).len(), 1);
    assert!(main_of(&runtime).pictures_for("t3").is_empty());
}

#[test]
fn what_was_drawn_on_a_picture_that_is_gone_is_added_to_the_message() {
    let mut runtime = scene("drawing");
    let before = main_of(&runtime).pictures()[0].clone();
    main_mut(&mut runtime, |main| {
        let thread = main.thread_id().expect("a thread").to_owned();
        main.detach(&thread, 0);
        main.finish_drawing();
    });
    let pictures = main_of(&runtime).pictures();
    assert_eq!(pictures.len(), 1);
    assert_ne!(pictures[0].bytes, before.bytes);
}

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
    settings_key(&mut runtime);
    assert!(main_of(&runtime).settings_page().is_some());
    enlarge_of_report(&mut runtime);
    assert!(runtime.find("preview").is_some());
    main_mut(&mut runtime, Main::close_settings);
    assert!(runtime.find("preview").is_none());
}

/// Draws on the picture that is enlarged.
pub(crate) fn one_stroke(main: &mut Main) {
    let theme = [0x25, 0x63, 0xeb];
    main.start_drawing();
    main.drawing_tool(talia_native::draw::Tool::Draw);
    main.draw_pointer(rune::Phase::Down, [10.0, 10.0], 1.0, theme);
    main.draw_pointer(rune::Phase::Move, [30.0, 20.0], 1.0, theme);
    main.draw_pointer(rune::Phase::Up, [40.0, 40.0], 1.0, theme);
}

#[test]
fn what_was_drawn_for_a_report_never_goes_to_the_thread() {
    let mut runtime = scene("report-writing");
    enlarge_of_report(&mut runtime);
    main_mut(&mut runtime, one_stroke);
    assert_eq!(
        main_of(&runtime).drawing().expect("a drawing").marks.len(),
        1
    );
    settings_key(&mut runtime);
    assert!(runtime.find("preview").is_none());
    // Its picture brings it back there; without that, it waits until the settings are gone.
    enlarge_of_report(&mut runtime);
    assert_eq!(
        main_of(&runtime).drawing().expect("a drawing").marks.len(),
        1
    );
    main_mut(&mut runtime, |main| {
        main.detach(WRITING, 0);
        main.finish_drawing();
    });
    let main = main_of(&runtime);
    assert_eq!(main.pictures_for(WRITING).len(), 1);
    assert!(main.pictures().is_empty());
    assert!(main.viewer().is_none());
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
    ];
    for (name, dialog) in dialogs {
        let mut runtime = scene(name);
        assert!(runtime.find(dialog).is_some(), "{name}");
        settings_key(&mut runtime);
        assert!(main_of(&runtime).settings_page().is_some(), "{name}");
        assert!(runtime.find(dialog).is_none(), "{name}");
        main_mut(&mut runtime, Main::close_settings);
        assert!(runtime.find(dialog).is_some(), "{name}");
        main_mut(&mut runtime, |main| main.open_usage(NOW));
        assert!(runtime.find(dialog).is_none(), "{name}");
    }
}

#[test]
fn a_drawing_that_is_not_saved_waits_under_the_settings() {
    let mut runtime = scene("drawing");
    settings_key(&mut runtime);
    assert!(main_of(&runtime).settings_page().is_some());
    assert!(runtime.find("preview").is_none());
    main_mut(&mut runtime, Main::close_settings);
    assert!(runtime.find("preview").is_some());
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
    assert!(runtime.find("viewed-picture-2").is_some());
    assert!(!says(&runtime, "Preview next.png"));
    assert_eq!(times(&runtime, "curves.png"), 1);
    assert_eq!(times(&runtime, "next.png"), 0);
    click(&mut runtime, "viewed-picture-1");
    main_mut(&mut runtime, serve);
    let viewer = main_of(&runtime).viewer().expect("a viewer");
    let names: Vec<&str> = { viewer.entries.iter() }
        .map(|one| one.name.as_str())
        .collect();
    assert_eq!((names, viewer.at), (vec!["before.png", "curves.png"], 1));
}

#[test]
fn a_side_chats_pictures_are_its_own() {
    let mut runtime = scene("side-pictures");
    main_mut(&mut runtime, serve);
    let threads = asked_for(&runtime, "threadId");
    assert!(!threads.is_empty() && threads.iter().all(|one| one == "aside"));
    pictured(&mut runtime, "Preview The two curves");
    click(&mut runtime, "picture");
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
    assert!(says(&runtime, "Image unavailable: gone.png"));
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
    let [_, _, wide, high] = rect("Image unavailable · The harbour from the quay");
    assert!((wide / high - 16.0 / 9.0).abs() < 0.1, "{wide} x {high}");
    for name in ["Left", "a lamp", "The old page"] {
        let [_, _, _, high] = rect(&format!("Image unavailable · {name}"));
        assert!(high < 48.0, "{name}: {high}");
    }
    assert!(says(&runtime, "Image unavailable · the first"));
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
    assert!(says(&runtime, "Image unavailable · The north lamp"));
}

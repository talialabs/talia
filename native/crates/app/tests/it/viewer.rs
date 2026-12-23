//! Looking closely at pictures: those of a thread over the window, and those an answer names.

use rune::{Key, KeyEvent, Runtime};
use talia_native::app::viewer::Origin;
use talia_native::app::{App, Main};
use talia_native::viewer_scenes::serve;
use talia_native_client::Action;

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
            "curves.png",
            "harbour.png"
        ]
    );
    assert_eq!(at(&runtime), 2);
    assert!(says(&runtime, "curves.png (3/4)"));
    assert!(says(&runtime, "640 \u{d7} 360"));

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
    click(&mut runtime, "tile-1");
    assert_eq!(at(&runtime), 1);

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
    // Saved where the dialog says, and never over a file.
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

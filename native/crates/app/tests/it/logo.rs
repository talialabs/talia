//! The logo, and the mark where it has no room: at the top of the list, on the first screens and on About.

use std::sync::Arc;

use rune::{ElementInfo, Runtime};
use talia_native::app::App;
use talia_native_client::shell::ThreadState;

use crate::{scene, settle};

fn all(runtime: &Runtime<App>) -> Vec<ElementInfo> {
    runtime.elements().to_vec()
}

fn keyed(all: &[ElementInfo], key: &str) -> Option<ElementInfo> {
    { all.iter() }
        .find(|one| one.key.as_deref() == Some(key))
        .cloned()
}

/// Its drawings from left to right: left edge and width.
fn drawings(all: &[ElementInfo], brand: &ElementInfo) -> Vec<(f32, f32)> {
    let depth = brand.path.matches('/').count() + 1;
    let inside = format!("{}/", brand.path);
    { all.iter() }
        .filter(|one| one.path.starts_with(&inside) && one.path.matches('/').count() == depth)
        .map(|one| (one.rect[0], one.rect[2]))
        .collect()
}

fn as_wide(runtime: &mut Runtime<App>, list: f32) -> Vec<ElementInfo> {
    let main = runtime.state.main_mut().expect("the main screen");
    main.resize_list(list, 1360.0);
    settle(runtime);
    all(runtime)
}

#[test]
fn the_top_of_the_list_has_the_logo_and_a_narrow_one_the_mark() {
    let mut runtime = scene("several");
    for (list, key) in [
        (256.0, "name"),
        (420.0, "name"),
        (240.0, "mark"),
        (208.0, "mark"),
    ] {
        let shown = as_wide(&mut runtime, list);
        let brand = keyed(&shown, "brand").expect("the brand");
        assert_eq!(brand.accessible_name.as_deref(), Some("talia"));
        let drawn = drawings(&shown, &brand);
        assert_eq!(drawn.len(), 1, "{list}: {drawn:?}");
        let inside = { shown.iter() }
            .filter(|one| one.path.starts_with(&format!("{}/", brand.path)))
            .find_map(|one| one.key.as_deref());
        assert_eq!(
            inside
                .map(|one| one.replace("mark-open", "mark"))
                .as_deref(),
            Some(key),
            "{list}"
        );
        let back = keyed(&shown, "back").expect("the way back");
        let (left, wide) = drawn[0];
        assert!(left + wide <= back.rect[0], "{list}: over the arrow");
        let hide = keyed(&shown, "hide-sidebar").expect("the button");
        assert!(hide.rect[0] + hide.rect[2] <= drawn[0].0, "{list}");
    }
}

#[test]
fn the_first_screens_and_about_have_the_logo() {
    for name in ["pairing", "pairing-dark", "welcome", "update-about"] {
        let shown = all(&scene(name));
        let logo = keyed(&shown, "logo").expect(name);
        assert_eq!(logo.accessible_name.as_deref(), Some("talia"), "{name}");
        assert_eq!(logo.role, "img", "{name}");
    }
}

/// In a narrow list the cut of the mark opens with the first thread that works and closes with the last, at once:
/// nothing is drawn again for it in between.
#[test]
fn the_mark_is_open_only_while_agents_work() {
    let mut runtime = scene("several");
    for (state, open) in [
        (ThreadState::Idle, false),
        (ThreadState::Working, true),
        (ThreadState::NeedsApproval, false),
        (ThreadState::Starting, true),
        (ThreadState::Completed, false),
    ] {
        let main = runtime.state.main_mut().expect("the main screen");
        for row in &mut Arc::make_mut(&mut main.view.shell).threads {
            Arc::make_mut(row).state = state;
        }
        let shown = as_wide(&mut runtime, 240.0);
        assert_eq!(keyed(&shown, "mark-open").is_some(), open, "{state:?}");
        assert_eq!(keyed(&shown, "mark").is_some(), !open, "{state:?}");
    }
}

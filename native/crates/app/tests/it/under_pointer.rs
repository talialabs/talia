//! What changes in a row of the list as the pointer comes to it, and how fast.

use std::sync::Arc;

use rune::{ElementInfo, Key, KeyEvent, Runtime};
use talia_native::app::App;
use talia_native_client::glance::Glance;
use talia_native_client::shell::{Section, ThreadState};

use crate::list_motion::{put, told};
use crate::short_drag::short;
use crate::threads::{choose, right_click};
use crate::tidy::{command, commands, full_list};
use crate::{FRAME, scene, settle};

/// The settled `t26`, the working `t27`, and others.
fn listed() -> Runtime<App> {
    let mut runtime = scene("several");
    full_list(&mut runtime, &[]);
    told(&mut runtime, |shell| {
        shell.threads.truncate(5);
        put(shell, "t26", Section::Settled);
        let row = { shell.threads.iter_mut() }.find(|row| row.id == "t27");
        let row = Arc::make_mut(row.expect("the thread"));
        row.state = ThreadState::Working;
        row.glance = Glance::default();
        let row = { shell.threads.iter_mut() }.find(|row| row.id == "t28");
        Arc::make_mut(row.expect("the thread")).pinned = true;
    });
    settle(&mut runtime);
    if parts(&runtime, "t26").is_empty() {
        runtime.click("Settled");
        settle(&mut runtime);
    }
    runtime.pointer_move(900.0, 400.0);
    settle(&mut runtime);
    runtime
}

fn parts(runtime: &Runtime<App>, id: &str) -> Vec<ElementInfo> {
    let mut all = runtime.elements();
    let own = |path: &str| {
        path.split('/')
            .any(|part| part.split('~').next() == Some(id))
    };
    all.retain(|one| !one.exiting && own(&one.path));
    all
}

fn titled(runtime: &Runtime<App>, id: &str) -> ElementInfo {
    let words = format!("Tide table {}", &id[1..]);
    let mut all = parts(runtime, id).into_iter();
    let title = all.find(|one| one.text.as_deref() == Some(&*words));
    title.expect("the title")
}

/// The pointer comes to the title of a row.
fn point(runtime: &mut Runtime<App>, id: &str) {
    let [x, y, _, h] = titled(runtime, id).rect;
    runtime.pointer_move(x + 4.0, y + h / 2.0);
    runtime.frame(0.0);
}

fn near(one: f32, other: f32) {
    assert!((one - other).abs() < 0.02, "{one} is not {other}");
}

#[test]
fn a_working_row_is_faint_until_the_pointer_comes() {
    let mut runtime = listed();
    near(titled(&runtime, "t29").opacity, 1.0);
    near(titled(&runtime, "t27").opacity, 0.7);
    let ink = titled(&runtime, "t27").text_color;
    point(&mut runtime, "t27");
    // The title has its colour at once, the row takes 150 ms.
    runtime.frame(FRAME);
    assert_ne!(titled(&runtime, "t27").text_color, ink);
    runtime.frame(0.05);
    let half = titled(&runtime, "t27").opacity;
    assert!((0.72..0.98).contains(&half), "{half}");
    runtime.frame(0.1);
    runtime.frame(FRAME);
    near(titled(&runtime, "t27").opacity, 1.0);
    runtime.pointer_move(900.0, 400.0);
    settle(&mut runtime);
    near(titled(&runtime, "t27").opacity, 0.7);
    assert_eq!(titled(&runtime, "t27").text_color, ink);
}

/// It is looked at then, wherever the pointer is.
#[test]
fn a_working_row_is_whole_while_it_is_renamed_or_dragged() {
    let mut runtime = listed();
    let [x, y, _, h] = titled(&runtime, "t27").rect;
    let at = [x + 4.0, y + h / 2.0];
    runtime.pointer_move(at[0], at[1]);
    runtime.pointer_down(at[0], at[1]);
    runtime.pointer_move(at[0], at[1] + 30.0);
    settle(&mut runtime);
    let mut all = runtime.elements().into_iter();
    let copy =
        all.find(|one| one.path.contains("lifted") && one.text.as_deref() == Some("Tide table 27"));
    near(copy.expect("the row on the pointer").opacity, 1.0);
    runtime.key(KeyEvent::from(Key::Escape));
    runtime.pointer_up(at[0], at[1] + 30.0);
    settle(&mut runtime);

    right_click(&mut runtime, "t27");
    choose(&mut runtime, "Rename…");
    runtime.pointer_move(900.0, 400.0);
    settle(&mut runtime);
    let mut all = parts(&runtime, "t27").into_iter();
    let field = all.find(|one| one.path.ends_with("/rename"));
    near(field.expect("the field").opacity, 1.0);
}

#[test]
fn the_buttons_of_a_card_take_the_place_of_its_time_at_once() {
    let mut runtime = listed();
    let settle_of = |runtime: &Runtime<App>| {
        let mut all = parts(runtime, "t29").into_iter();
        let button = all.find(|one| one.path.ends_with("/row-settle"));
        button.expect("the button").opacity
    };
    near(settle_of(&runtime), 0.0);
    point(&mut runtime, "t29");
    runtime.frame(FRAME);
    near(settle_of(&runtime), 1.0);
}

#[test]
fn the_pin_of_a_card_is_crossed_under_the_pointer_and_takes_it_off() {
    let mut runtime = listed();
    let signs = |runtime: &Runtime<App>| -> Vec<f32> {
        let all = parts(runtime, "t28").into_iter();
        let all = all.filter(|one| one.path.contains("/unpin/") && one.rect[2] < 13.0);
        all.map(|one| one.opacity).collect()
    };
    let all = parts(&runtime, "t28");
    let pin = all.iter().find(|one| one.path.ends_with("/unpin"));
    let [x, y, w, h] = pin.expect("the pin").rect;
    assert_eq!(signs(&runtime), [1.0, 0.0]);
    runtime.pointer_move(x + w / 2.0, y + h / 2.0);
    runtime.frame(0.0);
    runtime.frame(FRAME);
    assert_eq!(signs(&runtime), [0.0, 1.0]);
    runtime.pointer_down(x + w / 2.0, y + h / 2.0);
    runtime.pointer_up(x + w / 2.0, y + h / 2.0);
    settle(&mut runtime);
    assert_eq!(commands(&runtime), [command("thread.unpin", "t28")]);
}

#[test]
fn rows_of_the_short_list_do_not_light_up_under_what_is_dragged_past_them() {
    let (mut runtime, _folder) = short("several");
    full_list(&mut runtime, &[]);
    settle(&mut runtime);
    let inert = |runtime: &Runtime<App>| {
        let all = parts(runtime, "t28").into_iter();
        all.filter(|one| one.path.ends_with("/card"))
            .any(|one| one.inert)
    };
    assert!(!inert(&runtime));
    let [x, y, _, h] = titled(&runtime, "t29").rect;
    runtime.pointer_move(x + 4.0, y + h / 2.0);
    runtime.pointer_down(x + 4.0, y + h / 2.0);
    runtime.pointer_move(x + 4.0, y + h / 2.0 + 60.0);
    settle(&mut runtime);
    assert!(inert(&runtime));
    runtime.pointer_up(x + 4.0, y + h / 2.0 + 60.0);
    settle(&mut runtime);
    assert!(!inert(&runtime));
}

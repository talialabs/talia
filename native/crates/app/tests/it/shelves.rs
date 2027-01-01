//! Working, Snoozed and Settled are the end of the one list: they come after its last card and
//! scroll with it, and in a short list they stand at the foot.

use rune::Runtime;
use talia_native::app::App;
use talia_native_client::shell::{Section, ThreadRow};

use crate::selected_place::{change, go, heading, snoozed};
use crate::tidy::{card_rect, full_list, in_sight, list_rect};
use crate::window::main_of;
use crate::{scene, settle};

fn working(mut row: ThreadRow) -> ThreadRow {
    row.section = Section::Working;
    row
}

/// Thirty threads, of which one works, one sleeps and ten are settled: the oldest.
fn long(runtime: &mut Runtime<App>) {
    full_list(runtime, &[]);
    change(runtime, "t12", working);
    change(runtime, "t11", snoozed);
    let settled = ["t10", "t9", "t8", "t7", "t6", "t5", "t4", "t3", "t2", "t1"];
    for thread in settled {
        change(runtime, thread, ThreadRow::settled);
    }
}

fn press(runtime: &mut Runtime<App>, shelf: &str) {
    let (path, _) = heading(runtime, shelf).expect("a shelf");
    runtime.click(&path);
    settle(runtime);
}

fn scroll(runtime: &mut Runtime<App>, by: f32) {
    let [x, y, width, height] = list_rect(runtime);
    runtime.wheel(x + width / 2.0, y + height / 2.0, by);
    settle(runtime);
    // The pointer is elsewhere again.
    runtime.pointer_move(900.0, 400.0);
    settle(runtime);
}

fn rect(runtime: &Runtime<App>, shelf: &str) -> [f32; 4] {
    let (path, _) = heading(runtime, shelf).expect("a shelf");
    let all = runtime.elements();
    let found = all.iter().find(|one| *one.path == *path);
    found.expect("its heading").rect
}

fn sees(runtime: &Runtime<App>, shelf: &str) -> bool {
    let ([_, top, _, height], [_, list, _, room]) = (rect(runtime, shelf), list_rect(runtime));
    top >= list - 0.5 && top + height <= list + room + 0.5
}

/// How many cards of the list stand in sight, whole.
fn cards(runtime: &Runtime<App>) -> usize {
    let [_, list, _, room] = list_rect(runtime);
    let all = runtime.elements();
    let cards = all.iter().filter(|one| {
        let [_, top, _, height] = one.rect;
        one.role == "listitem"
            && one.path.contains("/threads/")
            && top >= list
            && top + height <= list + room
    });
    cards.count()
}

#[test]
fn in_a_short_list_the_shelves_stand_at_the_foot() {
    let mut runtime = scene("tools");
    change(&mut runtime, "t5", snoozed);
    for open in [false, true] {
        if open {
            press(&mut runtime, "Settled");
        }
        let [_, list, _, room] = list_rect(&runtime);
        let all = runtime.elements();
        let shelves = all.iter().find(|one| one.key.as_deref() == Some("shelves"));
        let [_, top, _, height] = shelves.expect("the shelves").rect;
        assert!(
            (top + height - list - room).abs() < 1.0,
            "open: {open}, {top}+{height} in {list}+{room}"
        );
        let last = card_rect(&runtime, "Lamp schedule for the winter");
        assert!(top > last[1] + last[3], "after the last card");
    }
}

#[test]
fn open_shelves_take_nothing_from_a_long_list_and_scroll_with_it() {
    let mut runtime = scene("several");
    long(&mut runtime);
    // The open thread is in the last section, and in sight: the head of the list is looked for.
    scroll(&mut runtime, 9000.0);
    let before = cards(&runtime);
    let [_, _, _, room] = list_rect(&runtime);
    assert!(before >= 5, "{before} cards in {room}");
    // The open thread did not open it.
    scroll(&mut runtime, -9000.0);
    assert_eq!(heading(&runtime, "Settled").map(|it| it.1), Some(false));
    // They are at the end, and each is seen whole as far as it fits once it is opened.
    scroll(&mut runtime, -9000.0);
    for (shelf, last) in [
        ("Settled", "Tide table 1"),
        ("Snoozed", "Tide table 11"),
        ("Working", "Tide table 12"),
    ] {
        assert!(sees(&runtime, shelf), "{shelf} at the end");
        press(&mut runtime, shelf);
        assert_eq!(heading(&runtime, shelf).map(|it| it.1), Some(true));
        assert!(sees(&runtime, shelf), "{shelf} was opened");
        in_sight(&runtime, last);
        // Snoozed and Working are looked for from where they were.
        scroll(&mut runtime, -9000.0);
        if !["Working"].contains(&shelf) {
            let up = rect(&runtime, "Snoozed")[1].min(rect(&runtime, "Working")[1]);
            let list = list_rect(&runtime)[1];
            scroll(&mut runtime, (list - up).max(0.0) + 1.0);
        }
    }
    // With all three open the list shows as much of itself as before.
    scroll(&mut runtime, 9000.0);
    assert_eq!(cards(&runtime), before);
    assert_eq!(list_rect(&runtime)[3].to_bits(), room.to_bits());
    assert!(!sees(&runtime, "Working"), "it is after the last card");
}

/// A thread that is opened comes into sight, also in the last section, however long the list is. The
/// list stays where it is when the open one goes there.
#[test]
fn the_list_scrolls_to_a_thread_that_is_opened_in_its_last_section() {
    let mut runtime = scene("several");
    long(&mut runtime);
    runtime.pointer_move(900.0, 400.0);
    go(&mut runtime, "t30");
    in_sight(&runtime, "Tide table 30");
    assert!(!sees(&runtime, "Settled"));
    // Opened: its section shows it alone, and the list goes there.
    go(&mut runtime, "t1");
    assert_eq!(heading(&runtime, "Settled").map(|it| it.1), Some(false));
    in_sight(&runtime, "Tide table 1");
    // What the user scrolls away stays away.
    scroll(&mut runtime, 9000.0);
    assert!(!sees(&runtime, "Settled"));
    change(&mut runtime, "t28", |row| ThreadRow {
        title: "Tide table of May".into(),
        ..row
    });
    assert!(!sees(&runtime, "Settled"));
    // Moved there while it is open.
    go(&mut runtime, "t30");
    in_sight(&runtime, "Tide table 30");
    let first = card_rect(&runtime, "Tide table 30")[1];
    change(&mut runtime, "t30", ThreadRow::settled);
    assert_eq!(main_of(&runtime).thread_id(), Some("t30"));
    // The next one closes up.
    assert!((card_rect(&runtime, "Tide table 29")[1] - first).abs() < 0.5);
    assert!(!sees(&runtime, "Settled"));
    // Opened and closed again over it, its row is still there.
    scroll(&mut runtime, -9000.0);
    press(&mut runtime, "Settled");
    in_sight(&runtime, "Tide table 30");
    press(&mut runtime, "Settled");
    in_sight(&runtime, "Tide table 30");
}

/// The time of one that sleeps is when it wakes, and reads as no age.
#[test]
fn a_snoozed_row_says_when_it_wakes() {
    let mut runtime = scene("tools");
    change(&mut runtime, "t5", snoozed);
    press(&mut runtime, "Snoozed");
    let all = runtime.elements();
    let said = all.iter().filter_map(|one| one.accessible_name.as_deref());
    let said: Vec<&str> = { said }
        .filter(|name| name.starts_with("Snoozed until"))
        .collect();
    assert_eq!(said, ["Snoozed until 3h"]);
}

/// A closed shelf is a heading alone, also one of a single thread: a screen reader is told of a
/// list only while there is a row in it.
#[test]
fn the_shelves_are_a_list_only_while_one_shows_a_row() {
    fn role(runtime: &Runtime<App>) -> &'static str {
        let all = runtime.elements();
        let shelves = all.iter().find(|one| one.key.as_deref() == Some("shelves"));
        shelves.expect("the shelves").role
    }
    let mut runtime = scene("several");
    let all = runtime.elements();
    let one = |name: &str| name == "Settled, 1";
    assert!(
        all.iter()
            .any(|it| it.accessible_name.as_deref().is_some_and(one))
    );
    assert_eq!(heading(&runtime, "Settled").map(|it| it.1), Some(false));
    assert_ne!(role(&runtime), "list");
    press(&mut runtime, "Settled");
    assert_eq!(role(&runtime), "list");
    press(&mut runtime, "Settled");
    assert_ne!(role(&runtime), "list");
}

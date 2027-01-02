//! Three threads side by side in a small window: nothing at a field or on a card is drawn over
//! something else or outside what holds it.

use rune::{ElementInfo, Env, Key, KeyEvent, Mods, PointerPress, Runtime};
use serde_json::json;
use talia_native::app::App;
use talia_native::app::threads::menu::Submenu;
use talia_native::{host_with, pull_review_scenes, scenes};
use talia_native_client::Store;
use talia_native_client::browser_settings::profiles;
use talia_native_client::preferences::HIDE_WINDOW_CONTROLS;
use talia_native_client::tabs::Direction;

use crate::window::main_of;
use crate::{scene, settle};

/// The scene with two panes, in a small window, the lower one moved to the right of the others.
fn three_side_by_side() -> Runtime<App> {
    crate::still::forget();
    let folder = crate::scene_folder();
    let host = host_with(Store::new(folder), || scenes::NOW);
    let mut runtime = host.headless_runtime((900.0, 640.0), Env::new(false, 1.0));
    let (_, fill) = { scenes::ALL.iter() }
        .find(|(name, _)| *name == "beside-two")
        .expect("a scene");
    fill(&mut runtime.state);
    let main = runtime.state.main_mut().expect("the main screen");
    let right = main.pane_of("t3").expect("a pane");
    main.focus_pane(right);
    main.open_beside("t4", Direction::Right);
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).pane_columns().len(), 3);
    runtime
}

fn over([x, y, w, h]: [f32; 4], [a, b, c, d]: [f32; 4]) -> bool {
    x + w > a + 0.5 && a + c > x + 0.5 && y + h > b + 0.5 && b + d > y + 0.5
}

fn holds([x, y, w, h]: [f32; 4], [a, b, c, d]: [f32; 4]) -> bool {
    a >= x - 0.5 && b >= y - 0.5 && a + c <= x + w + 0.5 && b + d <= y + h + 0.5
}

/// What has a path inside this one.
fn within<'a>(all: &'a [ElementInfo], outer: &str) -> Vec<&'a ElementInfo> {
    let inside = format!("{outer}/");
    all.iter()
        .filter(|one| one.path.starts_with(&inside))
        .collect()
}

/// The line under every field: its signs and words keep to their own part, part and field, and none
/// is drawn over another.
fn lines_are_clean(runtime: &Runtime<App>) {
    let all = runtime.elements();
    let fields = all
        .iter()
        .filter(|one| one.path.ends_with("/under/composer"));
    let fields: Vec<_> = fields.collect();
    assert_eq!(fields.len(), 3);
    for field in fields {
        // The line under the field is the one with the model.
        let inside = within(&all, &field.path);
        let model = inside.iter().find(|one| one.path.ends_with("/model"));
        let model = model.expect("the model").path.as_str();
        let (line, _) = model.rsplit_once('/').expect("a line");
        let drawn = within(&all, line);
        let drawn = drawn
            .iter()
            .filter(|one| matches!(one.role, "text" | "icon") && one.rect[2] > 0.0);
        let drawn: Vec<_> = drawn.collect();
        for (at, one) in drawn.iter().enumerate() {
            let (part, _) = one.path.rsplit_once('/').expect("a part");
            let part = all.iter().find(|found| found.path == part).expect("a part");
            assert!(holds(part.rect, one.rect), "{} {:?}", one.path, one.rect);
            assert!(holds(field.rect, one.rect), "{} {:?}", one.path, one.rect);
            for other in &drawn[at + 1..] {
                assert!(
                    !over(one.rect, other.rect),
                    "{} {:?} is over {} {:?}",
                    one.path,
                    one.rect,
                    other.path,
                    other.rect
                );
            }
        }
    }
}

/// The pull request list in a narrow window: the search stays wide enough to type in, and no
/// button leaves the list. 512 and 640 points are a window of 640 and 800 at 20 px text.
/// The settings row of the thread rows' editor, and the other rows of its page: where the control
/// leaves no room for the words it goes under them, as the web app's rows do.
#[test]
fn the_words_of_a_settings_row_keep_their_room_on_a_narrow_page() {
    for width in [512.0, 640.0] {
        let runtime = crate::scene_in("appearance", (width, 700.0), || scenes::NOW);
        let all = runtime.elements();
        for title in ["Sidebar thread rows", "Chat width", "Contrast"] {
            let at = all
                .iter()
                .position(|one| one.text.as_deref() == Some(title));
            let words = &all[at.unwrap_or_else(|| panic!("no {title} at {width}"))];
            let (line, _) = words.path.rsplit_once('/').expect("its line");
            let line = all.iter().find(|one| one.path == line).expect("its line");
            assert!(
                holds(line.rect, words.rect),
                "{title} {:?} leaves {:?} at {width}",
                words.rect,
                line.rect
            );
        }
    }
}

#[test]
fn the_tools_of_the_pull_request_list_stay_on_a_narrow_page() {
    for width in [512.0, 640.0, 800.0, 1360.0] {
        let runtime = crate::scene_in("pulls", (width, 700.0), || scenes::NOW);
        let all = runtime.elements();
        let found = |end: &str| {
            let one = all
                .iter()
                .find(|one| !one.exiting && one.path.ends_with(end));
            one.unwrap_or_else(|| panic!("no {end} at {width}")).rect
        };
        let panel = found("/pulls-column/panel");
        let search = found("/pull-search");
        // In the narrowest list "Refresh" is beside it, which is 28 wide and 8 away.
        assert!(
            search[2] >= (panel[2] - 40.0 - 36.0).min(224.0) - 0.5,
            "search {search:?} in {panel:?} at {width}"
        );
        for end in [
            "/pull-search",
            "/pull-sort",
            "/pull-filters",
            "/pull-host",
            "/saved-views",
            "/pulls-refresh",
        ] {
            let one = found(end);
            assert!(
                holds(panel, one),
                "{end} {one:?} leaves {panel:?} at {width}"
            );
        }
    }
}

#[test]
fn the_choices_under_a_narrow_field_are_drawn_beside_each_other() {
    lines_are_clean(&three_side_by_side());
}

/// Wide enough for the words of the choices, which a long branch does not leave room for.
#[test]
fn a_long_branch_is_cut_off_before_the_model() {
    let mut runtime = scene("beside-two");
    let main = runtime.state.main_mut().expect("the main screen");
    let mut view = main.view.clone();
    let mut shell = (*view.shell).clone();
    for row in &mut shell.threads {
        let row = std::sync::Arc::make_mut(row);
        row.branch = Some("feat/the-fog-signal-starts-with-the-first-reading-below".to_owned());
    }
    view.shell = shell.into();
    main.show_at_once(view);
    settle(&mut runtime);
    lines_are_clean(&runtime);
}

#[test]
fn the_buttons_of_an_approval_stay_on_its_card_in_a_narrow_pane() {
    let runtime = three_side_by_side();
    let all = runtime.elements();
    let card = all.iter().find(|one| one.path.ends_with("/approval"));
    let card = card.expect("the card");
    let buttons = within(&all, &card.path);
    let buttons = buttons.iter().filter(|one| one.role == "button");
    let buttons: Vec<_> = buttons.collect();
    assert!(buttons.len() >= 3, "{}", buttons.len());
    for button in &buttons {
        assert!(
            holds(card.rect, button.rect),
            "{} {:?} leaves {:?}",
            button.path,
            button.rect,
            card.rect
        );
        // Its words are on it.
        for word in within(&all, &button.path) {
            assert!(
                holds(button.rect, word.rect),
                "{} {:?}",
                word.path,
                word.rect
            );
        }
    }
}

/// The words over the message field that start with this are whole: inside the field's card, on
/// as many lines as they need.
pub(crate) fn words_wrap_over_the_field(runtime: &Runtime<App>, start: &str) {
    let words = words_over_the_field(runtime, "", start);
    assert!(words[3] > 20.0, "one line: {words:?}");
}

/// Where the words are that start with this, in the part of the field's card that is called so.
/// They do not leave the card.
fn words_over_the_field(runtime: &Runtime<App>, part: &str, start: &str) -> [f32; 4] {
    let all = runtime.elements();
    let field = all.iter().find(|one| one.path.ends_with("/under/composer"));
    let field = field.expect("the field").rect;
    let words = all.iter().find(|one| {
        !one.exiting && one.path.contains(part) && { one.text.as_deref() }
            .is_some_and(|text| text.starts_with(start))
    });
    let words = words.expect("the words");
    assert!(
        holds(field, words.rect),
        "{:?} leaves {field:?}",
        words.rect
    );
    words.rect
}

#[test]
fn a_notice_over_a_narrow_field_is_read_whole() {
    let mut runtime = crate::scene_in("turns", (640.0, 700.0), || scenes::NOW);
    let main = runtime.state.main_mut().expect("the main screen");
    main.notice = Some(
        "The server did not take that: the thread was archived on another machine a moment ago."
            .to_owned(),
    );
    settle(&mut runtime);
    // One line says what happened, and all of it is a press away.
    let start = "The server did not take that";
    words_over_the_field(&runtime, "/notice/", start);
    let details = runtime
        .elements()
        .into_iter()
        .find(|one| one.path.contains("/notice/") && one.label.as_deref() == Some("Show details"));
    let details = details.expect("its button");
    assert_eq!(details.role, "button");
    runtime.click(&details.path);
    settle(&mut runtime);
    let whole = words_over_the_field(&runtime, "/details-all/", start);
    assert!(whole[3] > 20.0, "one line: {whole:?}");
}

/// The keys of the buttons in the pill's line. None in the pill is cut off, and in its line none is
/// drawn over another part of it.
fn buttons_of_the_pill(runtime: &Runtime<App>, scene: &str) -> Vec<String> {
    let all = runtime.elements();
    let all: Vec<_> = all.into_iter().filter(|one| !one.exiting).collect();
    let key = main_of(runtime).pill_key();
    let pill = all.iter().find(|one| one.key.as_ref() == Some(&key));
    let pill = pill.unwrap_or_else(|| panic!("no pill in {scene}"));
    let inside = within(&all, &pill.path);
    for one in inside.iter().filter(|one| one.role == "button") {
        let across = [one.rect[0], pill.rect[1], one.rect[2], pill.rect[3]];
        let (rect, room) = (one.rect, pill.rect);
        assert!(
            holds(room, across),
            "{scene}: {} {rect:?} leaves {room:?}",
            one.path
        );
    }
    let line = inside.iter().filter(|one| one.path.contains("/pill-foot/"));
    let line: Vec<_> = line.collect();
    let buttons = line.iter().filter(|one| one.role == "button");
    let buttons: Vec<_> = buttons.collect();
    for button in &buttons {
        assert!(
            holds(pill.rect, button.rect),
            "{scene}: {} {:?} leaves {:?}",
            button.path,
            button.rect,
            pill.rect
        );
        let others = line.iter().filter(|one| {
            let its_own = one.path.starts_with(&format!("{}/", button.path));
            let is_drawn = matches!(one.role, "button" | "text" | "icon") && one.rect[2] > 0.0;
            is_drawn && !its_own && one.path != button.path
        });
        for other in others {
            // The words or the sign of another button.
            assert!(
                !over(button.rect, other.rect),
                "{scene}: {} {:?} is over {} {:?}",
                button.path,
                button.rect,
                other.path,
                other.rect
            );
        }
    }
    buttons.iter().filter_map(|one| one.key.clone()).collect()
}

/// Every button of a notice can be pressed, in the narrowest window and in one where its words have
/// room beside the title but its buttons have not, whether the pill is closed or open.
#[test]
fn a_notice_over_the_narrowest_field_keeps_its_buttons() {
    let names = [
        "offline-banner",
        "offline-refused",
        "offline-unapproved",
        "offline-expired",
        // With "Disconnect server" as a third button.
        "offline-long",
        "offline-long-refused",
        "banners",
        "limited",
        "limits-panel",
        "signed-out",
        "clone",
        "clone-failed",
        "handoff-adopt",
        // One that has moved is followed to the other machine, where there is no field.
        "handoff-waits",
        "handoff-failed",
    ];
    let widths = [talia_native::LEAST_SIZE.0, 580.0];
    let all = { names.iter() }.flat_map(|name| widths.map(|wide| (*name, (wide, 700.0))));
    for (name, size) in all {
        let mut runtime = crate::scene_in(name, size, || scenes::NOW);
        crate::stands(&mut runtime);
        let keys = buttons_of_the_pill(&runtime, name);
        assert!(!keys.is_empty(), "no button in {name}");
        if !keys.iter().any(|key| key == "pill-line") {
            continue;
        }
        let is_open = |runtime: &Runtime<App>| runtime.find("pill-more").is_some();
        let before = is_open(&runtime);
        runtime.click("pill-line");
        crate::stands(&mut runtime);
        assert_ne!(is_open(&runtime), before, "{name}");
        buttons_of_the_pill(&runtime, name);
    }
}

/// What a notice says beside its title is read in the narrowest window too: the code that is
/// compared with the one on the machine.
#[test]
fn a_notice_over_the_narrowest_field_keeps_its_words() {
    let size = (talia_native::LEAST_SIZE.0, 700.0);
    for (name, begins) in [
        ("offline-refused", "Sign-in refused."),
        ("offline-unapproved", "The code is K7QX-29MD."),
    ] {
        let runtime = crate::scene_in(name, size, || scenes::NOW);
        let all = runtime.elements();
        let words = all.iter().find(|one| {
            one.path.contains("/pill-foot/") && { one.text.as_deref() }
                .is_some_and(|text| text.starts_with(begins))
        });
        let words = words.expect("what it says").rect;
        // Room for two dozen letters.
        assert!(words[2] >= 150.0, "{name}: {words:?}");
    }
}

/// In a narrow pane the buttons go under the message field instead of leaving it no width: what is
/// typed there is seen.
#[test]
fn a_message_field_keeps_a_width_to_type_in() {
    let runtime = three_side_by_side();
    let all = runtime.elements();
    let fields = all.iter().filter(|one| one.path.ends_with("/input"));
    let fields: Vec<_> = fields
        .filter(|one| one.label.as_deref() == Some("Message"))
        .collect();
    assert_eq!(fields.len(), 3);
    for field in fields {
        assert!(field.rect[2] >= 100.0, "{} {:?}", field.path, field.rect);
    }
    for send in all
        .iter()
        .filter(|one| one.label.as_deref() == Some("Send"))
    {
        let composer = all.iter().find(|one| {
            one.path.ends_with("/under/composer")
                && send.path.starts_with(&format!("{}/", one.path))
        });
        let composer = composer.expect("its composer");
        assert!(holds(composer.rect, send.rect), "{:?}", send.rect);
    }
}

/// The words of the empty field take one line there too: it is as high before the first letter as
/// after it, in every frame, and the conversation stands still.
#[test]
fn the_first_letter_leaves_a_narrow_field_as_high_as_it_was() {
    for width in [400.0, 700.0, 1_360.0] {
        let mut runtime = sized("light", (width, 860.0));
        let high = |runtime: &Runtime<App>| place_of(runtime, "light", "composer")[3];
        let stood = high(&runtime);
        for letter in ["a", "b"] {
            crate::machines::write(&mut runtime, letter);
            for frame in 0..20 {
                let now = high(&runtime);
                assert!(
                    (now - stood).abs() < 0.5,
                    "{width}, {letter}, frame {frame}: {stood} became {now}"
                );
                runtime.frame(crate::FRAME);
            }
        }
    }
}

/// The side chat's field keeps its width the same way.
#[test]
fn a_side_chats_field_keeps_a_width_to_type_in() {
    let mut runtime = crate::scene_in("turns", (900.0, 640.0), || scenes::NOW);
    crate::forks::side_faults::open_aside(&mut runtime);
    let all = runtime.elements();
    let field = all
        .iter()
        .find(|one| one.path.contains("side-field-thread-aside") && one.path.ends_with("/input"));
    let field = field.expect("the side chat's field");
    assert!(field.rect[2] >= 100.0, "{} {:?}", field.path, field.rect);
}

/// In a low window the heading of a new thread is whole over the message field, and the list of its
/// projects ends inside the window and scrolls: no project is cut off, the last line neither.
#[test]
fn a_new_threads_projects_are_not_cut_off_in_a_low_window() {
    let size = (640.0, 420.0);
    let mut runtime = crate::scene_in("new-thread", size, || scenes::NOW);
    crate::menu_keys::more_projects(&mut runtime);
    let rect = |runtime: &Runtime<App>, key: &str| {
        let all = runtime.elements().into_iter().filter(|one| !one.exiting);
        let mut all = all.filter(|one| one.key.as_deref() == Some(key));
        all.next().unwrap_or_else(|| panic!("no {key}")).rect
    };
    let above = rect(&runtime, "above");
    let heading = rect(&runtime, "draft-heading");
    assert!(holds(above, heading), "{above:?} {heading:?}");

    runtime.click("draft-project");
    settle(&mut runtime);
    let card = rect(&runtime, "draft-menu");
    let list = rect(&runtime, "projects");
    assert!(holds([0.0, 0.0, size.0, size.1], card), "{card:?}");
    assert!(holds(card, list), "{card:?} {list:?}");
    // One line up from the first is the last, which comes into sight.
    runtime.key(KeyEvent::from(Key::Up));
    settle(&mut runtime);
    let last = rect(&runtime, "draft-add-project");
    assert!(holds(list, last), "{list:?} {last:?}");
}

/// The lists of `@`, `/` and `$` are no wider than the message field's box, as on the web page: in a
/// narrow pane nothing of a row is cut off at the pane's side.
#[test]
fn the_fields_lists_are_no_wider_than_the_field() {
    for name in ["at", "files", "commands", "skills"] {
        let runtime = crate::scene_in(name, (640.0, 640.0), || scenes::NOW);
        let all = runtime.elements();
        let of = |end: &str| all.iter().find(|one| one.path.ends_with(end));
        let written = all
            .iter()
            .find(|one| {
                let last = one.path.rsplit('/').next().unwrap_or_default();
                last.starts_with("written:")
            })
            .expect("the field's box");
        let list = of("/suggestions").expect("the list");
        let [x, _, w, _] = written.rect;
        let [a, _, c, _] = list.rect;
        assert!(
            a >= x - 0.5 && a + c <= x + w + 0.5,
            "{name}: {:?} {:?}",
            written.rect,
            list.rect
        );
    }
}

/// On the page of a new thread the field is in the middle: the list over it ends below the row of
/// tabs, with the row Return takes in it.
#[test]
fn the_fields_list_is_whole_in_a_low_window() {
    let mut runtime = crate::scene_in("new-thread", (900.0, 480.0), || scenes::NOW);
    runtime.click("message");
    runtime.key(KeyEvent::from(Key::Text("/".to_owned())));
    settle(&mut runtime);
    let all = runtime.elements();
    let top = |end: &str| {
        let mut found = all.iter().filter(|one| one.path.ends_with(end));
        found.next().unwrap_or_else(|| panic!("no {end}")).rect[1]
    };
    let list = top("/suggestions");
    assert!(list >= top("/panel"), "{list}");
    assert!(top("/suggestion:slash:model") >= list);
}

/// A long word, hash or link in an answer wraps in a small window, at 20 px text too.
#[test]
fn a_long_link_in_an_answer_wraps() {
    let runtime = crate::scene_in("long-words", (560.0, 640.0), || scenes::NOW);
    let all = runtime.elements();
    let link = all
        .iter()
        .find(|one| one.key.as_deref() == Some("b3") && one.path.contains("text:answer/"))
        .expect("the link's line");
    let [x, _, width, height] = link.rect;
    assert!(height > 60.0 && x + width <= 560.0, "{:?}", link.rect);
    let out: Vec<_> = runtime
        .overflow_warnings()
        .into_iter()
        .filter(|one| one.path.contains("text:answer/b"))
        .collect();
    assert!(out.is_empty(), "{out:?}");
}

/// 700 and 800 wide at 20 px text.
const NARROW: [f32; 2] = [560.0, 640.0];

/// Every button and switch of the page is inside the window, and no words run one word a line.
fn fits(runtime: &Runtime<App>, width: f32, scene: &str) {
    for one in runtime.elements().iter().filter(|one| !one.exiting) {
        let [x, _, w, h] = one.rect;
        if matches!(one.role, "button" | "switch" | "radio") && w > 0.0 {
            assert!(
                x >= -0.5 && x + w <= width + 0.5,
                "{scene} {width}: {} {:?} leaves the window",
                one.path,
                one.rect
            );
        }
        let words = one.text.as_deref().unwrap_or_default();
        assert!(
            !(one.role == "text" && words.contains(' ') && w > 0.0 && w < 90.0 && h > 50.0),
            "{scene} {width}: {words:?} has a word a line, {:?}",
            one.rect
        );
    }
}

/// The words of one row do not lie over each other.
fn rows_are_clean(runtime: &Runtime<App>, width: f32, key: &str) {
    let all = runtime.elements();
    let rows = all.iter().filter(|one| !one.exiting && one.role == "group");
    let rows: Vec<_> = rows
        .filter(|one| one.key.as_deref().is_some_and(|it| it.starts_with(key)))
        .collect();
    assert!(!rows.is_empty(), "no {key} at {width}");
    for line in rows {
        let drawn = within(&all, &line.path);
        let drawn: Vec<_> = drawn
            .iter()
            .filter(|one| one.role == "text" && !one.exiting)
            .collect();
        for (at, one) in drawn.iter().enumerate() {
            // Words that have been given no room at all are not read.
            assert!(one.rect[2] > 0.5, "{width}: {} {:?}", one.path, one.rect);
            for other in &drawn[at + 1..] {
                assert!(
                    !over(one.rect, other.rect),
                    "{width}: {} {:?} is over {} {:?}",
                    one.path,
                    one.rect,
                    other.path,
                    other.rect
                );
            }
        }
    }
}

fn narrow(scene: &str, width: f32) -> Runtime<App> {
    crate::scene_in(scene, (width, 640.0), || scenes::NOW)
}

#[test]
fn a_narrow_settings_page_keeps_its_close_button_and_its_words() {
    for width in NARROW {
        for scene in ["settings-general", "source-control"] {
            let runtime = narrow(scene, width);
            let all = runtime.elements();
            let close = all
                .iter()
                .find(|one| one.key.as_deref() == Some("close-settings"));
            assert!(close.is_some(), "{scene} {width}: no close button");
            fits(&runtime, width, scene);
        }
    }
}

#[test]
fn a_narrow_list_of_providers_and_the_page_of_one_keep_their_words() {
    for width in NARROW {
        for scene in ["settings-providers-states", "settings-provider"] {
            let runtime = narrow(scene, width);
            fits(&runtime, width, scene);
        }
        // The switch lies over the room that its line leaves at the end.
        let runtime = narrow("settings-providers-states", width);
        let all = runtime.elements();
        let rect = |key: &str| {
            let one = all.iter().find(|one| one.key.as_deref() == Some(key));
            one.expect(key).rect
        };
        let (line, switch) = (rect("provider-opencode"), rect("enable-opencode"));
        let (end, middle) = (switch[0] + switch[2], switch[1] + switch[3] / 2.0);
        assert!((line[0] + line[2] - end - 42.0).abs() < 1.0, "{width}");
        assert!((line[1] + line[3] / 2.0 - middle).abs() < 1.0, "{width}");
        for one in { all.iter() }.filter(|one| one.path.contains("/provider-opencode/")) {
            let words = one.role == "text" && one.rect[0] + one.rect[2] > switch[0];
            assert!(!words, "{width}: {:?} under the switch", one.text);
        }
    }
}

#[test]
fn a_narrow_keybindings_table_keeps_the_command_readable() {
    for width in NARROW {
        let runtime = narrow("keybindings", width);
        rows_are_clean(&runtime, width, "binding-");
        fits(&runtime, width, "keybindings");
    }
}

#[test]
fn the_appearance_cards_stay_on_a_narrow_page() {
    for width in NARROW {
        let runtime = narrow("appearance", width);
        let all = runtime.elements();
        for mode in ["System", "Light", "Dark"] {
            let word = all
                .iter()
                .find(|one| !one.exiting && one.text.as_deref() == Some(mode))
                .unwrap_or_else(|| panic!("no {mode} at {width}"));
            let [x, _, w, _] = word.rect;
            assert!(x + w <= width, "{width}: {mode} {:?}", word.rect);
        }
        fits(&runtime, width, "appearance");
    }
}

#[test]
fn a_narrow_snooze_row_keeps_its_words_apart() {
    for width in NARROW {
        let runtime = narrow("settings-threads", width);
        rows_are_clean(&runtime, width, "snooze-option-");
        fits(&runtime, width, "settings-threads");
    }
}

#[test]
fn the_head_of_a_narrow_usage_page_stays_in_the_window() {
    for width in [560.0, 640.0, 800.0] {
        let runtime = narrow("usage", width);
        fits(&runtime, width, "usage");
    }
}

#[test]
fn the_note_on_grouping_rules_wraps_on_a_narrow_page() {
    for width in NARROW {
        let runtime = narrow("project-settings", width);
        let all = runtime.elements();
        let note = all
            .iter()
            .find(|one| {
                let words = one.text.as_deref();
                words.is_some_and(|words| words.starts_with("Grouping rule decides"))
            })
            .expect("the note");
        let [x, _, w, _] = note.rect;
        assert!(x + w <= width - 16.0, "{width}: {:?}", note.rect);
    }
}

/// A row of a narrow page is the same row as of a wide one: what is being typed in or recorded
/// stays, with its caret, when the window is dragged across the width where the row folds.
#[test]
fn a_row_keeps_its_controls_in_their_places_at_every_width() {
    for (scene, key) in [("settings-threads", "snooze-"), ("keybindings", "when")] {
        let places = |width: f32| {
            let all = narrow(scene, width).elements();
            let pressed = all.iter().filter(|one| !one.exiting && one.focusable);
            let pressed = pressed.filter(|one| {
                let own = one.key.as_deref();
                own.is_some_and(|own| own.starts_with(key))
            });
            let mut paths: Vec<_> = pressed.map(|one| one.path.clone()).collect();
            paths.sort();
            paths
        };
        let wide = places(1360.0);
        assert!(!wide.is_empty(), "{scene}: nothing to press");
        assert_eq!(places(560.0), wide, "{scene}");
    }
}

/// The periods of the older history stay in one line, with what stands beside them.
#[test]
fn the_periods_of_the_older_history_stay_in_one_line() {
    for width in [400.0, 1360.0] {
        let all = narrow("settings-diagnostics-older", width).elements();
        let middle = |key: &str| {
            let found = all.iter().find(|one| one.key.as_deref() == Some(key));
            let [x, y, w, h] = found.unwrap_or_else(|| panic!("no {key} at {width}")).rect;
            assert!(
                x >= 0.0 && x + w <= width,
                "{width}: {key} leaves the window"
            );
            y + h / 2.0
        };
        let first = middle("older-window-300000");
        for key in [
            "older-window-900000",
            "older-window-1800000",
            "older-window-3600000",
            "older-checked",
            "refresh-older",
        ] {
            let at = middle(key);
            assert!(
                (at - first).abs() < 1.0,
                "{width}: {key} at {at}, not {first}"
            );
        }
    }
}

/// A long span name stays in its column and out of the cause beside it.
#[test]
fn a_long_span_name_wraps_in_its_column() {
    let runtime = crate::scene_in("settings-diagnostics", (900.0, 640.0), || scenes::NOW);
    let all = runtime.elements();
    let name = all
        .iter()
        .find(|one| {
            let words = one.text.as_deref();
            words.is_some_and(|words| words.starts_with("orchestration."))
        })
        .expect("the name");
    let [_, _, width, height] = name.rect;
    assert!(width <= 220.5 && height > 24.0, "{:?}", name.rect);
    let out: Vec<_> = runtime
        .overflow_warnings()
        .into_iter()
        .filter(|one| one.path.contains("latest-failures"))
        .collect();
    assert!(out.is_empty(), "{out:?}");
}

/// A full strip leaves the buttons in the window's corner their room: "+" is not under them.
#[test]
fn the_new_tab_button_of_a_full_strip_is_not_under_the_corners_buttons() {
    // Narrow, the smallest window, and wide with the card put away.
    for width in [800.0, 640.0, 400.0, 1200.0] {
        let mut runtime = crate::scene_in("many-tabs", (width, 640.0), || scenes::NOW);
        if width > 1000.0 {
            runtime.update(|app, _| {
                app.main_mut().expect("main").toggle_card();
            });
        }
        settle(&mut runtime);
        let all = runtime.elements();
        let rect = |key: &str| {
            let found = all.iter().find(|one| one.key.as_deref() == Some(key));
            found.unwrap_or_else(|| panic!("no {key} at {width}")).rect
        };
        let [add, corner] = [rect("new-tab"), rect("corner-buttons")];
        assert!(!over(add, corner), "{width}: {add:?} is under {corner:?}");
    }
}

/// The smallest window shows the thread: the list gives way, and comes back with the room for it.
#[test]
fn the_list_gives_way_in_the_smallest_window() {
    let mut runtime = crate::scene_in("tools", talia_native::LEAST_SIZE, || scenes::NOW);
    settle(&mut runtime);
    let hidden = |runtime: &Runtime<App>| main_of(runtime).sidebar_hidden;
    let sized = |runtime: &mut Runtime<App>, size: (f32, f32)| {
        runtime.set_viewport(size, 1.0);
        settle(runtime);
    };
    assert!(hidden(&runtime));
    let all = runtime.elements();
    let field = all.iter().find(|one| one.key.as_deref() == Some("message"));
    let [x, y, width, height] = field.expect("the message field").rect;
    assert!(width >= 140.0 && x + width <= 400.0 && y + height <= 360.0);

    // Asked for, it is there, and stays.
    runtime.click("show-sidebar");
    sized(&mut runtime, (420.0, 400.0));
    assert!(!hidden(&runtime));
    runtime.click("hide-sidebar");
    sized(&mut runtime, (900.0, 640.0));
    assert!(!hidden(&runtime), "the window hid it, not the user");

    // One that the user hid stays hidden.
    runtime.click("hide-sidebar");
    sized(&mut runtime, talia_native::LEAST_SIZE);
    sized(&mut runtime, (900.0, 640.0));
    assert!(hidden(&runtime));
}

/// The smallest window, as high as a usual one.
const SMALLEST: (f32, f32) = (400.0, 860.0);

/// The room that is left of it with the largest text, which the whole layout grows with.
const LARGE_TEXT: (f32, f32) = (320.0, 688.0);

fn sized(scene: &str, size: (f32, f32)) -> Runtime<App> {
    // Another screen than the one before.
    crate::still::forget();
    let mut runtime = crate::scene_in(scene, size, || scenes::NOW);
    settle(&mut runtime);
    runtime
}

fn smallest(scene: &str) -> Runtime<App> {
    sized(scene, SMALLEST)
}

fn place_of(runtime: &Runtime<App>, scene: &str, key: &str) -> [f32; 4] {
    let all = runtime.elements();
    let found = { all.iter() }.find(|one| !one.exiting && one.key.as_deref() == Some(key));
    found.unwrap_or_else(|| panic!("no {key} in {scene}")).rect
}

/// What has these keys is inside of what has the key `outer`, and that is in the window.
fn all_inside(scene: &str, outer: &str, keys: &[&str]) {
    let runtime = smallest(scene);
    let held = place_of(&runtime, scene, outer);
    let window = [0.0, 0.0, SMALLEST.0, SMALLEST.1];
    assert!(holds(window, held), "{scene}: {outer} {held:?}");
    for key in keys {
        let one = place_of(&runtime, scene, key);
        assert!(one[2] > 0.0, "{scene}: {key} has no width");
        assert!(holds(held, one), "{scene}: {key} {one:?} in {held:?}");
    }
}

/// Without the list a narrow window is the thread's: only a margin stays at its left, and the
/// button that brings the list back stands before the tabs.
#[test]
fn a_hidden_list_leaves_no_strip_in_the_smallest_window() {
    let mut runtime = smallest("tools");
    let panel = place_of(&runtime, "tools", "panel");
    assert!(panel[0] <= 8.5 && panel[2] >= 380.0, "{panel:?}");
    let show = place_of(&runtime, "tools", "show-sidebar");
    assert!(show[1] + show[3] <= panel[1] + 0.5, "{show:?} {panel:?}");
    for key in ["tab-strip", "corner-buttons"] {
        let other = place_of(&runtime, "tools", key);
        assert!(!over(show, other), "{show:?} is over {key} {other:?}");
    }
    let corner = place_of(&runtime, "tools", "corner-buttons");
    let middle = |[_, y, _, h]: [f32; 4]| y + h / 2.0;
    assert!((middle(show) - middle(corner)).abs() < 0.5, "{show:?}");
    let add = place_of(&runtime, "tools", "new-tab");
    assert!(!over(add, corner), "{add:?} is under {corner:?}");

    // It is pressed where it is seen, and the list is there; pressed again it is gone.
    let middle = (show[0] + show[2] / 2.0, show[1] + show[3] / 2.0);
    runtime.pointer_move(middle.0, middle.1);
    runtime.pointer_down(middle.0, middle.1);
    runtime.pointer_up(middle.0, middle.1);
    settle(&mut runtime);
    assert!(!main_of(&runtime).sidebar_hidden);
    runtime.click("hide-sidebar");
    settle(&mut runtime);
    assert!(main_of(&runtime).sidebar_hidden);
    assert!(place_of(&runtime, "tools", "panel")[0] <= 8.5);
}

/// In the lowest window too, and with the window's own buttons put away it begins at the edge.
#[test]
fn the_button_of_a_hidden_list_stands_before_the_tabs_in_a_low_window() {
    let mut runtime = crate::scene_in("tools", talia_native::LEAST_SIZE, || scenes::NOW);
    settle(&mut runtime);
    for hidden in [false, true] {
        runtime.update(move |app, _| app.set_look(HIDE_WINDOW_CONTROLS, hidden.into()));
        settle(&mut runtime);
        let show = place_of(&runtime, "tools", "show-sidebar");
        let tabs = place_of(&runtime, "tools", "tab-strip");
        let panel = place_of(&runtime, "tools", "panel");
        assert_eq!(show[0] < 40.0, hidden, "{show:?}");
        assert!(show[0] + show[2] <= tabs[0] + 0.5, "{show:?} {tabs:?}");
        assert!(show[1] + show[3] <= panel[1] + 0.5, "{show:?} {panel:?}");
        assert!(panel[0] <= 8.5 && panel[3] > 200.0, "{panel:?}");
    }
}

/// A list that the user hid: its button keeps the keyboard while the window is dragged across the
/// width where it goes from its column to the row of tabs, and back.
#[test]
fn the_button_of_a_hidden_list_keeps_the_keyboard_at_every_width() {
    let mut runtime = crate::scene_in("tools", (900.0, 640.0), || scenes::NOW);
    runtime.click("hide-sidebar");
    settle(&mut runtime);
    runtime.update(|_, tx| tx.focus("show-sidebar", true));
    settle(&mut runtime);
    for width in [900.0, 513.0, 511.0, 400.0, 640.0] {
        runtime.set_viewport((width, 640.0), 1.0);
        settle(&mut runtime);
        let all = runtime.elements();
        let focused = all.iter().find(|one| one.focused);
        let focused = focused.and_then(|one| one.key.as_deref());
        assert_eq!(focused, Some("show-sidebar"), "{width}");
    }
}

#[test]
fn the_dialogs_of_text_generators_stay_in_the_smallest_window() {
    all_inside(
        "generators-add",
        "generator-dialog",
        &[
            "generator-service-openai",
            "generator-service-custom",
            "generator-cancel",
            "generator-connect",
        ],
    );
    // No name of a service is broken: each card is as high as one line makes it.
    let runtime = smallest("generators-add");
    for service in ["openai", "openrouter", "anthropic", "custom"] {
        let key = format!("generator-service-{service}");
        let high = place_of(&runtime, "generators-add", &key)[3];
        assert!((high - 44.0).abs() < 0.5, "{key}: {high}");
    }
    all_inside(
        "generators-key-source",
        "generator-dialog",
        &["generator-key-row", "generator-connect"],
    );
    all_inside(
        "generators-use",
        "generator-dialog",
        &["generator-back", "generator-done"],
    );
    let runtime = smallest("generators-use");
    fits(&runtime, SMALLEST.0, "generators-use");
    all_inside("generators-remove", "remove-generator", &[]);
}

#[test]
fn the_head_of_a_pull_request_keeps_its_buttons_in_the_smallest_window() {
    all_inside(
        "pull-head",
        "pull-crumbs",
        &[
            "pull-repository",
            "pull-number",
            "pull-private",
            "pull-refresh",
            "pull-checkout",
            "pull-more-actions",
        ],
    );
    // What it says of its state wraps beside the sign.
    let runtime = smallest("pull-checks-methods");
    let all = runtime.elements();
    let line = place_of(&runtime, "pull-checks-methods", "pull-state-line");
    let words = { all.iter() }
        .find(|one| one.role == "text" && one.path.contains("/pull-sentence/"))
        .expect("the sentence");
    assert!(holds(line, words.rect), "{:?} in {line:?}", words.rect);
}

#[test]
fn a_drawing_is_finished_in_the_smallest_window() {
    all_inside(
        "drawing",
        "bar",
        &[
            "drawing-tools",
            "undo-drawing",
            "stroke-colors",
            "cancel-drawing",
            "done-drawing",
        ],
    );
}

#[test]
fn changed_prices_are_saved_in_the_smallest_window() {
    let keys = ["prices-close", "prices-discard", "prices-save"];
    all_inside("usage-prices", "prices-content", &keys);
    // Which machine they go to is read whole.
    let runtime = smallest("usage-prices");
    let all = runtime.elements();
    let words = { all.iter() }
        .find(|one| {
            let words = one.text.as_deref();
            words.is_some_and(|words| words.starts_with("Changes apply to"))
        })
        .expect("where they apply");
    assert!(words.rect[2] >= 160.0, "{:?}", words.rect);
}

/// The cross is in the first line, beside the name, and the head has two lines at the most.
#[test]
fn the_head_of_the_smallest_usage_page_is_low() {
    let runtime = smallest("usage");
    let bar = place_of(&runtime, "usage", "usage-bar");
    let close = place_of(&runtime, "usage", "close-usage");
    let refresh = place_of(&runtime, "usage", "usage-refresh");
    assert!(bar[3] <= 92.0, "{bar:?}");
    assert!(close[1] <= 16.0 && holds(bar, close), "{close:?}");
    assert!(holds(bar, refresh) && !over(close, refresh), "{refresh:?}");
}

/// The agent and the age of a session are not drawn over its title.
#[test]
fn the_titles_of_sessions_to_import_are_read_in_the_smallest_window() {
    let runtime = smallest("import-sessions");
    let all = runtime.elements();
    let rows = { all.iter() }.filter(|one| {
        let key = one.key.as_deref();
        key.is_some_and(|key| key.starts_with("session:"))
    });
    let mut seen = 0;
    for line in rows {
        let drawn = within(&all, &line.path);
        let drawn: Vec<_> = drawn.iter().filter(|one| one.role == "text").collect();
        for (at, one) in drawn.iter().enumerate() {
            for other in &drawn[at + 1..] {
                assert!(
                    !over(one.rect, other.rect),
                    "{:?} {:?} is over {:?} {:?}",
                    one.text,
                    one.rect,
                    other.text,
                    other.rect
                );
            }
        }
        seen += 1;
    }
    assert!(seen > 2, "{seen} sessions");
}

/// The button that reads the traces again ends where their card does, and that of the issues stands
/// beside the search, as that of the pull requests.
#[test]
fn the_buttons_that_read_again_have_their_place_in_the_smallest_window() {
    let scene = "settings-diagnostics";
    let runtime = smallest(scene);
    let card = place_of(&runtime, scene, "trace-totals");
    let again = place_of(&runtime, scene, "refresh-traces");
    let end = card[0] + card[2];
    assert!(again[0] + again[2] <= end + 0.5, "{again:?} {card:?}");

    for (scene, search, again, tools) in [
        ("issues", "issue-search", "issue-refresh", "list-tools"),
        ("pulls", "pull-search", "pulls-refresh", "list-tools"),
    ] {
        let runtime = smallest(scene);
        let [search, again, tools] =
            [search, again, tools].map(|key| place_of(&runtime, scene, key));
        assert!(over([0.0, again[1], 400.0, again[3]], search), "{again:?}");
        assert!(again[0] >= search[0] + search[2], "{again:?} {search:?}");
        assert!(tools[1] >= search[1] + search[3], "{tools:?} {search:?}");
    }
}

/// No two words, and no word and button, of what has the key `outer` lie over each other.
fn nothing_over(scene: &str, runtime: &Runtime<App>, outer: &str) {
    let all = runtime.elements();
    let held = { all.iter() }
        .find(|one| !one.exiting && one.key.as_deref() == Some(outer))
        .unwrap_or_else(|| panic!("no {outer} in {scene}"));
    let drawn = within(&all, &held.path);
    let drawn: Vec<_> = { drawn.iter() }
        .filter(|one| matches!(one.role, "text" | "button") && one.rect[2] > 0.5)
        .collect();
    assert!(drawn.len() > 1, "{scene}: {outer} is empty");
    for (at, one) in drawn.iter().enumerate() {
        assert!(
            holds(held.rect, one.rect),
            "{scene}: {} {:?}",
            one.path,
            one.rect
        );
        for other in &drawn[at + 1..] {
            // The words of a button lie on it.
            let own = other.path.starts_with(&format!("{}/", one.path))
                || one.path.starts_with(&format!("{}/", other.path));
            assert!(
                own || !over(one.rect, other.rect),
                "{scene}: {} {:?} is over {} {:?}",
                one.path,
                one.rect,
                other.path,
                other.rect
            );
        }
    }
}

/// How wide the words are drawn that begin so, in what has the key `outer`.
fn words_in(scene: &str, runtime: &Runtime<App>, outer: &str, begins: &str) -> f32 {
    let all = runtime.elements();
    let held = { all.iter() }
        .find(|one| !one.exiting && one.key.as_deref() == Some(outer))
        .unwrap_or_else(|| panic!("no {outer} in {scene}"));
    let words = { within(&all, &held.path).into_iter() }.find(|one| {
        let text = one.text.as_deref();
        one.role == "text" && text.is_some_and(|text| text.starts_with(begins))
    });
    words
        .unwrap_or_else(|| panic!("no {begins:?} in {scene}"))
        .rect[2]
}

#[test]
fn words_and_buttons_keep_apart_in_the_smallest_window() {
    for (scene, outer) in [
        ("linked-thread", "linked-bar"),
        ("appearance-import", "theme-drop"),
        ("source-control-sign-in-waiting", "app-approval"),
        ("update-remove-runtime", "install"),
        ("read-aloud", "read-bar"),
    ] {
        nothing_over(scene, &smallest(scene), outer);
    }
    // Words that are cut to almost nothing lie over nothing either.
    for (scene, outer, begins, least) in [
        ("linked-thread", "linked-bar", "On ", 90.0),
        ("appearance-import", "theme-drop", "Drop ", 120.0),
        ("read-aloud", "read-bar", "Reading aloud", 80.0),
    ] {
        let wide = words_in(scene, &smallest(scene), outer, begins);
        assert!(wide >= least, "{scene}: {begins:?} has {wide} points");
    }
    let runtime = smallest("settings-tools-attention");
    let all = runtime.elements();
    let row = { all.iter() }
        .filter_map(|one| one.key.as_deref())
        .find(|key| key.ends_with("-tracker") && key.starts_with("failed-"));
    let row = row.expect("the row of the tracker");
    nothing_over("settings-tools-attention", &runtime, row);
}

/// Who asked for changes is read beside, or over, the button that has them made.
#[test]
fn a_review_and_its_button_keep_apart_in_the_smallest_window() {
    let runtime = smallest("pull-comments");
    let all = runtime.elements();
    let fix = { all.iter() }
        .find(|one| {
            let key = one.key.as_deref();
            key.is_some_and(|key| key.starts_with("pull-fix:"))
        })
        .expect("a button");
    let (row, _) = fix.path.rsplit_once('/').expect("its row");
    for one in within(&all, row).iter().filter(|one| one.role == "text") {
        let own = one.path.starts_with(&format!("{}/", fix.path));
        assert!(
            own || !over(one.rect, fix.rect),
            "{:?} {:?} is under {:?}",
            one.text,
            one.rect,
            fix.rect
        );
    }
}

/// In a panel of 283 points the buttons at the end of the device toolbar are in it, too.
#[test]
fn the_device_toolbar_ends_in_a_narrow_panel() {
    let scene = "browser-devices";
    for size in [(900.0, 860.0), SMALLEST, LARGE_TEXT] {
        let runtime = sized(scene, size);
        let bar = place_of(&runtime, scene, scene);
        for key in ["browser-width", "browser-height", "browser-devices:close"] {
            let one = place_of(&runtime, scene, key);
            assert!(holds(bar, one), "{size:?}: {key} {one:?} leaves {bar:?}");
        }
        nothing_over(scene, &runtime, scene);
    }
}

/// The fields of a narrow device toolbar hold the sizes of large screens.
#[test]
fn four_digits_are_read_in_a_narrow_device_toolbar() {
    for size in [(900.0, 860.0), SMALLEST, LARGE_TEXT] {
        let mut runtime = sized("browser-devices", size);
        for (key, digits) in [("browser-width", "2560"), ("browser-height", "3840")] {
            runtime.click(key);
            runtime.key(KeyEvent {
                key: Key::Text("a".to_owned()),
                mods: Mods {
                    cmd: true,
                    ..Mods::default()
                },
            });
            // Without Return, which would send the size and close the fields.
            crate::enter_text(&mut runtime, digits);
            let inside = format!("/{key}");
            let all = runtime.elements();
            let field = { all.iter() }.find(|one| {
                let held = one.path.contains(&inside);
                held && one.text.as_deref() == Some(digits) && one.text_size.is_some()
            });
            let field = field.expect("what was typed");
            let wide = field.text_size.map_or(0.0, |[wide, _]| wide);
            let [left, _, right, _] = field.inset;
            let room = field.rect[2] - left - right;
            assert!(wide > 20.0 && wide <= room, "{size:?}: {wide} in {room}");
        }
    }
}

/// A pane of 288 points, as of two side by side: the ways to look at a file stand under its name, and
/// every button is in the pane, also the one more that the source has.
#[test]
fn the_head_of_a_file_is_whole_in_a_narrow_pane() {
    const BUTTONS: [&str; 5] = [
        "file-add",
        "file-open-in",
        "file-copy",
        "file-save",
        "file-explorer",
    ];
    for scene in ["file-markdown", "file-page", "file-table"] {
        let mut runtime = sized(scene, (304.0, 860.0));
        // The app knows where to save a file to, a scene does not: without it "Save file" is not there.
        runtime.update(|app, _| app.downloads = Some("/home/keeper/Downloads".into()));
        settle(&mut runtime);
        for source in [false, true] {
            if source {
                runtime.click("view-source");
                settle(&mut runtime);
                place_of(&runtime, scene, "file-wrap");
            }
            let head = place_of(&runtime, scene, "file-head");
            let steps = place_of(&runtime, scene, "file-steps");
            assert!(steps[2] > 60.0, "{scene}: the name has {}", steps[2]);
            let views = place_of(&runtime, scene, "view-source");
            assert!(views[1] >= steps[1] + steps[3], "{scene}: {views:?}");
            let mut end = steps[0] + steps[2];
            for key in BUTTONS {
                let one = place_of(&runtime, scene, key);
                assert!(holds(head, one), "{scene}: {key} {one:?} in {head:?}");
                assert!(one[0] >= end - 0.5, "{scene}: {key} begins before {end}");
                end = one[0] + one[2];
            }
        }
    }
}

/// The first message in the queue shows the keys that send it: the buttons of the others stand under
/// its own all the same.
#[test]
fn the_buttons_of_the_queue_stand_in_columns() {
    for size in [(1200.0, 860.0), SMALLEST] {
        let runtime = sized("queue", size);
        let all = runtime.elements();
        for key in ["move-up", "move-down", "send-queued", "edit-queued"] {
            let lefts: Vec<f32> = { all.iter() }
                .filter(|one| one.key.as_deref() == Some(key))
                .map(|one| one.rect[0])
                .collect();
            assert!(lefts.len() > 1, "{key}: {lefts:?}");
            let apart = lefts.iter().any(|left| (left - lefts[0]).abs() > 0.5);
            assert!(!apart, "{size:?}: {key} at {lefts:?}");
        }
    }
}

/// The path of a review thread has the width of the card, and the button goes under it.
#[test]
fn the_path_of_a_review_thread_is_read_with_the_largest_text() {
    for size in [SMALLEST, LARGE_TEXT] {
        let runtime = sized("pull-talk", size);
        let all = runtime.elements();
        let path = { all.iter() }.find(|one| one.text.as_deref() == Some("src/lamp.rs:18"));
        let path = path.expect("where the thread is");
        assert!(!path.text_cut, "{size:?}: {:?}", path.rect);
        // A longer one is cut, and has the whole line for what is left: the picture shows its end.
        let runtime = sized("pull-talk-path", size);
        let all = runtime.elements();
        let long = format!("{}:18", pull_review_scenes::LONG_PATH);
        let path = { all.iter() }.find(|one| one.text.as_deref() == Some(long.as_str()));
        let path = path.expect("where the thread is");
        assert!(path.text_cut && path.rect[2] > 200.0, "{:?}", path.rect);
    }
}

/// The sign of the default profile stands beside its name.
#[test]
fn the_default_profile_of_the_browser_is_marked_at_its_name() {
    for size in [SMALLEST, (1360.0, 860.0)] {
        let scene = "settings-browser-changed";
        let runtime = sized(scene, size);
        let all = runtime.elements();
        let row = { all.iter() }.find(|one| one.key.as_deref() == Some("browser-profile:default"));
        let row = row.expect("the profile");
        let name = within(&all, &row.path)
            .into_iter()
            .find(|one| one.role == "text");
        let [x, _, width, _] = name.expect("its name").rect;
        let badge = place_of(&runtime, scene, "browser-profile-default:default");
        let between = badge[0] - (x + width);
        assert!((0.0..=12.0).contains(&between), "{size:?}: {between}");
    }
}

/// While Shift is held a row has its buttons, and its title too.
#[test]
fn a_pull_request_keeps_its_title_beside_its_buttons_in_the_smallest_window() {
    for size in [SMALLEST, LARGE_TEXT] {
        let runtime = sized("pulls-quick", size);
        let all = runtime.elements();
        let lines = all
            .iter()
            .filter(|one| !one.exiting && one.key.as_deref() == Some("row-title"));
        let mut seen = 0;
        for line in lines {
            let title = within(&all, &line.path);
            let title = title
                .iter()
                .find(|one| one.role == "text")
                .expect("a title");
            assert!(title.rect[2] >= 60.0, "{:?} {:?}", title.text, title.rect);
            seen += 1;
        }
        assert!(seen > 2, "{seen} rows");
    }
}

/// The form is higher than the window: it is scrolled, and its buttons stay in the dialog.
#[test]
fn the_buttons_of_a_new_provider_stay_in_the_smallest_window() {
    let keys = ["add-back", "add-instance"];
    all_inside("providers-add-config", "add-provider-dialog", &keys);
}

/// The address has the whole field until the button that opens it elsewhere is there, and its words
/// stay where they begin.
#[test]
fn an_address_has_the_room_of_its_button_while_that_is_not_seen() {
    let mut runtime = smallest("browser");
    // The words' part of the field, and how much is seen of the button.
    let look = |runtime: &Runtime<App>| {
        let all = runtime.elements();
        let field = { all.iter() }
            .find(|one| one.key.as_deref() == Some("browser-address"))
            .expect("the address");
        let words = { within(&all, &field.path).into_iter() }
            .find(|one| one.key.as_deref() == Some("value"))
            .expect("its words");
        let button = { all.iter() }
            .find(|one| one.key.as_deref() == Some("browser-outside"))
            .expect("the button");
        (words.rect, button.rect, button.opacity)
    };
    let (rest, button, seen) = look(&runtime);
    assert!(seen < 0.05, "{seen}");
    assert!(over(rest, button), "{rest:?} leaves room for {button:?}");

    let [x, y, w, h] = button;
    runtime.pointer_move(x + w / 2.0, y + h / 2.0);
    settle(&mut runtime);
    let (pointed, button, seen) = look(&runtime);
    assert!(seen > 0.95, "{seen}");
    assert!(!over(pointed, button), "{pointed:?} is under {button:?}");
    assert_eq!(pointed[..2], rest[..2], "the words moved");

    runtime.pointer_leave();
    settle(&mut runtime);
    assert_eq!(look(&runtime).0, rest);
}

/// What a row is about keeps its room before the numbers, which go under it, and so do the names of
/// the columns. Every tile says its name whole.
#[test]
fn the_tables_of_diagnostics_are_read_in_the_smallest_window() {
    let scene = "settings-diagnostics";
    for size in [SMALLEST, LARGE_TEXT] {
        let runtime = sized(scene, size);
        for table in ["processes", "process-tree", "timeline-processes"] {
            nothing_over(scene, &runtime, table);
        }
        let all = runtime.elements();
        for table in ["processes", "process-tree", "timeline-processes"] {
            let held = { all.iter() }.find(|one| one.key.as_deref() == Some(table));
            let held = held.expect("a table");
            let names: Vec<_> = { within(&all, &held.path).into_iter() }
                .filter(|one| one.key.as_deref() == Some("Process"))
                .collect();
            assert!(names.len() > 1, "{table}");
            for name in names {
                assert!(name.rect[2] >= 170.0, "{table} {size:?}: {:?}", name.rect);
            }
        }
        for tile in ["total-memory", "child-processes", "read-rate"] {
            let wide = place_of(&runtime, scene, tile)[2];
            assert!(wide >= 130.0, "{tile} {size:?}: {wide}");
        }
    }
}

/// The bar that finds words in a thread keeps to its own pane, with a field to type in.
#[test]
fn the_bar_that_finds_in_a_thread_stays_in_a_narrow_pane() {
    for size in [(900.0, 640.0), SMALLEST, LARGE_TEXT] {
        let runtime = sized("thread-find", size);
        let pane = place_of(&runtime, "thread-find", "panel");
        let bar = place_of(&runtime, "thread-find", "thread-find");
        assert!(holds(pane, bar), "{size:?}: {bar:?} leaves {pane:?}");
        let field = place_of(&runtime, "thread-find", "thread-find-field");
        assert!(field[2] >= 80.0 && holds(bar, field), "{size:?}: {field:?}");
    }
    let mut runtime = three_side_by_side();
    let main = runtime.state.main_mut().expect("the main screen");
    let left = main.pane_of("t1").expect("a pane");
    main.focus_pane(left);
    main.set_config(&serde_json::json!({"threadFind": true, "settings": {}}));
    assert!(main.open_find(scenes::NOW));
    settle(&mut runtime);
    let all = runtime.elements();
    let bar = { all.iter() }.find(|one| one.key.as_deref() == Some("thread-find"));
    let bar = bar.expect("the bar").rect;
    let mut panes = { all.iter() }.filter(|one| one.key.as_deref() == Some("panel"));
    assert!(
        panes.any(|one| holds(one.rect, bar)),
        "{bar:?} is in no pane"
    );
}

/// The branch goes under the machine and the kind of checkout before it is cut to its sign.
#[test]
fn a_new_thread_says_its_branch_in_the_smallest_window() {
    for size in [SMALLEST, LARGE_TEXT] {
        let runtime = sized("spread", size);
        nothing_over("spread", &runtime, "strip-line");
        let branch = place_of(&runtime, "spread", "base-branch");
        assert!(branch[2] >= 60.0, "{size:?}: {branch:?}");
    }
}

/// With its files shown the diff keeps the width of a narrow tab: they stand over it. In a wide one
/// they are beside it.
#[test]
fn the_files_of_a_narrow_diff_stand_over_it() {
    let places = |size| {
        let runtime = sized("diff-tree", size);
        let body = place_of(&runtime, "diff-tree", "diff-body");
        let files = place_of(&runtime, "diff-tree", "diff-tree");
        let diff = place_of(&runtime, "diff-tree", "diff-files");
        assert!(holds(body, files) && holds(body, diff), "{size:?}");
        assert!(!over(files, diff), "{files:?} {diff:?}");
        (body, files, diff)
    };
    let (body, files, diff) = places(SMALLEST);
    assert!((diff[2] - body[2]).abs() < 0.5, "{diff:?} in {body:?}");
    assert!(
        files[3] <= 200.5 && diff[3] >= files[3],
        "{files:?} {diff:?}"
    );
    let (_, files, diff) = places((1360.0, 860.0));
    assert!(files[0] >= diff[0] + diff[2] - 0.5, "{files:?} {diff:?}");
}

/// What a search found is read whole at the foot; keys that have no room beside it are left out.
#[test]
fn the_foot_of_a_search_says_what_was_found_in_the_smallest_window() {
    for size in [SMALLEST, LARGE_TEXT] {
        let runtime = sized("content-search", size);
        let all = runtime.elements();
        let foot = { all.iter() }.find(|one| one.key.as_deref() == Some("foot"));
        let foot = foot.expect("the foot");
        let said = { within(&all, &foot.path).into_iter() }.find(|one| {
            let words = one.text.as_deref();
            one.role == "text" && words.is_some_and(|words| words.starts_with("3 results"))
        });
        let said = said.expect("what was found").rect;
        let keys = place_of(&runtime, "content-search", "hints");
        assert!(holds(foot.rect, said) && said[3] < 20.0, "{said:?}");
        assert!(holds(foot.rect, keys) && !over(said, keys), "{keys:?}");
    }
}

/// With the largest text the address has a line of its own, and is read.
#[test]
fn an_address_is_read_with_the_largest_text() {
    for size in [SMALLEST, LARGE_TEXT] {
        let runtime = sized("browser", size);
        let row = place_of(&runtime, "browser", "browser-row");
        let address = place_of(&runtime, "browser", "browser-address-room");
        assert!(address[2] >= 120.0, "{size:?}: {address:?}");
        for other in ["browser-moves", "browser-float-button"] {
            let other = place_of(&runtime, "browser", other);
            assert!(holds(row, other) && !over(address, other), "{other:?}");
        }
        assert!(holds(row, address), "{address:?} leaves {row:?}");
    }
}

/// A tab that names its profile has the address on a line of its own sooner, with the name before it.
#[test]
fn an_address_beside_a_long_profile_is_read_too() {
    for size in [LARGE_TEXT, SMALLEST, (900.0, 860.0), (1100.0, 860.0)] {
        let runtime = sized("browser-profile", size);
        let place = |key: &str| place_of(&runtime, "browser-profile", key);
        let (row, field) = (place("browser-row"), place("browser-field"));
        let profile = place("browser-profile");
        assert!(field[2] >= 100.0, "{size:?}: {field:?}");
        for other in ["browser-moves", "browser-float-button"] {
            let other = place(other);
            assert!(holds(row, other), "{size:?}: {other:?} leaves {row:?}");
            assert!(!over(field, other) && !over(profile, other), "{other:?}");
        }
        assert!(
            holds(row, field) && holds(row, profile),
            "{size:?}: {row:?}"
        );
        assert!(!over(field, profile), "{field:?} and {profile:?}");
    }
}

/// The address of the scene is read to its end, its port too, and whether it has a line of its own.
fn reads_its_port(runtime: &Runtime<App>, width: f32, named: bool) -> bool {
    const ADDRESS: &str = "http://localhost:65535/";
    let scene = "browser-profile";
    let room = place_of(runtime, scene, "browser-field");
    let all = runtime.elements();
    let field = { all.iter() }.find(|one| {
        let held = one.path.contains("/browser-field");
        held && one.text.as_deref() == Some(ADDRESS) && one.text_size.is_some()
    });
    let field = field.expect("the address");
    let wide = field.text_size.map_or(0.0, |[wide, _]| wide);
    let [left, _, right, _] = field.inset;
    assert!(wide > 100.0, "{width}: the address is {wide} wide");
    assert!(
        wide <= field.rect[2] - left - right && holds(room, field.rect),
        "{width}: {wide} in {:?}, in {room:?}",
        field.rect
    );
    assert_eq!(runtime.find("browser-profile").is_some(), named);
    if named {
        let profile = place_of(runtime, scene, "browser-profile");
        assert!(
            !over(room, profile) && profile[2] >= 48.0,
            "{width}: {profile:?}"
        );
    }
    room[1] >= place_of(runtime, scene, "browser-moves")[1] + 24.0
}

/// People run several servers on ports next to each other: "localhost:65" would be another one.
#[test]
fn the_port_of_an_address_is_whole_at_every_width() {
    let mut runtime = sized("browser-profile", (1360.0, 860.0));
    // The button of a recording is there too.
    let folder = tempfile::tempdir().expect("a folder");
    runtime.state.downloads = Some(folder.path().to_owned());
    let at = |runtime: &mut Runtime<App>, width: f32, named: bool| {
        runtime.set_viewport((width, 860.0), 1.0);
        runtime.update(|_, _| ());
        settle(runtime);
        let panel = place_of(runtime, "browser-profile", "browser-row")[2];
        (panel, reads_its_port(runtime, width, named))
    };
    // With the long name of its profile, and as the one of new tabs, which needs no name.
    for (named, least) in [(true, 524.0), (false, 406.0)] {
        let default = if named { "default" } else { "p-1" };
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            main.keep_preference(profiles::DEFAULT, default.into());
        });
        let alone = (0..=17_u8).map(|step| 360.0 + f32::from(step) * 20.0);
        let beside = (0..=18_u8).map(|step| 900.0 + f32::from(step) * 50.0);
        let seen: Vec<_> = { alone.chain(beside) }
            .map(|width| at(&mut runtime, width, named))
            .collect();
        assert!(runtime.find("browser-record").is_some());
        // Narrow panels and wide ones were among them, with two lines and with one.
        assert!(seen.iter().any(|(panel, _)| *panel < 300.0), "{seen:?}");
        for (panel, two) in &seen {
            assert_eq!(*two, *panel < least, "{panel}: {seen:?}");
        }
        assert!(seen.iter().any(|(_, two)| !two), "{seen:?}");
    }
    // The button that says the time of a recording is wider.
    runtime.click("browser-record");
    for width in [400.0, 440.0, 480.0, 500.0, 1300.0, 1360.0, 1400.0, 1600.0] {
        at(&mut runtime, width, false);
    }
}

#[test]
fn small_pages_keep_their_words_in_the_smallest_window() {
    for size in [SMALLEST, LARGE_TEXT] {
        nothing_over(
            "archive-empty",
            &sized("archive-empty", size),
            "archive-ways",
        );
        let runtime = sized("start-lookup", size);
        let all = runtime.elements();
        let hint = { all.iter() }.find(|one| one.key.as_deref() == Some("lookup-said"));
        let hint = hint.expect("the hint");
        for words in within(&all, &hint.path) {
            assert!(holds(hint.rect, words.rect), "{:?}", words.rect);
        }
        let held = [0.0, 0.0, size.0, size.1];
        assert!(holds(held, hint.rect), "{:?}", hint.rect);
        fits(&sized("access-new-link", size), size.0, "access-new-link");
    }
}

/// In the dialog's usual width the presets of an access link stand beside the words.
#[test]
fn the_presets_of_an_access_link_go_under_the_words_only_without_room() {
    let scene = "access-new-link";
    let runtime = sized(scene, (1360.0, 860.0));
    let all = runtime.elements();
    let dialog = { all.iter() }.find(|one| one.key.as_deref() == Some("create-pairing-link"));
    let inside = within(&all, &dialog.expect("the dialog").path);
    let words = { inside.iter() }
        .find(|one| one.role == "text" && one.text.as_deref() == Some("Permissions"));
    let words = words.expect("the words").rect;
    let preset = place_of(&runtime, scene, "preset");
    // In the middle of the words' two paragraphs, so only the sides tell.
    assert!(
        preset[0] >= words[0] + words[2],
        "{preset:?} is under {words:?}"
    );
}

/// What an agent may do is read under the field of a side chat, in the panel of a usual window and
/// in the smallest one.
#[test]
fn a_side_chat_says_its_access_in_a_narrow_panel() {
    for size in [(1000.0, 700.0), SMALLEST, LARGE_TEXT] {
        crate::still::forget();
        let mut runtime = crate::scene_in("turns", size, || scenes::NOW);
        crate::forks::side_faults::open_aside(&mut runtime);
        settle(&mut runtime);
        nothing_over("turns", &runtime, "side-line");
        let all = runtime.elements();
        let access = { all.iter() }.find(|one| one.key.as_deref() == Some("side-access"));
        let access = access.expect("the access");
        let words = { within(&all, &access.path).into_iter() }
            .find(|one| one.role == "text")
            .expect("its words");
        assert!(words.rect[2] >= 50.0, "{size:?}: {:?}", words.rect);
        assert!(holds(access.rect, words.rect), "{size:?}: {:?}", words.rect);
    }
}

/// The row with the keyboard is in view, and keeps it, when the window is dragged across the width
/// where the files go over the diff. In a low tab they take no more than half.
#[test]
fn the_files_of_a_diff_keep_the_keyboard_at_every_width() {
    // So low that the last file is out of view once the files are over the diff.
    let low = 300.0;
    let last = "src/signal.rs";
    let mut runtime = sized("diff-tree", (1360.0, low));
    runtime.update(|_, tx| tx.focus_in("diff-tree", last, true));
    settle(&mut runtime);
    for width in [1360.0, 400.0, 1360.0, 400.0] {
        runtime.set_viewport((width, low), 1.0);
        settle(&mut runtime);
        let all = runtime.elements();
        let focused = all.iter().find(|one| one.focused);
        let focused = focused.unwrap_or_else(|| panic!("nothing has the keyboard at {width}"));
        assert_eq!(focused.label.as_deref(), Some(last), "{width}");
        let files = place_of(&runtime, "diff-tree", "diff-tree");
        assert!(holds(files, focused.rect), "{width}: {:?}", focused.rect);
        let body = place_of(&runtime, "diff-tree", "diff-body");
        if width < 500.0 {
            assert!(files[3] <= body[3] / 2.0 + 0.5, "{files:?} of {body:?}");
        }
    }
}

/// The times of "Snooze" beside or below the menu of a row that was pressed here: the words with
/// their widths, the box of the submenu and the row it belongs to.
type Times = (Vec<(String, f32)>, [f32; 4], [f32; 4]);

fn times(runtime: &Runtime<App>) -> Times {
    let all = runtime.elements();
    let of = |end: &str| {
        let mut found = { all.iter() }.filter(|one| !one.exiting && one.path.ends_with(end));
        found.next().unwrap_or_else(|| panic!("no {end}"))
    };
    let list = of("-Snooze-sub-menu");
    let words = { within(&all, &list.path).into_iter() }
        .filter(|one| one.role == "text")
        .filter_map(|one| Some((one.text.clone()?, one.rect[2])))
        .collect();
    (words, list.rect, of("-Snooze").rect)
}

fn snoozing(width: f32, x: f32, size: u8) -> Runtime<App> {
    let home = tempfile::tempdir().expect("a folder");
    let folder = home.path().to_path_buf();
    let mut runtime = crate::scene_with(folder, "snooze", (width, 860.0), || scenes::NOW);
    runtime.state.set_look("fontSizeInterface", json!(size));
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_row_menu("t5", PointerPress { x, y: 290.0 }, scenes::NOW);
    main.show_submenu(Submenu::Snooze, true);
    settle(&mut runtime);
    runtime
}

/// A submenu without room beside its row opens below it, at its full width.
#[test]
fn a_submenu_keeps_its_words_in_a_narrow_window() {
    for size in [16, 20] {
        let (whole, beside, row) = times(&snoozing(1400.0, 120.0, size));
        assert!(whole.len() > 6, "{whole:?}");
        assert!(beside[0] >= row[0] + row[2] - 0.5, "{beside:?} {row:?}");
        for x in [20.0, 120.0, 390.0] {
            let runtime = snoozing(400.0, x, size);
            let (words, list, row) = times(&runtime);
            let at = format!("{size} px at {x}: {list:?}, row {row:?}");
            assert_eq!(words.len(), whole.len(), "{at}");
            for ((word, wide), (_, full)) in words.iter().zip(&whole) {
                assert!(wide + 0.5 >= *full, "{at}: {word:?} {wide} of {full}");
            }
            let window = 400.0 / runtime.zoom();
            assert!(list[0] >= 7.5 && list[0] + list[2] <= window - 7.5, "{at}");
            // Its own row stays in sight.
            assert!(!over(list, row), "{at}");
        }
    }
}

/// The keys do the same as where it opens beside its row.
#[test]
fn a_submenu_below_its_row_has_the_same_keys() {
    let mut runtime = snoozing(400.0, 120.0, 16);
    let open = |runtime: &Runtime<App>| {
        let all = runtime.elements();
        all.iter()
            .any(|one| !one.exiting && one.path.ends_with("-Snooze-sub-menu"))
    };
    let focused = |runtime: &Runtime<App>| {
        let all = runtime.elements();
        let found = all.iter().find(|one| one.focused);
        found.map(|one| one.path.clone()).unwrap_or_default()
    };
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.show_submenu(Submenu::Snooze, false);
    });
    settle(&mut runtime);
    // The first press only shows where the keyboard is.
    for _ in 0..12 {
        if !focused(&runtime).ends_with("-Snooze") {
            runtime.key(KeyEvent::from(Key::Down));
            settle(&mut runtime);
        }
    }
    let at = focused(&runtime);
    assert!(at.ends_with("-Snooze"), "the keyboard is at {at:?}");
    for back in [Key::Left, Key::Escape] {
        runtime.key(KeyEvent::from(Key::Right));
        settle(&mut runtime);
        assert!(open(&runtime));
        assert!(focused(&runtime).contains("Snooze-sub"), "{back:?}");
        runtime.key(KeyEvent::from(back.clone()));
        settle(&mut runtime);
        assert!(!open(&runtime), "{back:?}");
        assert!(focused(&runtime).ends_with("Snooze"), "{back:?}");
    }
}

/// What a line of the filters opens does not lie over that line.
#[test]
fn a_list_of_the_filters_leaves_its_line_in_sight() {
    for (scene, line, list) in [
        ("pulls-filter-labels", "/pulls-labels", "/pull-submenu"),
        ("issues-filter-labels", "/filter-labels", "/issue-submenu"),
    ] {
        let runtime = crate::scene_in(scene, (400.0, 860.0), || scenes::NOW);
        let all = runtime.elements();
        let of = |end: &str| {
            let found = all.iter().find(|one| one.path.ends_with(end));
            found.unwrap_or_else(|| panic!("no {end}")).rect
        };
        let (line, list) = (of(line), of(list));
        assert!(!over(list, line), "{scene}: {list:?} over {line:?}");
        assert!(list[0] >= 0.0 && list[0] + list[2] <= 400.0, "{list:?}");
    }
}

/// A list that is longer than the window scrolls inside it, and the keys reach its last line.
#[test]
fn a_long_list_of_the_filters_ends_inside_a_low_window() {
    // Of pull requests ten labels are kept at most, of issues twenty.
    for (scene, list, last) in [
        (
            "pulls-filter-labels",
            "/pull-submenu",
            "/pull-label:sign 09",
        ),
        ("issues-filter-labels", "/issue-submenu", "/label:sign 19"),
    ] {
        let mut runtime = crate::scene_in(scene, (400.0, 600.0), || scenes::NOW);
        let main = runtime.state.main_mut().expect("the main screen");
        // The list has what is picked too.
        for at in 0..20 {
            let label = format!("sign {at:02}");
            match scene {
                "pulls-filter-labels" => main.toggle_pull_label(&label),
                _ => main.toggle_issue_label(&label),
            }
        }
        settle(&mut runtime);
        let of = |runtime: &Runtime<App>, end: &str| {
            let all = runtime.elements();
            let found = all.iter().find(|one| one.path.ends_with(end));
            found.unwrap_or_else(|| panic!("no {end}")).rect
        };
        let shown = of(&runtime, list);
        assert!(shown[1] >= 0.0 && shown[1] + shown[3] <= 600.0, "{shown:?}");
        let below = of(&runtime, last);
        assert!(!holds(shown, below), "{scene}: the list is not too long");
        let focused = |runtime: &Runtime<App>| {
            let all = runtime.elements();
            let found = all.iter().find(|one| one.focused);
            found.map(|one| one.path.clone()).unwrap_or_default()
        };
        // From the search field on.
        let mut passed = Vec::new();
        for _ in 0..30 {
            passed.push(focused(&runtime));
            if !focused(&runtime).ends_with(last) {
                runtime.key(KeyEvent::from(Key::Down));
                settle(&mut runtime);
            }
        }
        let at = focused(&runtime);
        assert!(
            at.ends_with(last),
            "{scene}: the keyboard was at {passed:#?}"
        );
        let line = of(&runtime, last);
        assert!(holds(of(&runtime, list), line), "{scene}: {line:?}");
    }
}

/// The list lies over the lines below its own: a second press on that line puts it away.
#[test]
fn a_second_press_on_a_line_of_the_filters_puts_its_list_away() {
    for (scene, line, list) in [
        ("pulls-filter-labels", "pulls-labels", "pull-submenu"),
        ("issues-filter-labels", "filter-labels", "issue-submenu"),
    ] {
        let mut runtime = crate::scene_in(scene, (400.0, 860.0), || scenes::NOW);
        for open in [false, true, false] {
            runtime.click(line);
            settle(&mut runtime);
            assert_eq!(runtime.find(list).is_some(), open, "{scene}");
        }
        let all = runtime.elements();
        let focused = all.iter().find(|one| one.focused).expect("the keyboard");
        assert!(focused.path.ends_with(line), "{scene}: {}", focused.path);
    }
}

/// The keyboard gets from the search field of every such list to its lines, and a letter typed
/// before narrows them.
#[test]
fn the_down_arrow_goes_from_the_search_of_a_list_to_its_first_line() {
    for (scene, field, typed, first) in [
        (
            "pulls-filter-labels",
            "pull-pick-search",
            "",
            "pull-label:bug",
        ),
        (
            "pulls-filter-labels",
            "pull-pick-search",
            "lam",
            "pull-label:lamp",
        ),
        ("issues-filter-labels", "issue-pick-search", "", "label:bug"),
        (
            "issues-filter-labels",
            "issue-pick-search",
            "lam",
            "label:lamp",
        ),
        ("issue-labels", "issue-pick-search", "", "label:bug"),
    ] {
        let mut runtime = crate::scene_in(scene, (1200.0, 860.0), || scenes::NOW);
        runtime.click(field);
        settle(&mut runtime);
        for letter in typed.chars() {
            runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
        }
        settle(&mut runtime);
        runtime.key(KeyEvent::from(Key::Down));
        settle(&mut runtime);
        let all = runtime.elements();
        let focused = all.iter().find(|one| one.focused);
        let at = focused.map(|one| one.path.as_str()).unwrap_or_default();
        assert!(at.ends_with(&format!("/{first}")), "{scene}: {at}");
    }
}

/// What had another part of its row over it, or ran out of what holds it, in a narrow window or
/// pane: each row's words apart, and all of it inside.
#[test]
fn nothing_in_a_narrow_row_lies_over_its_neighbour() {
    for (scene, size, rows) in [
        (
            "access-network",
            (400.0, 860.0),
            &["reachable", "endpoint-0", "endpoint-1"][..],
        ),
        (
            "access-network",
            (1100.0, 740.0),
            &["reachable", "endpoint-0", "endpoint-1"],
        ),
        (
            "pull-help-right",
            (1100.0, 740.0),
            &["pull-labels-row", "pull-body-head"],
        ),
        ("file-large-line", (1100.0, 740.0), &["file-preview"]),
        ("device-slow", (1100.0, 740.0), &["device-says"]),
        ("two-servers-browser", (1100.0, 740.0), &["browser-strip"]),
    ] {
        let runtime = sized(scene, size);
        let all = runtime.elements();
        let all: Vec<_> = all.into_iter().filter(|one| !one.exiting).collect();
        for key in rows {
            let held = all.iter().find(|one| one.key.as_deref() == Some(key));
            let held = held.unwrap_or_else(|| panic!("no {key} in {scene}"));
            let drawn = within(&all, &held.path);
            let drawn = drawn.iter().filter(|one| one.role == "text");
            let drawn: Vec<_> = drawn.collect();
            assert!(!drawn.is_empty(), "no words in {key} of {scene}");
            for (at, one) in drawn.iter().enumerate() {
                let [x, _, w, _] = one.rect;
                let [left, _, across, _] = held.rect;
                assert!(
                    w > 0.5 && x >= left - 0.5 && x + w <= left + across + 0.5,
                    "{scene}: {} {:?} leaves {:?}",
                    one.path,
                    one.rect,
                    held.rect
                );
                for other in &drawn[at + 1..] {
                    assert!(
                        !over(one.rect, other.rect),
                        "{scene}: {} {:?} is over {} {:?}",
                        one.path,
                        one.rect,
                        other.path,
                        other.rect
                    );
                }
            }
        }
    }
}

/// The middle of what has this key, from top to bottom.
fn middle(runtime: &Runtime<App>, scene: &str, key: &str) -> f32 {
    let [_, y, _, h] = place_of(runtime, scene, key);
    y + h / 2.0
}

/// A small thing that belongs to another keeps to its line: the eye to the field of a secret, the
/// arrow of a notice to its last button.
#[test]
fn a_small_sign_does_not_stand_alone_on_a_line() {
    let runtime = sized("beside-cards", (1100.0, 740.0));
    let (field, eye) = ("typed", "reveal");
    let apart = middle(&runtime, "beside-cards", field) - middle(&runtime, "beside-cards", eye);
    assert!(apart.abs() < 2.0, "the eye is {apart} from its field");
    for (scene, button) in [
        ("offline-details-unapproved", "retry"),
        ("offline-banner", "retry"),
    ] {
        for size in [(400.0, 860.0), (580.0, 740.0), (1100.0, 740.0)] {
            let runtime = sized(scene, size);
            let apart = middle(&runtime, scene, button) - middle(&runtime, scene, "pill-line");
            assert!(
                apart.abs() < 2.0,
                "{scene} {size:?}: the arrow is {apart} away"
            );
        }
    }
}

/// The dots of the colors stand in lines of the same number.
#[test]
fn no_color_of_an_icon_is_left_alone_on_a_line() {
    for (scene, start) in [
        ("project-icon-picker", "color-"),
        ("thread-group-edit", "group-color-"),
    ] {
        for size in [(400.0, 860.0), (1100.0, 740.0)] {
            let runtime = sized(scene, size);
            let all = runtime.elements();
            let dots = all.iter().filter(|one| !one.exiting);
            let dots =
                dots.filter(|one| one.key.as_deref().is_some_and(|key| key.starts_with(start)));
            let mut lines: Vec<(f32, usize)> = Vec::new();
            for dot in dots {
                assert!(
                    dot.rect[0] + dot.rect[2] <= size.0,
                    "{scene} {:?}",
                    dot.rect
                );
                match lines.last_mut() {
                    Some((y, count)) if (*y - dot.rect[1]).abs() < 1.0 => *count += 1,
                    _ => lines.push((dot.rect[1], 1)),
                }
            }
            let (_, first) = lines.first().expect("dots");
            let (_, last) = lines.last().expect("dots");
            assert!(first - last <= lines.len(), "{scene} {size:?}: {lines:?}");
        }
    }
}

/// The time of a limit goes under its words where both have no room, and stays beside them else.
#[test]
fn the_time_of_a_limit_leaves_its_words_their_room() {
    for (wide, under) in [(400.0, true), (1100.0, false)] {
        let runtime = sized("events", (wide, 860.0));
        let all = runtime.elements();
        let sign = { all.iter() }.find(|one| one.key.as_deref() == Some("error-sign"));
        let (title, _) = sign
            .expect("a sign")
            .path
            .rsplit_once('/')
            .expect("a title");
        let (head, _) = title.rsplit_once('/').expect("a head");
        let words = { within(&all, title).into_iter() }.find(|one| one.role == "text");
        let words = words.expect("words").rect;
        let inside = within(&all, head);
        let time = { inside.into_iter() }
            .find(|one| one.role == "text" && !one.path.starts_with(&format!("{title}/")));
        let time = time.expect("a time").rect;
        assert!(!over(words, time), "{wide}: {words:?} {time:?}");
        assert_eq!(
            time[1] >= words[1] + words[3] - 1.0,
            under,
            "{wide}: {words:?} {time:?}"
        );
        assert!(words[3] < 75.0, "{wide}: more than three lines, {words:?}");
    }
}

/// The cross of a failed update stands at the end of its row.
#[test]
fn the_cross_of_a_failed_update_is_at_the_edge_of_its_row() {
    let scene = "machines-behind-running";
    let runtime = sized(scene, (1100.0, 740.0));
    let all = runtime.elements();
    let ends = |one: &ElementInfo| one.rect[0] + one.rect[2];
    let cross = all.iter().find(|one| {
        let key = one.key.as_deref().unwrap_or_default();
        key.starts_with("machine-") && key.ends_with("-dismiss-update")
    });
    let cross = cross.expect("a cross");
    let row = all.iter().rfind(|one| {
        let key = one.key.as_deref().unwrap_or_default();
        key.starts_with("machine:") && cross.path.starts_with(&format!("{}/", one.path))
    });
    let row = row.expect("its row");
    assert!(
        ends(row) - ends(cross) < 24.0,
        "{:?} in {:?}",
        cross.rect,
        row.rect
    );
}

/// The buttons of a card are as high as every other on a card, and stay in it and beside each other.
#[test]
fn the_buttons_of_a_card_stay_on_it_in_one_line_in_the_smallest_window() {
    for (scene, card, buttons) in [
        ("secret", "secret", &["decline", "save"][..]),
        ("secret-fields", "secret", &["decline", "save"]),
        ("mcp-sign-in", "mcp-sign-in", &["begin"]),
        (
            "cite-comment",
            "citation",
            &["citation-cancel", "citation-save", "citation-send"],
        ),
        (
            "diff-comment",
            "diff-comment-new",
            &["comment-cancel", "comment-quote", "comment-done"],
        ),
        (
            "file-comment",
            "diff-comment-new",
            &["comment-cancel", "comment-quote", "comment-done"],
        ),
        (
            "pull-help-lines",
            "pull-line-new",
            &["pull-line-cancel", "pull-line-agent", "pull-line-add"],
        ),
        (
            "pull-guide-comment",
            "pull-guide-new",
            &[
                "pull-guide-add",
                "pull-guide-ask-lines",
                "pull-guide-cancel",
            ],
        ),
        ("issue-comment", "issue-composer", &["issue-send"]),
        (
            "workflows-run-asks",
            "workflow-asks-ship",
            &["workflow-choice-Ship", "workflow-choice-Hold"],
        ),
        ("pull-talk", "pull-next", &["pull-merge", "pull-methods"]),
        ("pull-branch", "pull-next", &["pull-auto", "pull-methods"]),
        (
            "pull-head",
            "pull-next",
            &["pull-head-approve", "pull-merge", "pull-methods"],
        ),
        (
            "pull-talk",
            "pull-more-row",
            &["pull-copy-link", "pull-do:close"],
        ),
        (
            "pull-talk",
            "pull-thread-actions",
            &["pull-reply:t1", "pull-resolve:t1"],
        ),
        ("pull-talk", "pull-composer", &["pull-send"]),
        ("pull-talk", "pull-composer", &["pull-comment-close"]),
        (
            "pull-rewrite",
            "pull-title-saving",
            &["pull-title-cancel", "pull-title-save"],
        ),
        (
            "pull-rewrite",
            "pull-body-saving",
            &["pull-body-cancel", "pull-body-save"],
        ),
        ("pull-reviewers-ask", "pull-labels-row", &["pull-labels"]),
        (
            "pull-checks-runs",
            "pull-merging",
            &["pull-do:approve-workflows"],
        ),
        ("pull-description", "pull-description", &["pull-body-more"]),
        ("pull-comments", "pull-conversation", &["pull-full:c1"]),
        (
            "pull-stack",
            "pull-stack-buttons",
            &["pull-stack-merge", "pull-stack-arm"],
        ),
        ("pull-guide", "pull-stop-foot", &["pull-stop-on"]),
        (
            "pull-artifacts",
            "pull-artifacts-pages",
            &["pull-artifacts-previous", "pull-artifacts-next"],
        ),
        ("pulls-signed-out", "pull-tiles", &["pull-sign-in-settings"]),
        ("access-mcp", "mcp-actions", &["mcp-close", "mcp-next"]),
        (
            "access-mcp-connect",
            "mcp-actions",
            &["mcp-back", "mcp-done"],
        ),
        ("access-mcp-connect", "primary", &["hand-over"]),
        ("access-mcp-connect", "another-way-row", &["another-way"]),
        ("add-elsewhere", "add-files", &["add-files-all"]),
        ("browser-empty", "browser-empty", &["browser-open-url"]),
        (
            "browser-empty",
            "browser-card:localhost:5173",
            &["browser-server:localhost:5173"],
        ),
        (
            "browser-file",
            "browser-notice",
            &["browser-file:open", "browser-file:download"],
        ),
        (
            "browser-files",
            "browser-files:answers",
            &["browser-files:cancel", "browser-files:choose"],
        ),
        (
            "browser-files",
            "browser-download:d1",
            &["browser-download:save:d1"],
        ),
        (
            "browser-mark",
            "browser-mark-buttons",
            &[
                "browser-mark-cancel",
                "browser-mark-add",
                "browser-mark-send",
            ],
        ),
        (
            "browser-sign-in",
            "browser-sign-in",
            &["browser-sign-in:dismiss", "browser-sign-in:accept"],
        ),
        (
            "commit",
            "commit-dialog-foot",
            &["commit-cancel", "commit-submit"],
        ),
        ("connect-device-waits", "notice-1", &["other", "action"]),
        (
            "connect-route-add",
            "route-of-account",
            &["add-route-of-account"],
        ),
        ("connect-route-add", "pairing", &["connect"]),
        ("connect-route-add", "pairing", &["cancel-pairing"]),
        (
            "device-tools",
            "device-front-actions",
            &["device-terminate", "device-relaunch"],
        ),
        (
            "device-tools",
            "device-section:Location",
            &["device-preset-trigger", "device-locate"],
        ),
        (
            "device-tools",
            "device-section:Permissions",
            &["device-grant", "device-revoke"],
        ),
        ("devices-none", "device-none", &["device-refresh"]),
        ("devices-setup", "device-setup-page", &["device-next"]),
        (
            "devices",
            "device-actions",
            &["device-refresh", "device-stop-all"],
        ),
        (
            "devices",
            "device-row:emulator-5554",
            &["device-stop:emulator-5554"],
        ),
        (
            "guest-labs",
            "guest-links-account",
            &["guest-links-sign-in"],
        ),
        (
            "guest-link",
            "guest-actions",
            &["guest-cancel", "guest-create"],
        ),
        ("guest-link-made", "guest-link", &["guest-copy"]),
        (
            "guest-messages",
            "answers",
            &["guest-dismiss", "guest-send"],
        ),
        ("handoff-card", "handoff", &["not-now", "move"]),
        ("link-asked", "link", &["decline", "review"]),
        ("link-asked", "link-asked", &["cancel", "answer-link"]),
        ("mcp-sign-in-dialog", "footer", &["cancel", "finish"]),
        ("pairing-over-ssh", "replace", &["replace-cancel"]),
        ("pairing-over-ssh", "replace", &["replace-confirm"]),
        ("release-about", "about-version", &["release-check"]),
        (
            "release-about-newer",
            "about-version",
            &["release-downloads"],
        ),
        (
            "scheduled-webhook-live",
            "webhook-fields",
            &["webhook-copy", "webhook-rotate"],
        ),
        (
            "settings-tools-sign-in",
            "mcp-page",
            &["mcp-open", "mcp-copy"],
        ),
        (
            "settings-tools-sign-in",
            "mcp-sign-in-buttons",
            &["mcp-sign-in-cancel", "mcp-sign-in-finish"],
        ),
        (
            "settings-secrets-add",
            "Secret provider",
            &["secret-cancel", "secret-save"],
        ),
        ("sign-in", "sign-in", &["sign-in-open", "sign-in-copy"]),
        ("sign-in", "sign-in", &["sign-in-continue"]),
        (
            "sign-in",
            "sign-in-foot",
            &["sign-in-cancel", "sign-in-close"],
        ),
        (
            "updates-machines",
            "updates-card",
            &["updates-close", "updates-when-done", "updates-go"],
        ),
        (
            "usage-prices",
            "prices-buttons",
            &["prices-close", "prices-discard", "prices-save"],
        ),
    ] {
        let runtime = smallest(scene);
        let all = runtime.elements();
        let held = { all.iter() }
            .find(|one| one.key.as_deref() == Some(card))
            .unwrap_or_else(|| panic!("no {card} in {scene}"));
        let places = buttons.iter().map(|key| {
            let found = { within(&all, &held.path).into_iter() }
                .find(|one| one.key.as_deref() == Some(key))
                .unwrap_or_else(|| panic!("no {key} in {scene}"));
            assert!(
                holds(held.rect, found.rect),
                "{scene}: {key} {:?}",
                found.rect
            );
            assert_eq!(found.rect[3], 28.0, "{scene}: {key}");
            found.rect
        });
        let places: Vec<_> = places.collect();
        for two in places.windows(2) {
            assert_eq!(two[0][1], two[1][1], "{scene}: two lines {places:?}");
            assert!(two[0][0] + two[0][2] <= two[1][0], "{scene}: {places:?}");
        }
    }
}

/// "Stop" goes when the run ends: the line of the title is as high without it.
#[test]
fn a_button_beside_the_title_of_a_run_does_not_make_its_line_higher() {
    let scene = "workflows-paused";
    let runtime = sized(scene, (1100.0, 800.0));
    let line = place_of(&runtime, scene, "workflow-title");
    let stop = place_of(&runtime, scene, "workflow-stop");
    assert_eq!(stop[3], 28.0);
    assert!(line[3] <= 20.5, "{line:?}");
    let middle = |at: [f32; 4]| at[1] + at[3] / 2.0;
    assert!(
        (middle(line) - middle(stop)).abs() < 1.5,
        "{line:?} {stop:?}"
    );
}

/// The box under a line of the guide is whole, its right edge too, where the line scrolls sideways.
#[test]
fn the_comment_box_of_the_guide_is_not_cut_in_the_smallest_window() {
    let scene = "pull-guide-comment";
    let runtime = smallest(scene);
    let excerpt = place_of(&runtime, scene, "pull-excerpt-scroll:0");
    let card = place_of(&runtime, scene, "pull-guide-new");
    assert!(holds(excerpt, card), "{card:?} in {excerpt:?}");
}

/// "Edit title" and "Edit description" come with the right to write, and the second goes while the
/// words are rewritten or folded away: their lines are as high without them.
#[test]
fn the_edit_buttons_of_a_pull_request_do_not_make_their_lines_higher() {
    let (with, without) = ("pull-description", "pull-talk");
    let (editable, plain) = (smallest(with), smallest(without));
    for (line, button) in [
        ("pull-title", "pull-title-edit"),
        ("pull-body-head", "pull-body-edit"),
    ] {
        let high = place_of(&editable, with, line);
        let edit = place_of(&editable, with, button);
        assert_eq!(edit[3], 28.0, "{button}");
        assert!(
            (high[3] - place_of(&plain, without, line)[3]).abs() < 0.5,
            "{line} {high:?}"
        );
        let middle = |at: [f32; 4]| at[1] + at[3] / 2.0;
        assert!(
            (middle(high) - middle(edit)).abs() < 1.5,
            "{high:?} {edit:?}"
        );
    }
}

/// "Remove icon" goes with the icon: what is under its line stays where it is.
#[test]
fn the_button_that_removes_the_icon_of_a_group_moves_nothing_when_it_goes() {
    let scene = "thread-group-icon";
    let mut runtime = smallest(scene);
    assert_eq!(place_of(&runtime, scene, "group-icon-remove")[3], 28.0);
    let before = place_of(&runtime, scene, "group-icon-preview");
    runtime.click("group-icon-remove");
    settle(&mut runtime);
    assert!(runtime.find("group-icon-remove").is_none());
    let after = place_of(&runtime, scene, "group-icon-preview");
    assert!((before[1] - after[1]).abs() < 0.5, "{before:?} {after:?}");
}

/// Two buttons of a notice that have no room beside its title go under it together: neither is
/// alone on a line, closed and opened.
#[test]
fn the_last_two_buttons_of_a_notice_stay_together() {
    for scene in ["offline-banner", "offline-banner-dark", "offline-long"] {
        let mut runtime = sized(scene, (400.0, 860.0));
        crate::stands(&mut runtime);
        for is_open in [false, true] {
            if is_open {
                runtime.click("pill-line");
                crate::stands(&mut runtime);
            }
            let apart = middle(&runtime, scene, "pair-again") - middle(&runtime, scene, "retry");
            assert!(apart.abs() < 2.0, "{scene}, open {is_open}: {apart} apart");
            buttons_of_the_pill(&runtime, scene);
        }
    }
}

/// The same where the notice stands over a card, with all of its words.
#[test]
fn the_last_two_buttons_of_a_notice_over_a_card_stay_together() {
    for scene in ["offline-secret", "offline-link", "offline-link-dark"] {
        let mut runtime = sized(scene, (400.0, 860.0));
        crate::stands(&mut runtime);
        let apart = middle(&runtime, scene, "pair-again") - middle(&runtime, scene, "retry");
        assert!(apart.abs() < 2.0, "{scene}: {apart} apart");
        buttons_of_the_pill(&runtime, scene);
    }
}

/// Where the parts of a bar have no room for the names of their accounts, a list under it has them.
#[test]
fn three_accounts_are_named_on_a_narrow_usage_page() {
    for scene in ["usage-limits-three", "usage-limits-three-dark"] {
        let runtime = sized(scene, (400.0, 860.0));
        let all = runtime.elements();
        let cards: Vec<_> = { all.iter() }
            .filter(|one| {
                let key = one.key.as_deref().unwrap_or_default();
                !one.exiting && key.starts_with("usage-card-claudeAgent-")
            })
            .collect();
        assert_eq!(cards.len(), 2, "{scene}: the session and the week");
        for card in cards {
            let words: Vec<&str> = { within(&all, &card.path).into_iter() }
                .filter_map(|one| one.text.as_deref())
                .collect();
            for name in ["Work", "Spare", "Night"] {
                let told = words.iter().any(|one| one.contains(name));
                assert!(told, "{scene}: {name} in {words:?}");
            }
        }
    }
}

/// The search of "Add provider" is wide enough to read what is typed, and its buttons are whole.
#[test]
fn the_search_for_an_agent_has_room_in_a_narrow_window() {
    let scene = "providers-add-registry";
    for (width, beside) in [(400.0, false), (1_360.0, true)] {
        let runtime = sized(scene, (width, 860.0));
        let [search, manual, local] = ["registry-search", "registry-manual", "registry-local"]
            .map(|key| place_of(&runtime, scene, key));
        assert!(search[2] >= 199.0, "{width}: {search:?}");
        assert_eq!(manual[1] < search[1] + search[3], beside, "{width}");
        // Never one of them alone under the field.
        assert!((manual[1] - local[1]).abs() < 0.5, "{width}");
        let row = place_of(&runtime, scene, "registry-search-row");
        for one in [search, manual, local] {
            assert!(holds(row, one), "{width}: {one:?} in {row:?}");
        }
    }
}

/// The two buttons that play a sound stand beside each other under the choice, and apart from it.
#[test]
fn the_sounds_of_a_snapshot_are_not_crowded_in_a_narrow_window() {
    for scene in ["snapshot-settings", "snapshot-settings-dark"] {
        let runtime = sized(scene, (400.0, 1_100.0));
        let [silent, whoosh, click] = [
            "snap-shot-silent",
            "snap-shot-play-whoosh",
            "snap-shot-play-click",
        ]
        .map(|key| place_of(&runtime, scene, key));
        assert!((whoosh[1] - click[1]).abs() < 0.5, "{whoosh:?} {click:?}");
        assert!(click[0] - (whoosh[0] + whoosh[2]) >= 7.5);
        assert!(whoosh[1] - (silent[1] + silent[3]) >= 7.5, "{silent:?}");
    }
}

/// The dialog that links a machine keeps off the window's edges as the others do, and the list of
/// machines begins at its button.
#[test]
fn the_dialog_of_a_link_keeps_to_its_place() {
    let scene = "link-one";
    let runtime = sized(scene, (400.0, 860.0));
    let card = place_of(&runtime, scene, "link-dialog");
    assert!(card[0] >= 15.5 && card[0] + card[2] <= 384.5, "{card:?}");
    let scene = "link-one-list";
    let runtime = sized(scene, (1_100.0, 740.0));
    let card = place_of(&runtime, scene, "link-dialog");
    let first = place_of(&runtime, scene, "link-machine-option-env-tower");
    assert!(first[0] >= card[0], "{first:?} beside {card:?}");
}

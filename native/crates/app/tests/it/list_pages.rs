//! The pages of issues and of pull requests around their rows: one bar and one heading for both.

use rune::{ElementInfo, Runtime};
use talia_native::app::App;
use talia_native::{SIZE, scenes};
use talia_native_parts::values::TIP_WAIT;

use crate::{FRAME, scene_in, settle};

fn at(name: &str, wide: f32) -> Runtime<App> {
    scene_in(name, (wide, SIZE.1), || scenes::NOW)
}

fn found(runtime: &Runtime<App>, is: impl Fn(&ElementInfo) -> bool) -> [f32; 4] {
    let mut all = runtime.elements().into_iter();
    all.find(|one| !one.exiting && is(one)).expect("it").rect
}

fn of(runtime: &Runtime<App>, key: &str) -> [f32; 4] {
    found(runtime, |one| one.key.as_deref() == Some(key))
}

/// The same place in both, in whole points.
fn round(rect: [f32; 4]) -> [i32; 4] {
    #[expect(clippy::cast_possible_truncation, reason = "points of a window")]
    rect.map(|one| one.round() as i32)
}

const WIDTHS: [f32; 3] = [SIZE.0, 900.0, 400.0];

#[test]
fn the_search_and_its_button_stand_at_the_same_place_on_both_pages() {
    for wide in WIDTHS {
        let (issues, pulls) = (at("issues", wide), at("pulls", wide));
        let bar = [of(&issues, "list-bar"), of(&pulls, "list-bar")].map(round);
        assert_eq!(bar[0], bar[1], "{wide}");
        let begin = [of(&issues, "issue-search"), of(&pulls, "pull-search")].map(round);
        assert_eq!(begin[0][..2], begin[1][..2], "{wide}");
        assert_eq!(begin[0][3], begin[1][3], "{wide}");
        // The buttons are in one line, and no wider than the bar.
        for (runtime, again) in [(&issues, "issue-refresh"), (&pulls, "pulls-refresh")] {
            let (tools, bar) = (of(runtime, "list-tools"), of(runtime, "list-bar"));
            assert!(tools[3] < 33.0, "{wide}: {tools:?}");
            let again = of(runtime, again);
            assert!(again[0] + again[2] <= bar[0] + bar[2] - 19.5, "{again:?}");
        }
    }
}

/// What a page's list has over it, besides the search.
const BARS: [(&str, [&str; 6]); 2] = [
    (
        "issues-narrowed",
        [
            "issue-search",
            "issue-sort",
            "issue-filters",
            "saved-views",
            "issue-tracker",
            "issue-refresh",
        ],
    ),
    (
        "pulls-narrowed",
        [
            "pull-search",
            "pull-sort",
            "pull-filters",
            "saved-views",
            "pull-host",
            "pulls-refresh",
        ],
    ),
];

#[test]
fn the_bar_goes_from_two_lines_to_one_and_never_between_them() {
    for (name, [search, .., view, host, again]) in BARS {
        let list = if search == "issue-search" {
            "issue-list"
        } else {
            "pull-list"
        };
        let list = of(&at(name, SIZE.0), list)[2];
        // What else is in the window; the list has the rest.
        let beside = SIZE.0 - list;
        let mut lines = [0, 0];
        let near = (0..30_u8).map(|step| 680.0 + 2.0 * f32::from(step));
        let narrower = (0..15_u8).map(|step| 384.0 + 20.0 * f32::from(step));
        for list in near.chain(narrower) {
            let wide = beside + list;
            let runtime = at(name, wide);
            let all = [search, "list-tools", view, host, again, "list-bar"];
            let [search, tools, view, host, again, bar] = all.map(|key| of(&runtime, key));
            assert!(tools[3] < 33.0, "{name}, {wide}: {tools:?}");
            let middle = |rect: [f32; 4]| rect[1] + rect[3] / 2.0;
            assert!(
                (middle(again) - middle(search)).abs() < 1.0,
                "{name}, {wide}"
            );
            let end = bar[0] + bar[2] - 19.5;
            assert!(again[0] + again[2] <= end, "{name}, {wide}: {again:?}");
            assert!(view[0] + view[2] <= host[0], "{name}, {wide}: {view:?}");
            let one = (middle(tools) - middle(search)).abs() < 1.0;
            if one {
                assert!(search[2] >= 223.5, "{name}, {wide}: {search:?}");
                assert!(host[0] + host[2] <= again[0], "{name}, {wide}: {host:?}");
            }
            lines[usize::from(one)] += 1;
        }
        assert!(lines.iter().all(|seen| *seen > 0), "{name}: {lines:?}");
    }
}

#[test]
fn a_long_view_and_a_chosen_host_stay_in_the_smallest_window() {
    for (name, keys) in BARS {
        let runtime = at(name, 400.0);
        let bar = of(&runtime, "list-bar");
        let [search, .., again] = keys.map(|key| of(&runtime, key));
        assert!(again[1] < search[1] + search[3], "{name}: {again:?}");
        let tools = of(&runtime, "list-tools");
        assert!(tools[3] < 33.0, "{name}: {tools:?}");
        for key in keys {
            let it = of(&runtime, key);
            let inside = it[0] >= bar[0] + 19.5 && it[0] + it[2] <= bar[0] + bar[2] - 19.5;
            assert!(inside, "{name}, {key}: {it:?} {bar:?}");
        }
    }
}

#[test]
fn the_name_of_a_view_gives_way_before_that_of_a_host() {
    let host = |wide: f32| {
        let runtime = at("pulls-narrowed", wide);
        let name = found(&runtime, |one| {
            one.path.contains("/pull-host") && one.text.as_deref() == Some("GitHub")
        });
        name[2]
    };
    let whole = host(1900.0);
    for wide in [SIZE.0, 960.0, 700.0, 640.0, 400.0] {
        assert!((host(wide) - whole).abs() < 0.5, "{wide}: {}", host(wide));
    }
}

#[test]
fn the_keyboard_stays_where_it_is_while_the_window_changes_its_width() {
    for (name, keys) in BARS {
        for key in keys {
            let mut runtime = at(name, SIZE.0);
            if key == keys[0] {
                runtime.click(key);
            } else {
                runtime.update(|_, tx| tx.focus(key, true));
            }
            settle(&mut runtime);
            let has = |runtime: &Runtime<App>| {
                let mut all = runtime.elements().into_iter();
                // The search has its key around the field.
                all.any(|one| one.focused && one.path.split('/').any(|part| part == key))
            };
            assert!(has(&runtime), "{name}: {key}");
            for wide in [900.0, 400.0, SIZE.0] {
                runtime.set_viewport((wide, SIZE.1), 1.0);
                settle(&mut runtime);
                assert!(has(&runtime), "{name}: {key} at {wide}");
            }
        }
    }
}

#[test]
fn refresh_says_its_name_under_the_pointer() {
    for (name, key, words) in [
        ("issues", "issue-refresh", "Refresh issues"),
        ("pulls", "pulls-refresh", "Refresh pull requests"),
    ] {
        let mut runtime = at(name, SIZE.0);
        let (x, y) = runtime.find(key).expect(key);
        runtime.pointer_move(x, y);
        runtime.frame(FRAME);
        runtime.frame(FRAME);
        runtime.frame(f64::from(TIP_WAIT) + 0.05);
        let said = runtime.help_tooltip().map(|(text, _)| text);
        assert_eq!(said, Some(words), "{key}");
    }
}

#[test]
fn the_first_heading_looks_the_same_on_both_pages() {
    for wide in WIDTHS {
        let heading = |name, key: &str| {
            let runtime = at(name, wide);
            round(found(&runtime, |one| {
                one.key.as_deref().is_some_and(|held| held.starts_with(key))
            }))
        };
        let (issues, pulls) = (heading("issues", "group:"), heading("pulls", "pull-group:"));
        assert_eq!(issues[2..], pulls[2..], "{wide}");
        assert_eq!(issues[0], pulls[0], "{wide}");
        assert_eq!(issues[3], 28);
    }
}

#[test]
fn the_name_of_a_group_stands_over_the_titles_of_its_rows() {
    for (name, heading, title) in [
        ("issues", "/group:", "The lamp stays dark after a power cut"),
        ("pulls", "/pull-group:", "Keep the lamp's state on disk"),
    ] {
        let runtime = at(name, SIZE.0);
        let words = found(&runtime, |one| {
            one.path.contains(heading) && one.text.is_some()
        });
        let title = found(&runtime, |one| one.text.as_deref() == Some(title));
        assert!((words[0] - title[0]).abs() < 1.0, "{words:?} {title:?}");
    }
}

#[test]
fn the_rows_are_as_high_on_both_pages_and_as_far_from_each_other() {
    let high = |runtime: &Runtime<App>, start: &str| {
        let rows = runtime.elements().into_iter().filter(|one| {
            let key = one.key.as_deref();
            !one.exiting && one.role == "link" && key.is_some_and(|key| key.starts_with(start))
        });
        rows.map(|one| one.rect).collect::<Vec<_>>()
    };
    for (wide, pull) in [(SIZE.0, 61.0), (400.0, 82.0)] {
        for (name, start, tall) in [
            ("issues", "issue:", 61.0),
            ("pulls", "pull:", pull),
            ("pulls-stack-open", "pull:", pull),
        ] {
            let rows = high(&at(name, wide), start);
            assert!(rows.len() > 1, "{name}, {wide}: {rows:?}");
            assert!(
                rows.iter().all(|row| (row[3] - tall).abs() < 0.1),
                "{rows:?}"
            );
            // Under one heading, and in an unfolded stack.
            let near = rows.windows(2).any(|two| {
                let apart = two[1][1] - two[0][1];
                (apart - tall - 1.0).abs() < 0.1
            });
            assert!(near, "{name}, {wide}: {rows:?}");
        }
    }
}

#[test]
fn a_label_without_room_is_counted_on_both_pages() {
    for (name, wide, words) in [
        ("issues-trackers", 780.0, "1 more label: lamp"),
        (
            "pulls-labels-folded",
            820.0,
            "4 more labels: lamp, harbour, docs, stale",
        ),
        ("pulls-labels-folded", SIZE.0, "2 more labels: docs, stale"),
        // Beside the buttons that Shift shows there is room for one less.
        (
            "pulls-quick-labels",
            1100.0,
            "3 more labels: harbour, docs, stale",
        ),
    ] {
        assert!(crate::pulls::says(&at(name, wide), words), "{name}, {wide}");
    }
    assert!(!crate::pulls::says(&at("issues", SIZE.0), "more label"));
}

/// What is in this line of every row, and nothing of it over another or past the line's end.
fn lines_are_clean(runtime: &Runtime<App>, line: &str, about: &str) {
    let all = runtime.elements();
    let end = format!("/{line}");
    let lines: Vec<_> = { all.iter() }
        .filter(|one| !one.exiting && one.path.ends_with(&end))
        .collect();
    assert!(lines.len() > 2, "{about}: {} of {line}", lines.len());
    for one in lines {
        let inside = format!("{}/", one.path);
        let drawn: Vec<_> = { all.iter() }
            .filter(|part| part.path.starts_with(&inside) && part.rect[2] > 0.0)
            .filter(|part| matches!(part.role, "text" | "icon"))
            // Under the pointer a button takes the place of the time, and only one of the two is seen.
            .filter(|part| part.opacity * part.layer_opacity > 0.01)
            .collect();
        for (at, part) in drawn.iter().enumerate() {
            let [x, _, wide, _] = part.rect;
            let words = &part.text;
            assert!(
                x >= one.rect[0] - 0.5 && x + wide <= one.rect[0] + one.rect[2] + 0.5,
                "{about}: {words:?} {:?} leaves {:?}",
                part.rect,
                one.rect
            );
            for other in &drawn[at + 1..] {
                let [from, _, across, _] = other.rect;
                assert!(
                    x + wide <= from + 0.5 || from + across <= x + 0.5,
                    "{about}: {words:?} {:?} is over {:?} {:?}",
                    part.rect,
                    other.text,
                    other.rect
                );
            }
        }
    }
}

#[test]
fn nothing_in_the_line_of_a_rows_author_lies_over_something_else() {
    for wide in [288.0, 320.0, 400.0, 580.0, 700.0, 820.0, 1100.0, SIZE.0] {
        for name in [
            "issues-trackers",
            "pulls-labels-folded",
            "pulls-quick-labels",
        ] {
            lines_are_clean(&at(name, wide), "row-who", &format!("{name}, {wide}"));
        }
    }
}

#[test]
fn nothing_in_the_third_line_of_a_narrow_row_lies_over_something_else() {
    for wide in [288.0, 320.0, 400.0, 580.0] {
        for name in ["pulls-labels-folded", "pulls-quick-labels"] {
            lines_are_clean(&at(name, wide), "row-state", &format!("{name}, {wide}"));
        }
    }
}

#[test]
fn under_the_pointer_a_rows_button_lies_over_nothing() {
    for (wide, line) in [
        (288.0, "row-state"),
        (400.0, "row-state"),
        (SIZE.0, "row-who"),
    ] {
        let mut runtime = at("pulls-labels-folded", wide);
        let [x, y, _, high] = of(&runtime, &crate::pulls::row(44));
        runtime.pointer_move(x + 60.0, y + high / 2.0);
        settle(&mut runtime);
        let seen = |runtime: &Runtime<App>, words: &str| {
            let mut all = runtime.elements().into_iter();
            all.any(|one| {
                let inside = one.path.contains("/pull-need:") && one.path.contains("#44");
                inside && one.text.as_deref() == Some(words) && one.opacity > 0.9
            })
        };
        assert!(seen(&runtime, "Review"), "{wide}");
        lines_are_clean(&runtime, line, &format!("the pointer on a row, {wide}"));
    }
}

#[test]
fn a_very_narrow_row_keeps_its_time_whole() {
    let times = |wide: f32| {
        let runtime = at("issues-trackers", wide);
        let all = runtime.elements().into_iter();
        let all = all.filter(|one| !one.exiting && one.path.contains("/row-who/"));
        let times = all.filter(|one| {
            one.text
                .as_deref()
                .is_some_and(|text| text.ends_with("ago"))
        });
        times.map(|one| one.rect[2]).collect::<Vec<_>>()
    };
    let whole = times(SIZE.0);
    assert_eq!(whole.len(), 6, "{whole:?}");
    assert_eq!(times(288.0), whole);
}

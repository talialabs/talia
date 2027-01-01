//! The long lists of issues and of pull requests build only the rows that are near, and nobody
//! should see, hear or feel it.

use rune::{Key, KeyEvent, Mods, Runtime};
use serde_json::Value;
use talia_native::app::App;
use talia_native::app::issues::{self, Dropdown, Sub};
use talia_native::app::pages::Page;
use talia_native::app::pulls;
use talia_native::{SIZE, issues_scenes, pulls_scenes, scenes};
use talia_native_client::pull_list::Sort;

use crate::{scene, scene_in, settle};

/// The scene, its scrolling part, and how the keys of its rows begin.
const LISTS: [(&str, &str, &str); 2] = [
    ("issues-long", "issue-list", "issue:"),
    ("pulls-long", "pull-list", "pull:"),
];
/// How many rows each of them has.
const ALL: usize = 200;

/// The rows that are built, from top to bottom, with where they begin and end.
fn rows(runtime: &Runtime<App>, start: &str) -> Vec<(String, f32, f32)> {
    let all = runtime.elements().into_iter();
    let all = all.filter(|one| !one.exiting && one.role == "link");
    let rows = all.filter_map(|one| {
        let key = one.key.filter(|key| key.starts_with(start))?;
        Some((key, one.rect[1], one.rect[1] + one.rect[3]))
    });
    let mut rows: Vec<_> = rows.collect();
    rows.sort_by(|a, b| a.1.total_cmp(&b.1));
    rows
}

fn sight(runtime: &Runtime<App>, list: &str) -> (f32, f32) {
    let list = { runtime.elements().into_iter() }.find(|one| one.key.as_deref() == Some(list));
    let [_, y, _, high] = list.expect("the list").rect;
    (y, y + high)
}

fn first_seen(runtime: &Runtime<App>, list: &str, start: &str) -> (String, f32) {
    let (top, _) = sight(runtime, list);
    let mut rows = rows(runtime, start).into_iter();
    let (key, from, _) = rows.find(|(_, _, to)| *to > top + 1.0).expect("a row");
    (key, from)
}

fn scroll(runtime: &mut Runtime<App>, by: f32) {
    runtime.wheel(SIZE.0 * 0.6, SIZE.1 * 0.6, by);
    settle(runtime);
}

/// What a person sees has no hole, neither between two rows nor at an edge that is not an end of
/// the list. `first` and `last` are its ends.
fn no_hole(
    runtime: &Runtime<App>,
    (name, list, start): (&str, &str, &str),
    (first, last): (&str, &str),
) {
    // At most a heading of 40 points is between two.
    const MOST: f32 = 42.0;
    let (top, end) = sight(runtime, list);
    let all = rows(runtime, start);
    let seen = all.iter().filter(|(_, from, to)| *to > top && *from < end);
    let seen: Vec<_> = seen.collect();
    assert!(seen.len() > 5, "{name}: {seen:?}");
    for two in seen.windows(2) {
        assert!(two[1].1 - two[0].2 < MOST, "{name}: {two:?}");
    }
    let (upper, lower) = (seen[0], seen[seen.len() - 1]);
    assert!(
        upper.0 == first || upper.1 - top < MOST,
        "{name}: nothing over {upper:?}"
    );
    assert!(
        lower.0 == last || end - lower.2 < MOST,
        "{name}: nothing under {lower:?}"
    );
}

/// The key of the last row.
fn last_row(name: &str) -> String {
    let mut runtime = scene(name);
    let (_, list, start) = LISTS.into_iter().find(|one| one.0 == name).expect("a list");
    scroll(&mut runtime, -100_000.0);
    let (_, end) = sight(&runtime, list);
    let (key, _, to) = rows(&runtime, start).pop().expect("a row");
    assert!(to <= end, "{name}: {key}");
    key
}

#[test]
fn only_the_rows_that_are_near_are_built_and_every_one_is_reached() {
    // In the narrow window a pull request has a third line.
    let wide = [SIZE.0, 400.0];
    for (wide, which) in wide.into_iter().flat_map(|wide| LISTS.map(|it| (wide, it))) {
        let (name, _, start) = which;
        let last = last_row(name);
        let mut runtime = scene_in(name, (wide, SIZE.1), || scenes::NOW);
        let built = rows(&runtime, start);
        assert!((8..ALL / 2).contains(&built.len()), "{name}: {built:?}");
        let ends = (built[0].0.as_str(), last.as_str());
        let mut met = std::collections::BTreeSet::new();
        for _ in 0..60 {
            no_hole(&runtime, which, ends);
            met.extend(rows(&runtime, start).into_iter().map(|(key, ..)| key));
            runtime.wheel(wide * 0.6, SIZE.1 * 0.6, -400.0);
            settle(&mut runtime);
        }
        assert_eq!(met.len(), ALL, "{name}");
    }
}

#[test]
fn in_the_middle_of_a_flick_there_is_no_hole() {
    for which in LISTS {
        let (name, _, start) = which;
        let last = last_row(name);
        let mut runtime = scene(name);
        let first = rows(&runtime, start).swap_remove(0).0;
        for _ in 0..30 {
            runtime.wheel(SIZE.0 * 0.6, SIZE.1 * 0.6, -300.0);
            runtime.frame(crate::FRAME);
            no_hole(&runtime, which, (&first, &last));
        }
    }
}

#[test]
fn tab_goes_on_to_rows_that_were_not_built_and_the_list_follows() {
    for (name, list, start) in LISTS {
        let mut runtime = scene(name);
        let last = rows(&runtime, start).pop().expect("a row").0;
        let focused = |runtime: &Runtime<App>| {
            let all = runtime.elements().into_iter();
            { all }
                .find(|one| one.focused)
                .map(|one| (one.key, one.rect))
        };
        let mut past = false;
        for _ in 0..900 {
            runtime.key(KeyEvent {
                key: Key::Tab,
                mods: Mods::default(),
            });
            settle(&mut runtime);
            let Some((Some(key), [_, y, _, high])) = focused(&runtime) else {
                continue;
            };
            if past && key.starts_with(start) {
                assert_ne!(key, last);
                let (top, end) = sight(&runtime, list);
                assert!(y >= top - 1.0 && y + high <= end + 1.0, "{name}: {key} {y}");
                break;
            }
            past |= key == last;
        }
        assert!(past, "{name}: Tab never came to {last}");
        let key = focused(&runtime).and_then(|(key, _)| key);
        assert!(key.is_some_and(|key| key.starts_with(start)), "{name}");
    }
}

#[test]
fn a_list_is_where_it_was_after_another_page() {
    for (name, list, start) in LISTS {
        let page = if name == "issues-long" {
            Page::Issues
        } else {
            Page::Pulls
        };
        let mut runtime = scene(name);
        scroll(&mut runtime, -6000.0);
        let before = first_seen(&runtime, list, start);
        runtime.update(|app, _| app.main_mut().expect("main").back_from_page());
        settle(&mut runtime);
        runtime.update(|app, _| app.main_mut().expect("main").open_page(page));
        settle(&mut runtime);
        assert_eq!(first_seen(&runtime, list, start), before, "{name}");
    }
}

#[test]
fn a_list_is_where_it_was_once_the_page_beside_it_is_closed() {
    for (name, list, start) in LISTS {
        let mut runtime = scene(name);
        scroll(&mut runtime, -3000.0);
        let (before, _) = first_seen(&runtime, list, start);
        runtime.update(|app, _| {
            let main = app.main_mut().expect("main");
            if name == "issues-long" {
                let listing = main.issues.listing().expect("a list");
                let one = listing.entries[3].clone();
                main.select_issue(&one);
            } else {
                let one = main.pulls.groups()[0].entries[3].clone();
                main.select_pull(&one);
            }
        });
        settle(&mut runtime);
        runtime.update(|app, _| {
            let main = app.main_mut().expect("main");
            if name == "issues-long" {
                main.close_issue();
            } else {
                main.close_chosen_pull();
            }
        });
        settle(&mut runtime);
        assert_eq!(first_seen(&runtime, list, start).0, before, "{name}");
    }
}

#[test]
fn a_screen_reader_hears_the_place_of_a_row_among_all() {
    for (name, _, start) in LISTS {
        let mut runtime = scene(name);
        let item = format!("item:{start}");
        let places = |runtime: &Runtime<App>| {
            let nodes = runtime.accessibility_tree().nodes;
            let keyed = nodes.iter().filter_map(|(_, node)| {
                let key = node.author_id()?;
                key.starts_with(&item).then_some(node)
            });
            let places = keyed.map(|node| node.position_in_set().expect("its place"));
            // The box of the rows has the number, and AccessKit counts from 0.
            let size = { nodes.iter() }.find_map(|(_, node)| {
                let key = node.author_id()?;
                let rows = key.starts_with("issue-rows:") || key.starts_with("pull-rows:");
                rows.then(|| node.size_of_set())
            });
            assert_eq!(size, Some(Some(ALL)), "{name}");
            places.collect::<std::collections::BTreeSet<_>>()
        };
        assert_eq!(places(&runtime).first(), Some(&0), "{name}");
        for _ in 0..40 {
            scroll(&mut runtime, -400.0);
        }
        assert_eq!(places(&runtime).last(), Some(&(ALL - 1)), "{name}");
    }
}

/// The list is read again, and has these changes.
fn read_again(runtime: &mut Runtime<App>, name: &str, change: impl Fn(&mut Vec<Value>)) {
    let main = runtime.state.main_mut().expect("main");
    if name == "issues-long" {
        main.load_issues(true);
        let mut rows = issues_scenes::long_entries();
        change(&mut rows);
        issues_scenes::answer(main, "issues.list", Ok(issues_scenes::listing(rows)));
    } else {
        main.refresh_pulls();
        issues_scenes::answer(main, "pullRequests.invalidate", Ok(Value::Null));
        pulls_scenes::answer_with(main, |involvement| {
            let mut listing = pulls_scenes::long_listing(involvement);
            change(listing["entries"].as_array_mut().expect("the rows"));
            listing
        });
    }
    settle(runtime);
}

fn new_row(rows: &mut Vec<Value>) {
    let mut row = rows[0].clone();
    if row["number"].is_u64() {
        row["number"] = 7000.into();
        row["url"] = "https://github.com/Harbour/Lighthouse/pull/7000".into();
    } else {
        row["key"] = "7000".into();
        row["displayKey"] = "#7000".into();
        row["url"] = "https://github.com/Harbour/Lighthouse/issues/7000".into();
    }
    row["createdAt"] = "2027-01-01T09:30:00.000Z".into();
    row["updatedAt"] = "2027-01-01T09:30:00.000Z".into();
    rows.insert(0, row);
}

/// The list without groups of its own, where there is such an order.
fn flat(runtime: &mut Runtime<App>, name: &str) {
    if name == "pulls-long" {
        let main = runtime.state.main_mut().expect("main");
        main.set_pull_sort(Sort::Updated);
        settle(runtime);
    }
}

#[test]
fn what_is_new_is_seen_in_a_list_at_its_top_and_moves_nothing_further_down() {
    for (name, list, start) in LISTS {
        let mut runtime = scene(name);
        flat(&mut runtime, name);
        let (_, at) = first_seen(&runtime, list, start);
        read_again(&mut runtime, name, new_row);
        let (key, from) = first_seen(&runtime, list, start);
        assert!(key.contains("7000"), "{name}: {key}");
        assert!((from - at).abs() < 1.0, "{name}: {from}, not {at}");

        let mut runtime = scene(name);
        flat(&mut runtime, name);
        scroll(&mut runtime, -3000.0);
        let before = first_seen(&runtime, list, start);
        read_again(&mut runtime, name, new_row);
        assert_eq!(first_seen(&runtime, list, start), before, "{name}");
    }
}

#[test]
fn another_order_begins_at_the_top() {
    for down in [0.0, -3000.0] {
        let mut runtime = scene("pulls-long");
        flat(&mut runtime, "pulls-long");
        let (_, list, start) = LISTS[1];
        let first = first_seen(&runtime, list, start);
        for sort in [Sort::Oldest, Sort::Updated] {
            scroll(&mut runtime, down);
            let main = runtime.state.main_mut().expect("main");
            main.set_pull_sort(sort);
            settle(&mut runtime);
            let now = first_seen(&runtime, list, start);
            assert!((now.1 - first.1).abs() < 1.0, "{down}: {now:?}");
        }
        assert_eq!(first_seen(&runtime, list, start), first, "{down}");

        // For issues the server orders them. With a list of "Filters" open the old rows stay until
        // the answer is there.
        for open in [false, true] {
            let mut runtime = scene("issues-long");
            let (_, list, start) = LISTS[0];
            let first = first_seen(&runtime, list, start);
            scroll(&mut runtime, down);
            let main = runtime.state.main_mut().expect("main");
            if open {
                main.toggle_issue_menu(Dropdown::Filters);
                main.open_issue_sub(Sub::State);
            }
            main.toggle_issue_label("lamp");
            settle(&mut runtime);
            read_again(&mut runtime, "issues-long", |_| ());
            assert_eq!(first_seen(&runtime, list, start), first, "{down}, {open}");
        }
    }
}

#[test]
fn the_place_stays_while_a_list_is_read_over_a_new_connection() {
    for (name, list, start) in LISTS {
        let mut runtime = scene(name);
        scroll(&mut runtime, -3000.0);
        let before = first_seen(&runtime, list, start);
        runtime.update(|app, _| {
            let main = app.main_mut().expect("main");
            main.issues = issues::State::default();
            main.pulls = pulls::State::default();
        });
        settle(&mut runtime);
        assert!(rows(&runtime, start).is_empty(), "{name}");
        read_again(&mut runtime, name, |_| ());
        assert_eq!(first_seen(&runtime, list, start), before, "{name}");
    }
}

#[test]
fn the_keyboard_goes_to_the_next_row_when_its_own_is_gone() {
    for (name, _, start) in LISTS {
        let mut runtime = scene(name);
        let built = rows(&runtime, start);
        let (gone, next) = (built[2].0.clone(), built[3].0.clone());
        let number: String = { gone.chars().rev() }
            .take_while(char::is_ascii_digit)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        assert!(!number.is_empty(), "{gone}");
        runtime.update(move |_, tx| tx.focus(gone, true));
        settle(&mut runtime);
        read_again(&mut runtime, name, |rows| {
            let url = format!("/{number}");
            rows.retain(|row| !row["url"].as_str().is_some_and(|one| one.ends_with(&url)));
        });
        let held = { runtime.elements().into_iter() }.find(|one| one.focused);
        assert_eq!(held.and_then(|one| one.key), Some(next), "{name}");
    }
}

#[test]
fn a_row_far_out_of_sight_keeps_the_keyboard_with_its_ring() {
    for (name, list, start) in LISTS {
        let mut runtime = scene(name);
        let (key, ..) = rows(&runtime, start).swap_remove(2);
        let asked = key.clone();
        runtime.update(move |_, tx| tx.focus(asked, true));
        settle(&mut runtime);
        let place = first_seen(&runtime, list, start);
        scroll(&mut runtime, -7000.0);
        assert!(
            rows(&runtime, start).iter().all(|(one, ..)| *one != key),
            "{name}"
        );
        scroll(&mut runtime, 7000.0);
        assert_eq!(first_seen(&runtime, list, start), place, "{name}");
        let held = { runtime.elements().into_iter() }.find(|one| one.focused);
        let held = held.unwrap_or_else(|| panic!("{name}: nothing has the keyboard"));
        assert_eq!(held.key, Some(key), "{name}");
        assert!(held.focus_visible, "{name}");
    }
}

#[test]
fn end_and_home_go_to_the_last_row_and_back() {
    for (name, list, start) in LISTS {
        let mut runtime = scene(name);
        let first = first_seen(&runtime, list, start);
        let asked = first.0.clone();
        runtime.update(move |_, tx| tx.focus(asked, true));
        settle(&mut runtime);
        runtime.key(KeyEvent::from(Key::End));
        settle(&mut runtime);
        let (_, end) = sight(&runtime, list);
        let (last, from, _) = rows(&runtime, start).pop().expect("a row");
        assert!(from < end && from > end - 200.0, "{name}: {last} at {from}");
        runtime.key(KeyEvent::from(Key::Home));
        settle(&mut runtime);
        assert_eq!(first_seen(&runtime, list, start), first, "{name}");
    }
}

//! The long lists of issues and of pull requests build only the rows that are near, and nobody
//! should see, hear or feel it.

use rune::{Key, KeyEvent, Mods, Runtime};
use talia_native::SIZE;
use talia_native::app::App;
use talia_native::app::pages::Page;

use crate::{scene, settle};

/// The scene, its scrolling part, how the keys of its rows begin, and its page.
const LISTS: [(&str, &str, &str, Page); 2] = [
    ("issues-long", "issue-list", "issue:", Page::Issues),
    ("pulls-long", "pull-list", "pull:", Page::Pulls),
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

#[test]
fn only_the_rows_that_are_near_are_built_and_every_one_is_reached() {
    for (name, list, start, _) in LISTS {
        let mut runtime = scene(name);
        let built = rows(&runtime, start).len();
        assert!((15..ALL / 2).contains(&built), "{name}: {built}");
        let mut met = std::collections::BTreeSet::new();
        for _ in 0..60 {
            let (top, end) = sight(&runtime, list);
            let all = rows(&runtime, start);
            // No hole where a person looks.
            let seen = all.iter().filter(|(_, from, to)| *to > top && *from < end);
            let seen: Vec<_> = seen.collect();
            assert!(seen.len() > 8, "{name}: {seen:?}");
            for two in seen.windows(2) {
                // At most a heading of 40 points is between two.
                assert!(two[1].1 - two[0].2 < 42.0, "{name}: {two:?}");
            }
            met.extend(all.into_iter().map(|(key, ..)| key));
            scroll(&mut runtime, -400.0);
        }
        assert_eq!(met.len(), ALL, "{name}");
    }
}

#[test]
fn tab_goes_on_to_rows_that_were_not_built_and_the_list_follows() {
    for (name, list, start, _) in LISTS {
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
    for (name, list, start, page) in LISTS {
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
fn a_screen_reader_hears_the_place_of_a_row_among_all() {
    for (name, ..) in LISTS {
        let mut runtime = scene(name);
        let places = |runtime: &Runtime<App>| {
            let nodes = runtime.accessibility_tree().nodes;
            let places = nodes.iter().filter_map(|(_, node)| {
                let place = node.position_in_set()?;
                (node.size_of_set() == Some(ALL)).then_some(place)
            });
            places.collect::<std::collections::BTreeSet<_>>()
        };
        assert_eq!(places(&runtime).first(), Some(&1), "{name}");
        for _ in 0..40 {
            scroll(&mut runtime, -400.0);
        }
        assert_eq!(places(&runtime).last(), Some(&ALL), "{name}");
    }
}

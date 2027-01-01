//! The pages of issues and of pull requests around their rows: one bar and one heading for both.

use rune::{ElementInfo, Runtime};
use talia_native::app::App;
use talia_native::{SIZE, scenes};

use crate::scene_in;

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

//! The lists of issues and of pull requests where they have no rows: both with the one part.

use rune::{ElementInfo, Runtime};
use talia_native::app::App;
use talia_native::{SIZE, scenes};
use talia_native_parts::values;

use crate::scene_in;

fn at(name: &str, wide: f32) -> Runtime<App> {
    scene_in(name, (wide, 1100.0), || scenes::NOW)
}

/// What is under the element with this key, itself the first.
fn under(runtime: &Runtime<App>, key: &str) -> Vec<ElementInfo> {
    let all = runtime.elements();
    let found = all.iter().find(|one| one.key.as_deref() == Some(key));
    let path = found.unwrap_or_else(|| panic!("no {key}")).path.clone();
    let inside = format!("{path}/");
    { all.into_iter() }
        .filter(|one| one.path == path || one.path.starts_with(&inside))
        .collect()
}

const NOTICES: [(&str, &str, &str); 7] = [
    ("issues-unmatched", "issue-notice", "Nothing matches that."),
    ("issues-unread", "issue-notice", "Could not load issues"),
    (
        "pulls-empty-search",
        "pull-notice",
        "Nothing matches “lantern”",
    ),
    (
        "pulls-empty-filtered",
        "pull-notice",
        "No pull requests match",
    ),
    ("pulls-empty", "pull-notice", "No open pull requests"),
    ("pulls-empty-dark", "pull-notice", "No open pull requests"),
    ("pulls-signed-out", "pull-notice", "Sign in to GitHub"),
];

#[test]
fn a_list_with_nothing_looks_the_same_for_issues_and_pull_requests() {
    let mut wrong = Vec::new();
    for (name, key, title) in NOTICES {
        for wide in [SIZE.0, 400.0] {
            let runtime = at(name, wide);
            let notice = under(&runtime, key);
            let place = notice[0].rect;
            let what = format!("{name}, {wide}");
            let Some(said) = notice.iter().find(|one| one.text.as_deref() == Some(title)) else {
                wrong.push(format!("{what}: no {title}"));
                continue;
            };
            let style = said.text_style.as_ref().expect("its style");
            if (style.size - values::TEXT_LABEL).abs() > 0.01 {
                wrong.push(format!("{what}: a title of {}", style.size));
            }
            let off = said.rect[0] + said.rect[2] / 2.0 - place[0] - place[2] / 2.0;
            if off.abs() > 0.6 {
                wrong.push(format!("{what}: {off} beside the middle"));
            }
            if place[3] < values::EMPTY_HIGH - 0.51 {
                wrong.push(format!("{what}: only {} high", place[3]));
            }
            for one in &notice {
                let end = one.rect[0] + one.rect[2];
                if one.text_cut || one.rect[0] < place[0] - 0.6 || end > place[0] + place[2] + 0.6 {
                    wrong.push(format!("{what}: {:?} has no room", one.text));
                }
                let pressed = one.role == "button" && one.key.is_some();
                let tile = one.path.contains("/pull-tiles/");
                let high = if tile { 24.0 } else { values::CONTROL_HIGH };
                if pressed && (one.rect[3] - high).abs() > 0.51 {
                    wrong.push(format!("{what}: {:?} is {} high", one.key, one.rect[3]));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn while_a_list_loads_both_show_the_shape_of_its_rows() {
    for wide in [SIZE.0, 400.0] {
        let shape = |name, key| {
            let runtime = at(name, wide);
            let shown = under(&runtime, key);
            assert_eq!(shown[0].role, "status", "{name}");
            let rows = { shown.iter() }.filter(|one| {
                let key = one.key.as_deref().unwrap_or_default();
                key.starts_with("pull-ghost:")
            });
            rows.map(|one| one.rect[3].round()).collect::<Vec<_>>()
        };
        let issues = shape("issues-loading", "issues-loading");
        assert_eq!(issues, vec![61.0; 7]);
        assert_eq!(issues, shape("pulls-loading", "pull-loading"));
    }
}

#[test]
fn the_ghost_of_an_empty_page_is_not_read_aloud() {
    let runtime = at("pulls-empty", SIZE.0);
    let mut all = runtime.elements().into_iter();
    let loads = all.find(|one| one.label.as_deref() == Some("Loading pull requests"));
    assert!(loads.is_none(), "the ghost says that something loads");
}

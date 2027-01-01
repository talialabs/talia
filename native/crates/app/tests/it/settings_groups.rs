//! The groups on the pages of the settings: their headings look the same and begin where their cards
//! do, and every select has a line around it.

use rune::{Color, ElementInfo, Runtime};
use talia_native::app::App;
use talia_native::{SIZE, scenes};
use talia_native_parts::values;

use crate::{scene, scene_in, still};

const PAGES: [&str; 6] = [
    "voice-settings",
    "settings-general",
    "settings-threads",
    "settings-secrets",
    "settings-devices",
    "source-control",
];

/// What is on the page, without what lies around it.
fn on_the_page(runtime: &Runtime<App>) -> Vec<ElementInfo> {
    let all = runtime.elements().into_iter();
    all.filter(|one| one.path.contains("/page-body/")).collect()
}

fn headings(page: &[ElementInfo]) -> Vec<&ElementInfo> {
    let found: Vec<_> = page.iter().filter(|one| one.role == "heading").collect();
    assert!(!found.is_empty(), "no heading");
    found
}

fn body(runtime: &Runtime<App>) -> [f32; 4] {
    let mut all = runtime.elements().into_iter();
    let body = all.find(|one| one.key.as_deref() == Some("page-body"));
    body.expect("a page").rect
}

#[test]
fn every_heading_of_a_group_looks_the_same_and_begins_where_its_card_does() {
    let mut colour = None;
    for name in PAGES {
        for wide in [SIZE.0, 400.0] {
            let runtime = scene_in(name, (wide, SIZE.1), || scenes::NOW);
            let left = body(&runtime)[0];
            for one in headings(&on_the_page(&runtime)) {
                let what = format!("{name}, {wide}: {:?}", one.text);
                let style = one.text_style.as_ref().expect("its style");
                assert!((style.size - values::GROUP_TITLE).abs() < 0.01, "{what}");
                assert!((style.weight - values::STRONG).abs() < 0.01, "{what}");
                assert!((one.rect[0] - left).abs() < 0.51, "{what}");
                assert!(!one.text_cut, "{what} is cut");
                let ink = one.text_color.expect("a colour");
                assert_eq!(*colour.get_or_insert(ink), ink, "{what}");
            }
        }
    }
}

#[test]
fn the_keys_of_the_voice_page_are_a_group_like_the_one_over_them() {
    let runtime = scene("voice-settings");
    let page = on_the_page(&runtime);
    let headings = headings(&page);
    let names: Vec<_> = { headings.iter() }
        .filter_map(|one| one.text.as_deref())
        .collect();
    assert!(names.contains(&"Transcription"), "{names:?}");
    assert!(names.contains(&"API keys"), "{names:?}");
    // The names of the rows begin at one place in both.
    let left = |words: &str| {
        let one = page.iter().find(|one| one.text.as_deref() == Some(words));
        one.unwrap_or_else(|| panic!("{words}")).rect[0]
    };
    assert!((left("Transcribe with") - left("OpenAI")).abs() < 0.51);
}

#[test]
fn whom_the_settings_are_for_begins_where_the_headings_do() {
    let runtime = scene("voice-settings");
    let all = runtime.elements();
    let said = { all.iter() }
        .find(|one| one.text.as_deref() == Some("Applying settings for"))
        .expect("the sentence");
    assert!((said.rect[0] - body(&runtime)[0]).abs() < 0.51);
}

/// Whether what opens a list has a sign before its words, and whether it has one behind them. A
/// select shows what is chosen and has its arrow behind it; what opens things to do ("Add profile")
/// has only the sign of what it does, before its words, and is a button as any other.
fn signs(page: &[ElementInfo], trigger: &ElementInfo) -> [bool; 2] {
    let [left, top, wide, high] = trigger.rect;
    let inside: Vec<_> = { page.iter() }
        .filter(|one| {
            let [x, y, w, h] = one.rect;
            x >= left - 0.5
                && y >= top - 0.5
                && x + w <= left + wide + 0.5
                && y + h <= top + high + 0.5
        })
        .collect();
    let said = |one: &&&ElementInfo| one.text.as_deref().is_some_and(|words| !words.is_empty());
    let words: Vec<_> = inside.iter().filter(said).map(|one| one.rect).collect();
    let begin = words.iter().map(|at| at[0]).fold(f32::MAX, f32::min);
    let end = words.iter().map(|at| at[0] + at[2]).fold(0.0, f32::max);
    let sign = |is: &dyn Fn([f32; 4]) -> bool| {
        { inside.iter().filter(|one| one.text.is_none()) }.any(|one| {
            let [_, _, w, h] = one.rect;
            (8.0..=20.0).contains(&w) && (w - h).abs() < 0.51 && is(one.rect)
        })
    };
    [
        sign(&|at| at[0] + at[2] <= begin + 0.5),
        sign(&|at| at[0] >= end - 0.5),
    ]
}

#[test]
fn every_select_has_a_line_around_it() {
    let mut wrong = Vec::new();
    for name in [
        "voice-settings",
        "settings-general",
        "settings-threads",
        "settings-browser",
        "providers-model-edit",
        "source-control",
        "settings-reports",
        "read-aloud-settings",
    ] {
        let runtime = scene(name);
        let page = on_the_page(&runtime);
        let mut selects = 0;
        for one in &page {
            let key = one.key.as_deref().unwrap_or_default();
            if !key.ends_with("-trigger") && key != "voice-language" {
                continue;
            }
            let what = format!("{name}: {key}");
            match signs(&page, one) {
                [_, true] => selects += 1,
                [true, false] => continue,
                [false, false] => wrong.push(format!("{what} has no arrow")),
            }
            // Some have the key on what lies around their button: the last one drawn at its place counts.
            let same = |other: &&ElementInfo| {
                { 0..3 }.all(|at| (other.rect[at] - one.rect[at]).abs() < 0.51)
            };
            let button = { page.iter() }.rfind(same).expect("itself");
            if button.border_color.is_none() {
                wrong.push(format!("{what} has no line"));
            }
            if (button.rect[3] - values::CONTROL_HIGH).abs() > 0.5 {
                wrong.push(format!("{what} is {} high", button.rect[3]));
            }
        }
        if selects == 0 {
            wrong.push(format!("{name} has no select"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The place of the first element for which `is` holds.
fn place(page: &[ElementInfo], is: impl Fn(&ElementInfo) -> bool) -> [f32; 4] {
    page.iter().find(|one| is(one)).expect("on the page").rect
}

#[test]
fn in_a_narrow_window_a_long_name_goes_to_a_next_line() {
    let narrow = |name| on_the_page(&scene_in(name, (400.0, SIZE.1), || scenes::NOW));
    let page = narrow("voice-settings");
    let name = place(&page, |one| {
        one.text.as_deref() == Some("Grok Voice Transcribe")
    });
    let button = place(&page, |one| {
        one.accessible_name.as_deref() == Some("Change the Grok Voice Transcribe key")
    });
    assert!(name[0] + name[2] <= button[0], "{name:?} {button:?}");
    let page = narrow("settings-diffs");
    let body = place(&page, |one| one.role == "heading");
    let long = "Open subagents, pull requests, and changes panels proactively";
    let title = place(&page, |one| one.text.as_deref() == Some(long));
    assert!(title[0] + title[2] <= 400.0 - body[0], "{title:?} {body:?}");
}

#[test]
fn the_arrow_of_a_select_that_is_wider_than_its_words_stands_at_its_end() {
    let runtime = scene("providers-model-edit");
    let page = on_the_page(&runtime);
    let select = place(&page, |one| {
        let key = one.key.as_deref().unwrap_or_default();
        key.starts_with("provider-config-") && key.ends_with("-trigger")
    });
    let arrow = { page.iter() }
        .filter(|one| one.key.as_deref() == Some("chevron"))
        .map(|one| one.rect)
        .find(|one| one[1] >= select[1] && one[1] < select[1] + select[3])
        .expect("its arrow");
    let after = select[0] + select[2] - arrow[0] - arrow[2];
    assert!((0.0..16.0).contains(&after), "{select:?} {arrow:?}");
}

/// The sign and the words in the middle are those of a page with nothing on it.
#[test]
fn the_page_of_the_projects_looks_empty_only_when_it_is() {
    let runtime = scene("projects");
    let all = runtime.elements();
    let says = |words: &str| all.iter().any(|one| one.text.as_deref() == Some(words));
    assert!(says("Your projects") && !says("Choose a project"));
    let at = |key: &str| {
        let one = all.iter().find(|one| one.key.as_deref() == Some(key));
        one.unwrap_or_else(|| panic!("no {key}")).rect
    };
    let heading = { all.iter() }.find(|one| one.text.as_deref() == Some("Your projects"));
    let [_, top, _, high] = heading.expect("the heading").rect;
    let add = at("projects-add");
    let middle = add[1] + add[3] / 2.0;
    assert!(top <= middle && middle <= top + high, "beside the heading");
}

/// Words without a colour are white, and cannot be read on a light card. The scenes are of a session
/// that may not change the settings, so that whatever is switched off is among them.
#[test]
fn no_words_of_the_settings_have_the_colour_of_their_ground() {
    let pages = { scenes::ALL.iter() }
        .map(|(name, _)| *name)
        .filter(|name| name.starts_with("settings-") && !name.ends_with("-dark"));
    let mut lost = Vec::new();
    for name in pages {
        still::forget();
        let all = scene(name).elements();
        let white = { all.iter() }.filter(|one| one.text_color == Some(Color::WHITE));
        for one in white {
            let Some(words) = one.text.as_deref().filter(|words| !words.trim().is_empty()) else {
                continue;
            };
            let ground = { all.iter() }
                .filter(|under| one.path.starts_with(&format!("{}/", under.path)))
                .filter_map(|under| Some((under.path.len(), under.effective_fill?)))
                .filter(|(_, fill)| fill.a > 0.5)
                .max_by_key(|(deep, _)| *deep);
            if ground.is_some_and(|(_, fill)| fill.luminance() > 0.8) {
                lost.push(format!("{name}: {words}"));
            }
        }
    }
    still::forget();
    assert!(lost.is_empty(), "{lost:#?}");
}

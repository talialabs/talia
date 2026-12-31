//! The groups on the pages of the settings: their headings look the same and begin where their cards
//! do, and every select has a line around it.

use rune::{ElementInfo, Runtime};
use talia_native::app::App;
use talia_native::{SIZE, scenes};
use talia_native_parts::values;

use crate::{scene, scene_in};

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

#[test]
fn every_select_has_a_line_around_it() {
    for name in [
        "voice-settings",
        "settings-general",
        "settings-threads",
        "settings-browser",
        "settings-provider",
        "source-control",
        "settings-reports",
    ] {
        let runtime = scene(name);
        let page = on_the_page(&runtime);
        let selects: Vec<_> = { page.iter() }
            .filter(|one| {
                let key = one.key.as_deref().unwrap_or_default();
                key.ends_with("-trigger") || key == "voice-language"
            })
            .collect();
        assert!(!selects.is_empty(), "{name} has no select");
        for one in selects {
            let what = format!("{name}: {:?}", one.key);
            assert!(one.border_color.is_some(), "{what} has no line");
            assert!(
                (one.rect[3] - values::CONTROL_HIGH).abs() < 0.51,
                "{what} is {} high",
                one.rect[3]
            );
        }
    }
}

//! A group's icon beside what the web app's own code makes of the same words
//! (`tests/upstream/group_icons.mjs`).

use serde_json::{Value, json};
use talia_native_client::group_icon::{self, Draft, Kind};

fn expected() -> Value {
    serde_json::from_str(include_str!("../upstream/expected/group_icons.json"))
        .expect("recorded answers")
}

#[test]
fn a_search_finds_what_the_web_apps_finds() {
    for case in expected()["searches"].as_array().expect("a list") {
        let query = case["query"].as_str().expect("words");
        let found = group_icon::search(query).map_or(Value::Null, |found| json!(found));
        assert_eq!(found, case["found"], "{query:?}");
    }
}

#[test]
fn an_emoji_and_letters_are_taken_as_the_web_app_takes_them() {
    for case in expected()["emoji"].as_array().expect("a list") {
        let typed = case["typed"].as_str().expect("words");
        let first = group_icon::first_emoji(typed);
        assert_eq!(json!(first), case["first"], "{typed:?}");
    }
    for case in expected()["letters"].as_array().expect("a list") {
        let typed = case["typed"].as_str().expect("words");
        let saved = group_icon::letters(typed);
        assert_eq!(json!(saved), case["saved"], "{typed:?}");
    }
}

#[test]
fn every_offered_icon_is_drawn_and_old_names_too() {
    let picker = group_icon::picker();
    assert_eq!(picker.colors.len(), 18);
    for name in picker.sections.iter().flat_map(|section| &section.icons) {
        assert!(group_icon::drawing(name).is_some(), "{name}");
    }
    assert_eq!(group_icon::drawing("home").expect("an old name").0, "house");
    assert!(group_icon::drawing("no-such-icon").is_none());
}

#[test]
fn a_draft_gives_the_icon_the_web_app_saves() {
    let fresh = Draft::new(None, group_icon::color_index("rose"), "LA".to_owned());
    assert_eq!(
        fresh.icon(),
        Some(json!({"kind": "lucide", "name": "folder-code", "color": "rose"}))
    );
    let saved = json!({"kind": "monogram", "text": "QQ", "color": "teal"});
    let mut draft = Draft::new(Some(&saved), 0, "LA".to_owned());
    assert_eq!((draft.kind, draft.icon()), (Kind::Monogram, Some(saved)));
    draft.letters = "abc".to_owned();
    assert_eq!(draft.icon(), None);
    draft.kind = Kind::Emoji;
    assert_eq!(draft.icon(), Some(json!({"kind": "emoji", "emoji": "💻"})));
}

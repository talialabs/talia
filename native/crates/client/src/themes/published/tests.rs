//! Against the web app's own code (`tests/upstream/environment_themes.mjs`).

use serde::Deserialize;
use serde_json::{Value, json};

use super::*;

#[derive(Deserialize)]
struct Made {
    label: String,
    appearance: String,
    colors: Vec<String>,
    variant: Option<Vec<String>>,
    managed: bool,
    css: Option<String>,
}

#[derive(Deserialize)]
struct Expected {
    published: Vec<(Value, Option<Made>)>,
    due: Vec<(String, String, String, Option<String>)>,
    #[serde(rename = "ownMode")]
    own_mode: Vec<(String, String, String, bool)>,
}

fn expected() -> Expected {
    let text = include_str!("../../../tests/upstream/expected/environment_themes.json");
    serde_json::from_str(text).expect("the expected themes")
}

fn colors(theme: &Colors) -> Vec<Option<String>> {
    let roles = crate::themes::roles().iter();
    roles
        .map(|role| color::canonical(theme.get(role)))
        .collect()
}

fn wanted(colors: &[String]) -> Vec<Option<String>> {
    colors.iter().map(|one| color::canonical(one)).collect()
}

#[test]
fn a_servers_theme_is_shown_as_the_web_app_shows_it() {
    for (file, made) in expected().published {
        let Some(made) = made else {
            assert!(read(&file).is_none(), "{file}");
            continue;
        };
        let (theme, kept) = read(&file).unwrap_or_else(|| panic!("{file}"));
        assert_eq!(theme.label, made.label, "{file}");
        assert_eq!(theme.appearance.name(), made.appearance, "{file}");
        assert_eq!(colors(&theme.colors), wanted(&made.colors), "{file}");
        let variant = theme.variant.as_ref().map(colors);
        assert_eq!(variant, made.variant.as_deref().map(wanted), "{file}");
        assert_eq!(theme.managed, made.managed, "{file}");
        assert_eq!(theme.css, made.css, "{file}");
        // What is kept reads as what was said.
        assert_eq!(read(&kept).map(|one| one.0), Some(theme), "{file}");
    }
}

#[test]
fn a_default_is_due_when_the_web_app_applies_it() {
    let expected = expected();
    for (value, set_at, applied, wanted) in expected.due {
        let got = due(&value, &set_at, &applied);
        assert_eq!(got, wanted, "{value:?} {set_at:?} {applied:?}");
    }
    for (appearance, theme_set_at, appearance_set_at, wanted) in expected.own_mode {
        let defaults = Defaults {
            appearance,
            theme_set_at,
            appearance_set_at,
            ..Defaults::default()
        };
        assert_eq!(defaults.theme_sets_own_mode(), wanted, "{defaults:?}");
    }
}

#[test]
fn a_broken_or_huge_theme_is_left_out_and_the_others_stay() {
    let good = |id: &str| {
        json!({"id": id, "name": "Harbor", "appearance": "dark",
               "canvas": "#101418", "accent": "#3b82f6"})
    };
    let mut huge = good("huge");
    huge["css"] = json!("a".repeat(LONGEST_CSS + 1));
    let mut long_seed = good("long-seed");
    long_seed["canvas"] = json!("#".repeat(1000));
    let said = vec![
        json!(null),
        json!([1, 2]),
        json!("harbor"),
        json!({"id": "dark", "name": "x", "appearance": "dark", "colors": {"canvas": "#000"}}),
        json!({"id": "No Spaces", "name": "x", "appearance": "dark"}),
        json!({"id": "nameless", "appearance": "dark", "colors": {"canvas": "#000000"}}),
        huge,
        long_seed,
        good("harbor"),
        good("harbor"),
        good("second"),
    ];
    let kept = to_keep(&said);
    let ids: Vec<&str> = (kept.as_array().into_iter().flatten())
        .filter_map(|one| one["id"].as_str())
        .collect();
    assert_eq!(ids, ["harbor", "second"]);
    assert_eq!(to_keep(&[]), Value::Null);
    let many: Vec<Value> = (0..MOST_THEMES + 5)
        .map(|at| good(&format!("n{at}")))
        .collect();
    assert_eq!(to_keep(&many).as_array().map(Vec::len), Some(MOST_THEMES));
    // Each as large as one may be: all together stay within the server's limit.
    let styled: Vec<Value> = (0..40)
        .map(|at| {
            let mut one = good(&format!("s{at}"));
            one["css"] = json!("a".repeat(LONGEST_CSS));
            one
        })
        .collect();
    assert!(to_keep(&styled).to_string().len() <= MOST_BYTES + 64);
}

#[test]
fn an_installed_theme_stands_for_the_servers_of_the_same_id() {
    let mut device = Device::default();
    let said = [
        json!({"id": "harbor", "name": "Theirs", "appearance": "dark",
               "canvas": "#101418", "accent": "#3b82f6"}),
        json!({"id": "pier", "name": "Pier", "appearance": "light",
               "colors": {"canvas": "#fafafa"}}),
    ];
    device.set(PUBLISHED, to_keep(&said));
    let own = json!([{"version": 1, "id": "harbor", "name": "Mine", "appearance": "dark",
                      "colors": {"canvas": "#000000"}}]);
    device.set(crate::themes::LIBRARY, own);
    let labels: Vec<String> = published(&device)
        .into_iter()
        .map(|one| one.label)
        .collect();
    assert_eq!(labels, ["Pier"]);
    let found = |id| crate::themes::find(&device, id).map(|one| one.label);
    assert_eq!(found("harbor").as_deref(), Some("Mine"));
    assert_eq!(found("pier").as_deref(), Some("Pier"));
}

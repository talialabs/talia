//! Against the web app's own code (`tests/upstream/themes.mjs`).

use serde::Deserialize;
use serde_json::{Value, json};

use super::*;

/// Files chosen together, each its name and text, and the labels of what they become.
type Batch = (Vec<(String, String)>, Vec<String>);

/// An appearance, a role, its new colour, and what changed with it.
type Family = (String, String, String, Vec<(String, String)>);

#[derive(Deserialize)]
struct Expected {
    colors: Vec<(String, Option<String>, Option<String>)>,
    vivid: Vec<(String, String, String, Vec<String>)>,
    base: ShippedStock,
    family: Vec<Family>,
    ids: Vec<(String, String)>,
    files: Vec<(String, Option<String>, Option<String>)>,
    batches: Vec<Batch>,
    numbered: Vec<(String, String, String)>,
}

fn expected() -> Expected {
    let text = include_str!("../../tests/upstream/expected/themes.json");
    serde_json::from_str(text).expect("the expected themes")
}

fn mode(name: &str) -> Mode {
    Mode::read(name).expect("an appearance")
}

#[test]
fn colors_as_the_web_app_reads_them() {
    for (input, canonical, hex) in expected().colors {
        assert_eq!(color::canonical(&input), canonical, "{input:?}");
        assert_eq!(color::to_hex(&input), hex, "{input:?}");
    }
}

#[test]
fn a_guided_theme_comes_out_as_upstream_makes_it() {
    for (appearance, canvas, accent, colors) in expected().vivid {
        let made = vivid(mode(&appearance), &canvas, &accent);
        for (at, role) in roles().iter().enumerate() {
            let wanted = color::canonical(&colors[at]).expect("a colour");
            let got = color::canonical(made.get(role)).expect("a colour");
            assert_eq!(got, wanted, "{appearance} {canvas} {accent} {role}");
        }
    }
}

#[test]
fn one_changed_colour_takes_its_family_with_it() {
    let expected = expected();
    let base = [Colors(expected.base.light), Colors(expected.base.dark)];
    for (appearance, role, value, moved) in expected.family {
        let mode = mode(&appearance);
        let before = &base[usize::from(mode == Mode::Dark)];
        let after = changed(before, mode, &role, &value);
        let got: Vec<(String, String)> = (roles().iter())
            .filter(|one| after.get(one) != before.get(one))
            .map(|one| (one.clone(), after.get(one).to_owned()))
            .collect();
        assert_eq!(got, moved, "{appearance} {role} {value}");
    }
}

#[test]
fn ids_of_names() {
    for (name, id) in expected().ids {
        assert_eq!(id_from_name(&name), id, "{name:?}");
    }
}

#[test]
fn theme_files_are_read_or_refused_as_upstream_does() {
    for (text, written, error) in expected().files {
        let value: Value = serde_json::from_str(&text).expect("json");
        match parse_value(&value) {
            Ok(theme) => assert_eq!(Some(theme.file()), written, "{text}"),
            Err(refused) => assert_eq!(Some(refused.0), error, "{text}"),
        }
    }
}

#[test]
fn every_built_in_theme_has_both_appearances_and_every_colour() {
    let ids: Vec<&str> = built_in().iter().map(|one| one.id.as_str()).collect();
    assert_eq!(ids.len(), 6);
    for theme in built_in() {
        for mode in Mode::BOTH {
            let colors = theme.colors(mode).expect("both");
            for role in roles() {
                assert!(
                    color::parse(colors.get(role)).is_some(),
                    "{} {role}",
                    theme.id
                );
            }
        }
    }
    assert_eq!(roles().len(), 61);
}

#[test]
fn several_at_once_are_paired_and_told_apart_as_upstream_does() {
    for (files, written) in expected().batches {
        let read = |(name, text): &(String, String)| {
            (parse_import(text).expect("a theme"), Some(name.clone()))
        };
        let themes = files.iter().map(read).collect();
        let paired = paired(unclashed(themes));
        let resolved = unclashed(paired.into_iter().map(|one| (one, None)).collect());
        let got: Vec<String> = resolved.iter().map(Theme::file).collect();
        assert_eq!(got, written, "{files:?}");
    }
    for (label, suffix, name) in expected().numbered {
        assert_eq!(numbered_name(&label, &suffix), name, "{label:?} {suffix:?}");
    }
}

#[test]
fn a_theme_comes_over_whole_and_a_broken_one_says_why() {
    let file = json!({
        "version": 1, "name": "Mine", "appearance": "dark",
        "colors": {"canvas": "#101010"},
        "collection": {"id": "pack", "label": "Pack"},
        "css": "body { background: url(https://example.invalid/a.png) }", "managed": true,
        "syntax": {"dark": {"comment": {"color": "#000000"}}},
        "secret": "kept nowhere",
    });
    let theme = parse_import(&file.to_string()).expect("a theme");
    let kept = theme.value();
    let keys: Vec<&String> = kept.as_object().expect("an object").keys().collect();
    let all = [
        "version",
        "id",
        "name",
        "appearance",
        "colors",
        "collection",
        "managed",
        "css",
        "syntax",
    ];
    assert_eq!(keys, all);
    assert_eq!(parse_value(&kept).expect("read again"), theme);

    let mut long = file.to_string();
    long.push_str(&" ".repeat(LARGEST_FILE));
    let why = |text: &str| parse_import(text).expect_err("refused").0;
    assert!(why(&long).ends_with("so this one was not read (limit 256 KB)."));
    assert_eq!(why("not json"), "That theme file is not valid JSON.");
    let deep = format!("{}{}", "[".repeat(100_000), "]".repeat(100_000));
    assert_eq!(why(&deep), "That theme file is not valid JSON.");
}

#[test]
fn a_copy_gets_a_name_of_its_own() {
    let theme = |id: &str| Theme {
        id: id.to_owned(),
        label: id.to_owned(),
        appearance: Mode::Light,
        colors: stock(Mode::Light),
        variant: None,
        managed: false,
        collection: None,
        css: None,
        syntax: None,
    };
    let taken = [theme("mine-1")];
    assert_eq!(copy_name("Mine", &taken).as_deref(), Some("Mine (2)"));
    let long = copy_name(&"a".repeat(48), &[]).expect("a name");
    assert_eq!(long.len(), 48);
}

#[test]
fn vs_code_theme_files_are_read_or_refused_as_upstream_does() {
    #[derive(Deserialize)]
    struct Recorded {
        vscode: Vec<(String, Option<String>, Option<String>)>,
    }
    let text = include_str!("../../tests/upstream/expected/themes.json");
    let recorded: Recorded = serde_json::from_str(text).expect("the expected themes");
    for (source, written, error) in recorded.vscode {
        match parse_import(&source) {
            Ok(theme) => assert_eq!(Some(theme.file()), written, "{source}"),
            Err(refused) => assert_eq!(Some(refused.0), error, "{source}"),
        }
    }
}

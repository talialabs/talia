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

/// The contrast of `ink` on each surface a control may lie on, the least of them.
fn least_on_surfaces(colors: &Colors, ink: &str) -> f64 {
    let rgb = |text: &str| {
        let [r, g, b, a] = color::painted(color::parse(text).expect("a colour"));
        ([r, g, b].map(|one| (one * 255.0).round()), a)
    };
    let over = |(ink, a): ([f64; 3], f64), ground: [f64; 3]| {
        std::array::from_fn(|at| ink[at] * a + ground[at] * (1.0 - a))
    };
    let canvas = rgb(colors.get("canvas")).0;
    let surfaces = ["canvas", "surface", "surfaceRaised", "surfaceOverlay"];
    let all = surfaces.map(|surface| {
        let ground = over(rgb(colors.get(surface)), canvas);
        contrast(over(rgb(ink), ground), ground)
    });
    all.into_iter().fold(f64::INFINITY, f64::min)
}

/// Themes as people bring them: two colours alone, guided ones, files, VS Code's, with surfaces that
/// are light on a dark ground and the other way round.
fn examples() -> Vec<(String, Colors)> {
    let mut all = Vec::new();
    for (canvas, accent, appearance) in [
        ("#eef8ff", "#0077aa", "light"),
        ("#001828", "#22aadd", "dark"),
        ("#201030", "#cc66aa", "dark"),
        ("#00140c", "#33cc88", "dark"),
        ("#fbf3f0", "#a8384f", "light"),
        ("#000000", "#000000", "dark"),
        ("#ffffff", "#ffffff", "light"),
        ("#777777", "#777777", "dark"),
    ] {
        let text = format!(
            r#"{{"version":1,"name":"One","appearance":"{appearance}","colors":{{"canvas":"{canvas}","accent":"{accent}"}}}}"#
        );
        let theme = parse_import(&text).expect("a theme");
        all.push((format!("file {canvas}"), theme.colors));
        let guided = vivid(mode(appearance), canvas, accent);
        all.push((format!("guided {canvas}"), guided));
    }
    for (canvas, menu) in [
        ("#1e1e1e", "#f0f0f0"),
        ("#fafafa", "#101010"),
        ("#1e1e1e", "#1e1e1e"),
    ] {
        let text = format!(
            r#"{{"name":"Code","colors":{{"editor.background":"{canvas}","menu.background":"{menu}","panel.border":"{canvas}"}}}}"#
        );
        let theme = parse_import(&text).expect("a theme");
        all.push((format!("vs code {canvas} {menu}"), theme.colors));
    }
    for (text, written, _) in expected().files {
        if written.is_some() {
            let theme = parse_value(&serde_json::from_str(&text).expect("json")).expect("a theme");
            all.extend(
                theme
                    .variant
                    .map(|colors| (format!("other side of {text}"), colors)),
            );
            all.push((text, theme.colors));
        }
    }
    all
}

#[test]
fn a_control_can_be_seen_on_every_theme_from_elsewhere() {
    let mut faint = 0;
    for (name, colors) in examples() {
        for (role, least) in [("input", BOX), ("border", EDGE)] {
            let (said, shown) = (colors.get(role), seen(&colors, role, least));
            let (before, after) = (
                least_on_surfaces(&colors, said),
                least_on_surfaces(&colors, &shown),
            );
            assert!(after >= least - 0.001, "{name}: {role} {shown} has {after}");
            if before >= least {
                assert_eq!(shown, said, "{name}: {role} was to be seen");
            } else {
                faint += 1;
                // A quiet theme stays quiet: no more than it takes.
                assert!(after < least + 0.12, "{name}: {role} {shown} has {after}");
            }
        }
    }
    assert!(faint > 8, "only {faint} were faint");
}

#[test]
fn what_the_app_ships_is_known_by_its_colours() {
    for theme in built_in() {
        for mode in Mode::BOTH {
            let mut colors = theme.colors(mode).expect("both").clone();
            assert!(is_shipped(&colors), "{}", theme.id);
            colors.set("accent", "#123456".to_owned());
            assert!(!is_shipped(&colors), "{}", theme.id);
        }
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

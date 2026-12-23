//! The colours of code (`diffRendering.ts`, `readableSyntaxTheme.ts`): the web app's own two
//! palettes, `t3-light` (pierre-light, darkened until it reads on every light ground of code) and
//! pierre-dark, or those a theme file has of its own (`syntax`), which take the whole palette's
//! place.

use serde_json::Value;

use crate::themes::Mode;

/// How many kinds of token the app's highlighter tells apart.
pub const KINDS: usize = 17;

/// Each kind by the name the web app's highlighter gives its token, with the colour and the bold
/// of the two palettes. `tests/upstream/code_colours.mjs` records what upstream says of them.
const OWN: [(&str, &str, &str, bool); KINDS] = [
    ("keyword", "#b12251", "#ff678d", false),
    ("string", "#106a2b", "#5ecc71", false),
    ("number", "#0b5267", "#68cdf2", false),
    ("comment", "#5c5c5c", "#737373", false),
    ("type", "#912ba7", "#d568ea", false),
    ("function", "#693acf", "#9d6afb", false),
    ("property", "#8f4e17", "#ffa359", false),
    ("punctuation", "#4b4b4b", "#636363", false),
    ("diff.plus", "#0e6944", "#07c480", false),
    ("diff.minus", "#b3242c", "#ff2e3f", false),
    ("variable.parameter", "#4b4b4b", "#a3a3a3", false),
    ("title", "#a43d23", "#ff855e", true),
    ("link_text", "#00609f", "#009fff", false),
    ("operator", "#006781", "#08c0ef", false),
    ("string.regex", "#0d6971", "#64d1db", false),
    ("attribute", "#0e6944", "#60d199", false),
    ("variable", "#8f4e17", "#ffa359", false),
];

/// `editor.foreground` of the two palettes.
const FOREGROUND: [&str; 2] = ["#0a0a0a", "#fafafa"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Paint {
    /// `#rrggbb`, or `#rrggbbaa` of a theme.
    pub color: String,
    pub bold: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodeColours {
    /// One of each kind, in the order keyword, string, number, comment, type, function,
    /// property, punctuation, added line, removed line, parameter, heading, link, operator,
    /// regular expression, attribute, variable.
    pub kinds: [Paint; KINDS],
    /// The theme's colour of code no kind names, where it has one.
    pub foreground: Option<String>,
    /// The theme has colours of code.
    pub themed: bool,
}

/// The colours of one screen. `syntax` is the theme's, with its light and its dark part.
#[must_use]
pub fn of(mode: Mode, syntax: Option<&Value>) -> CodeColours {
    let dark = usize::from(mode == Mode::Dark);
    let theirs = syntax
        .and_then(|syntax| syntax.get(mode.name()))
        .and_then(Value::as_object);
    let color = |style: &Value| style["color"].as_str().map(str::to_owned);
    let foreground = theirs
        .and_then(|theirs| theirs.get("foreground"))
        .and_then(color);
    let kinds = OWN.map(|(name, light, night, bold)| {
        let Some(theirs) = theirs else {
            let color = [light, night][dark].to_owned();
            return Paint { color, bold };
        };
        // A token a theme does not name has the style of the name it is part of.
        let mut names = std::iter::successors(Some(name), |name| {
            name.rsplit_once('.').map(|(head, _)| head)
        });
        let style = names.find_map(|name| theirs.get(name));
        Paint {
            color: style
                .and_then(color)
                .or_else(|| foreground.clone())
                .unwrap_or_else(|| FOREGROUND[dark].to_owned()),
            bold: style.is_some_and(|style| style["font_weight"] == 700),
        }
    });
    CodeColours {
        kinds,
        foreground,
        themed: theirs.is_some(),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn the_colours_are_those_of_the_web_apps_two_palettes() {
        let upstream: Value =
            serde_json::from_str(include_str!("../tests/upstream/expected/code_colours.json"))
                .unwrap();
        for mode in Mode::BOTH {
            let palette = &upstream[mode.name()];
            let dark = usize::from(mode == Mode::Dark);
            assert_eq!(palette["foreground"], FOREGROUND[dark]);
            for ((name, ..), ours) in OWN.iter().zip(of(mode, None).kinds) {
                let theirs = &palette["syntax"][name];
                assert_eq!(theirs["color"], ours.color.as_str(), "{name} {mode:?}");
                assert_eq!(theirs["font_weight"] == 700, ours.bold, "{name} {mode:?}");
            }
        }
    }

    #[test]
    fn a_themes_colours_take_the_whole_palettes_place() {
        let syntax = json!({"dark": {
            "foreground": {"color": "#111111"},
            "string": {"color": "#222222"},
            "variable": {"color": "#333333", "font_weight": 700},
        }});
        let dark = of(Mode::Dark, Some(&syntax));
        let paint = |name: &str| {
            let at = OWN.iter().position(|own| own.0 == name).unwrap();
            (dark.kinds[at].color.as_str(), dark.kinds[at].bold)
        };
        assert_eq!(paint("string"), ("#222222", false));
        assert_eq!(paint("string.regex"), ("#222222", false));
        assert_eq!(paint("variable.parameter"), ("#333333", true));
        assert_eq!(paint("keyword"), ("#111111", false));
        assert_eq!(dark.foreground.as_deref(), Some("#111111"));
        assert!(dark.themed);
        // The theme says nothing of the light screen.
        assert_eq!(of(Mode::Light, Some(&syntax)), of(Mode::Light, None));
    }
}

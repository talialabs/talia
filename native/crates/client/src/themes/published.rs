//! The themes a server publishes (`talia theme set`) and the theme it gives its clients as a
//! default (`themePalette.ts`, `useDefaultTheme.ts`).
//!
//! A server's theme is somebody else's text: what of it does not read is left out, and what is
//! kept of all of them is bounded.

use serde_json::{Map, Value, json};

use super::{
    Colors, LONGEST_CSS, MOST_THEMES, Mode, Theme, color, defaults, installed, is_id, is_label,
    is_reserved, role_at, vivid,
};
use crate::preferences::Device;

/// Where this device keeps the themes its server last published, so that the chosen one is worn
/// while the server is not there.
pub const PUBLISHED: &str = "environmentThemes";
/// The server's own limit for all of them together.
const MOST_BYTES: usize = 2 * 1024 * 1024;
const LONGEST_COLOR: usize = 64;

/// `#rgb` or `#rrggbb`, which is all a seed may be.
fn is_seed(text: &str) -> bool {
    text.strip_prefix('#').is_some_and(|digits| {
        matches!(digits.len(), 3 | 6) && digits.bytes().all(|one| one.is_ascii_hexdigit())
    })
}

/// The colours that are kept: of roles the app has, short, and ones it can read.
fn overrides(value: &Value) -> Vec<(&str, &str, String)> {
    let all = value.as_object().into_iter().flatten();
    all.filter_map(|(role, color)| {
        role_at(role)?;
        let given = color
            .as_str()
            .filter(|color| color.len() <= LONGEST_COLOR)?;
        Some((role.as_str(), given, color::canonical(given)?))
    })
    .collect()
}

/// The record of colours as it is kept.
fn pruned(value: &Value) -> Value {
    let kept = overrides(value).into_iter();
    Value::Object(
        kept.map(|(role, given, _)| (role.to_owned(), json!(given)))
            .collect(),
    )
}

/// One theme of the server, and what of it is kept. None where it cannot be shown: an id that is
/// taken by the app, no name, a seed that is no colour, a style sheet too long, or no colour.
fn read(value: &Value) -> Option<(Theme, Value)> {
    let file = value.as_object()?;
    let id = file.get("id")?.as_str()?;
    if !is_id(id) || matches!(id, "system" | "light" | "dark") || is_reserved(id) {
        return None;
    }
    let name = file.get("name")?.as_str().filter(|name| is_label(name))?;
    let appearance = file.get("appearance")?.as_str().and_then(Mode::read)?;
    let mut kept = Map::new();
    kept.insert("id".to_owned(), json!(id));
    kept.insert("name".to_owned(), json!(name));
    kept.insert("appearance".to_owned(), json!(appearance.name()));
    let mut seed = |key: &str| match file.get(key) {
        None => Some(None),
        Some(value) => {
            let text = value.as_str().filter(|text| is_seed(text))?;
            kept.insert(key.to_owned(), json!(text));
            Some(Some(text.to_owned()))
        }
    };
    let (canvas, accent) = (seed("canvas")?, seed("accent")?);
    let seeds = canvas.zip(accent);
    // The colours of one appearance: the seeds make those of the theme's own.
    let made = |mode: Mode, given: Option<&Value>| -> Colors {
        let mut colors = match &seeds {
            Some((canvas, accent)) if mode == appearance => vivid(mode, canvas, accent),
            _ => defaults(mode),
        };
        for (role, _, canonical) in given.map(overrides).unwrap_or_default() {
            colors.set(role, canonical);
        }
        colors
    };
    let own = file.get("colors");
    if let Some(own) = own {
        kept.insert("colors".to_owned(), pruned(own));
    }
    let variants = file.get("variants").and_then(Value::as_object);
    let other = variants.and_then(|variants| variants.get(appearance.other().name()));
    if let Some(variants) = variants {
        let named = Mode::BOTH.into_iter().filter_map(|mode| {
            let colors = variants.get(mode.name())?;
            Some((mode.name().to_owned(), pruned(colors)))
        });
        kept.insert("variants".to_owned(), Value::Object(named.collect()));
    }
    let any = |colors: Option<&Value>| colors.is_some_and(|colors| !overrides(colors).is_empty());
    if seeds.is_none() && !any(own) && !any(other) {
        return None;
    }
    let css = match file.get("css") {
        None => None,
        Some(css) => {
            let css = css.as_str()?;
            if css.encode_utf16().count() > LONGEST_CSS {
                return None;
            }
            (!css.is_empty()).then(|| css.to_owned())
        }
    };
    if let Some(css) = &css {
        kept.insert("css".to_owned(), json!(css));
    }
    let theme = Theme {
        id: id.to_owned(),
        label: name.trim().to_owned(),
        appearance,
        colors: made(appearance, own),
        variant: other.map(|colors| made(appearance.other(), Some(colors))),
        managed: seeds.is_some() && own.is_none() && variants.is_none(),
        collection: None,
        css,
        syntax: None,
    };
    Some((theme, Value::Object(kept)))
}

/// What is kept of what the server said; null where nothing of it can be shown.
#[must_use]
pub fn to_keep(said: &[Value]) -> Value {
    let mut ids: Vec<String> = Vec::new();
    let mut kept = Vec::new();
    let mut bytes = 0;
    for (theme, value) in said.iter().filter_map(read) {
        if kept.len() >= MOST_THEMES || ids.contains(&theme.id) {
            continue;
        }
        let long = value.to_string().len();
        if bytes + long > MOST_BYTES {
            continue;
        }
        bytes += long;
        ids.push(theme.id);
        kept.push(value);
    }
    if kept.is_empty() {
        Value::Null
    } else {
        Value::Array(kept)
    }
}

fn held(device: &Device) -> impl Iterator<Item = &Value> {
    let held = device.kept(PUBLISHED).and_then(Value::as_array);
    held.into_iter().flatten().take(MOST_THEMES)
}

/// The server's theme of this id.
pub(super) fn one(device: &Device, id: &str) -> Option<Theme> {
    let mut named = held(device).filter(|one| one["id"].as_str() == Some(id));
    named.find_map(read).map(|(theme, _)| theme)
}

/// The server's themes as they are listed: one the person installed under the same id stands for
/// it, so it is not listed twice.
#[must_use]
pub fn published(device: &Device) -> Vec<Theme> {
    let own = installed(device);
    let mut themes: Vec<Theme> = Vec::new();
    for (theme, _) in held(device).filter_map(read) {
        if own.iter().chain(&themes).all(|one| one.id != theme.id) {
            themes.push(theme);
        }
    }
    themes
}

/// What a server's settings give its clients as the default theme and mode, each with when it was
/// set.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Defaults {
    /// "" with a time is the app's own look.
    pub theme: String,
    pub theme_set_at: String,
    /// "light", "dark", "system" or "" for none.
    pub appearance: String,
    pub appearance_set_at: String,
}

/// `defaultThemeToApply`: what to remember once the value is applied, or none where there is
/// nothing new. The set time is part of it, so that setting the same value again applies it again.
fn due(value: &str, set_at: &str, applied: &str) -> Option<String> {
    if value.is_empty() && set_at.is_empty() {
        return None;
    }
    let generation = if set_at.is_empty() {
        value.to_owned()
    } else {
        format!("{value}@{set_at}")
    };
    (generation != applied).then_some(generation)
}

impl Defaults {
    #[must_use]
    pub fn read(settings: &Value) -> Self {
        let word = |key: &str| {
            let word = settings[key].as_str().unwrap_or_default();
            word.chars().take(LONGEST_COLOR).collect::<String>()
        };
        Self {
            theme: word("defaultTheme"),
            theme_set_at: word("defaultThemeSetAt"),
            appearance: word("defaultAppearance"),
            appearance_set_at: word("defaultAppearanceSetAt"),
        }
    }

    #[must_use]
    pub fn theme_due(&self, applied: &str) -> Option<String> {
        due(&self.theme, &self.theme_set_at, applied)
    }

    #[must_use]
    pub fn appearance_due(&self, applied: &str) -> Option<String> {
        if self.appearance.is_empty() {
            return None;
        }
        due(&self.appearance, &self.appearance_set_at, applied)
    }

    /// `themeSetsOwnMode`: a theme of one appearance brings its mode, unless a mode was set with
    /// it or after it.
    #[must_use]
    pub fn theme_sets_own_mode(&self) -> bool {
        self.appearance.is_empty() || self.appearance_set_at < self.theme_set_at
    }
}

#[cfg(test)]
mod tests;
